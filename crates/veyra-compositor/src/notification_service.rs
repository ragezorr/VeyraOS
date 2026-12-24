//! Freedesktop notifications on a dedicated, authenticated demo bus only.
//! libdbus handles framing and authentication; the Rust worker owns all bus I/O.
use crate::notification_icons::{Resolver, VerifiedApplication};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_void},
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use veyra_shell::LiveNotificationButton;

const SERVICE: &CStr = c"org.freedesktop.Notifications";
const OBJECT: &CStr = c"/org/freedesktop/Notifications";
const BUS: &CStr = c"org.freedesktop.DBus";
const BUS_OBJECT: &CStr = c"/org/freedesktop/DBus";
const CREDENTIAL_TIMEOUT_MS: c_int = 60;
const MAX_ICON_NAME: usize = 96;
const MAX_APP_NAME: usize = 48;
const MAX_LIVE: usize = 128;
const MAX_EVENTS: usize = 256;
const MAX_SIGNALS: usize = 256;
const MAX_WIRE: c_long = 65_536;
const MAX_NAMED_ACTIONS: usize = 3;
const MAX_ACTION_PAIRS: usize = 32;
const MAX_ACTION_KEY: usize = 64;
const MAX_ACTION_LABEL: usize = 40;
const DEFAULT_ACTION: &str = "default";

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Notification {
    pub id: u32,
    pub generation: u64,
    pub sender: String,
    pub app: String,
    pub title: String,
    pub body: String,
    pub timeout_ms: u32,
    pub urgency: u8,
    pub transient: bool,
    pub suppress_sound: bool,
    pub icon: Option<veyra_shell::NotificationIcon>,
    pub desktop_id: Option<String>,
    pub dock_app: Option<veyra_shell::App>,
    pub actions: Vec<LiveNotificationButton>,
}

impl Notification {
    fn apply_verified_application(&mut self, application: VerifiedApplication) {
        // A verified source's Settings label must not contain any submitted
        // app_name, even when its installed record has no usable Name entry.
        self.app = application
            .name
            .map(|name| plain(&name, MAX_APP_NAME))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| plain(&application.desktop_id, MAX_APP_NAME));
        // Identity comes from the trusted desktop entry, not decodability of
        // its artwork. The shell can render its bell for a verified name too.
        self.icon = application.icon;
        self.desktop_id = Some(application.desktop_id);
        self.dock_app = application.dock_app;
    }
}

pub(crate) enum Event {
    Ready,
    Notify(Notification),
    Closed(u32),
}

#[derive(Clone, Copy)]
pub(crate) enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    Undefined = 4,
}

struct Signal {
    id: u32,
    owner: CString,
    body: SignalBody,
}

enum SignalBody {
    Closed(u32),
    Invoked { generation: u64, key: CString },
}

struct Live {
    generation: u64,
    owner: CString,
    deadline: Option<Instant>,
    resident: bool,
    action_keys: Vec<String>,
    invoked: u8,
}

impl Live {
    fn expired(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }
}

#[derive(Default)]
struct State {
    ids: BTreeMap<u32, Live>,
    events: VecDeque<Event>,
    signals: VecDeque<Signal>,
    next_id: u32,
    generation: u64,
}

impl State {
    fn allocate(
        &mut self,
        replace: u32,
        owner: &CStr,
        actions: &[LiveNotificationButton],
        deadline: Option<Instant>,
        resident: bool,
    ) -> Option<(u32, u64)> {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let make_live = || Live {
            generation,
            owner: owner.to_owned(),
            deadline,
            resident,
            action_keys: actions.iter().map(|action| action.key.clone()).collect(),
            invoked: 0,
        };
        if replace != 0 {
            if let Some(live) = self.ids.get_mut(&replace) {
                if live.owner.as_c_str() == owner {
                    *live = make_live();
                    return Some((replace, generation));
                }
            }
        }
        if self.ids.len() >= MAX_LIVE {
            return None;
        }
        // At most MAX_LIVE ids can be occupied. Skip zero and live ids at wrap.
        for _ in 0..=MAX_LIVE {
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if let std::collections::btree_map::Entry::Vacant(slot) = self.ids.entry(self.next_id) {
                slot.insert(make_live());
                return Some((self.next_id, generation));
            }
        }
        None
    }

    fn retire(&mut self, id: u32, generation: Option<u64>, reason: u32) -> bool {
        if self.signals.len() >= MAX_SIGNALS
            || self
                .ids
                .get(&id)
                .is_none_or(|live| generation.is_some_and(|requested| requested != live.generation))
        {
            return false;
        }
        let Some(Live { owner, .. }) = self.ids.remove(&id) else {
            return false;
        };
        self.signals.push_back(Signal {
            id,
            owner,
            body: SignalBody::Closed(reason),
        });
        true
    }

    fn invoke(&mut self, id: u32, generation: u64, key: &str, now: Instant) -> bool {
        // Preserve the queue space needed to close every active notification.
        if self.signals.len() >= MAX_SIGNALS - MAX_LIVE {
            return false;
        }
        let Some(live) = self.ids.get_mut(&id) else {
            return false;
        };
        if live.generation != generation
            || live.expired(now)
            || (!live.resident && live.invoked != 0)
        {
            return false;
        }
        let Some(index) = live.action_keys.iter().position(|declared| declared == key) else {
            return false;
        };
        let Some(bit) = 1u8.checked_shl(index as u32) else {
            return false;
        };
        if live.invoked & bit != 0 {
            return false;
        }
        let Ok(key) = CString::new(key) else {
            return false;
        };
        live.invoked |= bit;
        self.signals.push_back(Signal {
            id,
            owner: live.owner.clone(),
            body: SignalBody::Invoked { generation, key },
        });
        true
    }

    fn take_signals(&mut self, now: Instant) -> (VecDeque<Signal>, bool) {
        let mut ready = VecDeque::new();
        let mut queued_closes = false;
        for signal in std::mem::take(&mut self.signals) {
            let SignalBody::Invoked { generation, .. } = &signal.body else {
                ready.push_back(signal);
                continue;
            };
            let id = signal.id;
            let Some(live) = self
                .ids
                .get(&id)
                .filter(|live| live.generation == *generation && !live.expired(now))
            else {
                continue;
            };
            if !live.resident {
                // Notify admission reserves room for a close event for every
                // live id. Keep the unicast callback before the close signal.
                if self.events.len() >= MAX_EVENTS {
                    continue;
                }
                let Some(live) = self.ids.remove(&id) else {
                    continue;
                };
                ready.push_back(signal);
                ready.push_back(Signal {
                    id,
                    owner: live.owner,
                    body: SignalBody::Closed(CloseReason::Dismissed as u32),
                });
                self.events.push_back(Event::Closed(id));
                queued_closes = true;
            } else {
                ready.push_back(signal);
            }
        }
        (ready, queued_closes)
    }
}

pub(crate) struct Monitor {
    state: Arc<Mutex<State>>,
    reader: UnixStream,
    worker_bell: UnixStream,
}

impl Monitor {
    pub fn start() -> io::Result<Option<Self>> {
        let Some(configuration) = PrivateBus::from_env() else {
            return Ok(None);
        };
        let (reader, mut event_bell) = UnixStream::pair()?;
        let (worker_input, worker_bell) = UnixStream::pair()?;
        for stream in [&reader, &event_bell, &worker_input, &worker_bell] {
            stream.set_nonblocking(true)?;
        }
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        let trace = std::env::var_os("VEYRA_DESKTOP_TRACE").as_deref() == Some("1".as_ref());
        thread::Builder::new()
            .name("veyra-notifications".into())
            .spawn(move || {
                if run(&configuration, &shared, worker_input, &mut event_bell).is_err() && trace {
                    // Deliberately never log source names or payloads.
                    eprintln!("veyra notifications private bus unavailable");
                }
            })?;
        Ok(Some(Self {
            state,
            reader,
            worker_bell,
        }))
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }

    pub fn drain(&self) -> (bool, Vec<Event>) {
        let alive = drain_bell(&self.reader);
        let events = self
            .state
            .lock()
            .map(|mut state| state.events.drain(..).collect())
            .unwrap_or_default();
        (alive, events)
    }

    pub fn invoke_if_current(&self, id: u32, generation: u64, key: &str) -> bool {
        if self
            .state
            .lock()
            .is_ok_and(|mut state| state.invoke(id, generation, key, Instant::now()))
        {
            ring(&self.worker_bell);
            true
        } else {
            false
        }
    }

    pub fn close_if_current(&self, id: u32, generation: u64, reason: CloseReason) -> bool {
        if self
            .state
            .lock()
            .is_ok_and(|mut state| state.retire(id, Some(generation), reason as u32))
        {
            ring(&self.worker_bell);
            true
        } else {
            false
        }
    }
}

fn ring(mut bell: &UnixStream) {
    // A full nonblocking bell is already readable; the queue is authoritative.
    while let Err(error) = bell.write(&[1]) {
        if error.kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
}

fn drain_bell(mut bell: &UnixStream) -> bool {
    let mut bytes = [0; 64];
    loop {
        match bell.read(&mut bytes) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return true,
            Err(_) => return false,
        }
    }
}

/// Give a launched child only the dedicated local bus, never an inherited
/// session address. This only inspects a raw socket and must run on the launch
/// worker, not the compositor's input/render loop.
pub(crate) fn verified_launch_bus_address() -> Option<String> {
    let config = PrivateBus::from_env()?;
    if !config.probe_launch_peer() {
        return None;
    }
    Some(config.address.to_str().ok()?.to_owned())
}

struct PrivateBus {
    address: CString,
    socket: PathBuf,
    uid: u32,
    socket_id: (u64, u64),
}

impl PrivateBus {
    fn from_env() -> Option<Self> {
        if std::env::var_os("VEYRA_NOTIFICATIONS").as_deref() != Some("isolated".as_ref()) {
            return None;
        }
        let directory = PathBuf::from(std::env::var_os("VEYRA_NOTIFICATION_BUS_DIR")?);
        let address = std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
        Self::verified(&directory, address.as_bytes())
    }

    fn verified(directory: &Path, address: &[u8]) -> Option<Self> {
        // SAFETY: geteuid has no pointers, returns credentials of this process.
        let uid = unsafe { libc::geteuid() };
        let runtime = PathBuf::from(format!("/run/user/{uid}"));
        let base = directory.parent()?;
        if base != Path::new("/tmp") && base != runtime {
            return None;
        }
        if !directory
            .file_name()?
            .as_bytes()
            .starts_with(b"veyra-notify.")
            || fs::canonicalize(directory).ok()? != directory
        {
            return None;
        }
        let meta = fs::symlink_metadata(directory).ok()?;
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
            return None;
        }
        let socket = directory.join("bus");
        let socket_bytes = socket.as_os_str().as_bytes();
        if socket_bytes.len() >= 100
            || !socket_bytes
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
        {
            return None;
        }
        if [b"unix:path=".as_slice(), socket_bytes].concat() != address {
            return None;
        }
        let meta = fs::symlink_metadata(&socket).ok()?;
        if !meta.file_type().is_socket() || meta.uid() != uid {
            return None;
        }
        let socket_id = (meta.dev(), meta.ino());
        if fs::metadata(runtime.join("bus")).is_ok_and(|m| socket_id == (m.dev(), m.ino())) {
            return None;
        }
        Some(Self {
            address: CString::new(address).ok()?,
            socket,
            uid,
            socket_id,
        })
    }

    fn socket_is_unchanged(&self) -> bool {
        fs::symlink_metadata(&self.socket).is_ok_and(|m| {
            m.file_type().is_socket() && m.uid() == self.uid && (m.dev(), m.ino()) == self.socket_id
        })
    }

    fn probe_launch_peer(&self) -> bool {
        if !self.socket_is_unchanged() {
            return false;
        }
        let Ok(socket) = connect_probe(&self.socket) else {
            return false;
        };
        self.attest_peer(socket.as_raw_fd())
    }

    fn attest_peer(&self, fd: c_int) -> bool {
        // SAFETY: getsockopt writes at most the correctly sized Linux ucred.
        let mut credentials = unsafe { std::mem::zeroed::<libc::ucred>() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let good = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut len,
            )
        } == 0;
        if !good
            || len as usize != std::mem::size_of::<libc::ucred>()
            || credentials.uid != self.uid
            || credentials.pid <= 0
            || !self.socket_is_unchanged()
        {
            return false;
        }
        let peer = PathBuf::from(format!("/proc/{}", credentials.pid));
        if fs::read_link(peer.join("exe"))
            .ok()
            .zip(fs::canonicalize("/usr/bin/dbus-daemon").ok())
            .is_none_or(|(actual, expected)| actual != expected)
        {
            return false;
        }
        let mut command = Vec::new();
        if File::open(peer.join("cmdline"))
            .and_then(|f| f.take(4097).read_to_end(&mut command))
            .is_err()
            || command.len() > 4096
        {
            return false;
        }
        // The listener must belong to a dbus-daemon explicitly started at
        // that exact ephemeral socket. A proxy, symlink, or session alias fails.
        let expected = [b"--address=".as_slice(), self.address.as_bytes()].concat();
        command.split(|&b| b == 0).any(|arg| arg == expected) && self.socket_is_unchanged()
    }
}

fn connect_probe(path: &Path) -> io::Result<OwnedFd> {
    // SAFETY: sockaddr_un is plain integer/char storage and permits zeros.
    let mut address = unsafe { std::mem::zeroed::<libc::sockaddr_un>() };
    let bytes = path.as_os_str().as_bytes();
    if !path.is_absolute() || bytes.len() >= address.sun_path.len() || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid private bus socket",
        ));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dest, &byte) in address.sun_path.iter_mut().zip(bytes) {
        *dest = byte as c_char;
    }
    let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
    // SAFETY: no pointers. CLOEXEC prevents the probe FD being inherited by
    // this child or any other worker's concurrently spawned child.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a newly allocated fd is now exclusively owned by this RAII object.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: initialized sockaddr_un is live and the address length includes
    // a trailing NUL within sun_path. Nonblocking AF_UNIX connect either
    // succeeds immediately or fails closed (including full backlog or EINTR).
    let result = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            len as libc::socklen_t,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    // The caller only asks SO_PEERCRED; it never sends D-Bus Hello, calls,
    // authentication bytes, or a name request on this short-lived probe.
    Ok(socket)
}

fn plain(value: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut spacing = false;
    let mut count = 0;
    for c in value.chars() {
        if c.is_whitespace() {
            spacing = !out.is_empty();
            continue;
        }
        if c.is_control()
            || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            continue;
        }
        if count + usize::from(spacing) >= limit {
            break;
        }
        if spacing {
            out.push(' ');
            count += 1;
            spacing = false;
        }
        out.push(c);
        count += 1;
    }
    out
}

fn timeout(value: i32, urgency: u8) -> u32 {
    match value {
        _ if urgency == 2 => 0,
        0 => 0,
        ..0 => 5_000,
        _ => value.clamp(1_000, 30_000) as u32,
    }
}

mod raw {
    use super::{c_char, c_int, c_long, c_uint, c_void};
    pub enum Connection {}
    pub enum Message {}
    // dbus-message.h public opaque storage for 32-/64-bit Linux ABIs.
    #[repr(C)]
    pub struct Iter {
        a: *mut c_void,
        b: *mut c_void,
        c: u32,
        rest: [c_int; 9],
        p: *mut c_void,
        q: *mut c_void,
    }
    #[link(name = "dbus-1")]
    unsafe extern "C" {
        pub fn dbus_connection_open_private(
            address: *const c_char,
            error: *mut c_void,
        ) -> *mut Connection;
        pub fn dbus_connection_close(connection: *mut Connection);
        pub fn dbus_connection_unref(connection: *mut Connection);
        pub fn dbus_connection_set_exit_on_disconnect(connection: *mut Connection, enabled: u32);
        pub fn dbus_connection_set_max_message_size(connection: *mut Connection, size: c_long);
        pub fn dbus_connection_set_max_received_size(connection: *mut Connection, size: c_long);
        pub fn dbus_connection_set_max_message_unix_fds(connection: *mut Connection, size: c_long);
        pub fn dbus_connection_set_max_received_unix_fds(connection: *mut Connection, size: c_long);
        pub fn dbus_connection_get_unix_fd(connection: *mut Connection, fd: *mut c_int) -> u32;
        pub fn dbus_bus_register(connection: *mut Connection, error: *mut c_void) -> u32;
        pub fn dbus_bus_request_name(
            connection: *mut Connection,
            name: *const c_char,
            flags: c_uint,
            error: *mut c_void,
        ) -> c_int;
        pub fn dbus_connection_read_write(connection: *mut Connection, timeout: c_int) -> u32;
        pub fn dbus_connection_has_messages_to_send(connection: *mut Connection) -> u32;
        pub fn dbus_connection_get_outgoing_size(connection: *mut Connection) -> c_long;
        pub fn dbus_connection_pop_message(connection: *mut Connection) -> *mut Message;
        pub fn dbus_connection_send_with_reply_and_block(
            connection: *mut Connection,
            message: *mut Message,
            timeout_ms: c_int,
            error: *mut c_void,
        ) -> *mut Message;
        pub fn dbus_connection_send(
            connection: *mut Connection,
            message: *mut Message,
            serial: *mut u32,
        ) -> u32;
        pub fn dbus_message_unref(message: *mut Message);
        pub fn dbus_message_get_type(message: *mut Message) -> c_int;
        pub fn dbus_message_get_no_reply(message: *mut Message) -> u32;
        pub fn dbus_message_get_path(message: *mut Message) -> *const c_char;
        pub fn dbus_message_get_interface(message: *mut Message) -> *const c_char;
        pub fn dbus_message_get_member(message: *mut Message) -> *const c_char;
        pub fn dbus_message_get_sender(message: *mut Message) -> *const c_char;
        #[cfg(test)]
        pub fn dbus_message_get_destination(message: *mut Message) -> *const c_char;
        pub fn dbus_message_has_signature(message: *mut Message, signature: *const c_char) -> u32;
        pub fn dbus_message_new_method_call(
            destination: *const c_char,
            path: *const c_char,
            iface: *const c_char,
            member: *const c_char,
        ) -> *mut Message;
        pub fn dbus_message_new_method_return(call: *mut Message) -> *mut Message;
        pub fn dbus_message_new_error(
            call: *mut Message,
            name: *const c_char,
            text: *const c_char,
        ) -> *mut Message;
        pub fn dbus_message_new_signal(
            path: *const c_char,
            iface: *const c_char,
            member: *const c_char,
        ) -> *mut Message;
        pub fn dbus_message_set_destination(message: *mut Message, dest: *const c_char) -> u32;
        pub fn dbus_message_iter_init(message: *mut Message, iter: *mut Iter) -> u32;
        pub fn dbus_message_iter_init_append(message: *mut Message, iter: *mut Iter);
        pub fn dbus_message_iter_next(iter: *mut Iter) -> u32;
        pub fn dbus_message_iter_get_arg_type(iter: *mut Iter) -> c_int;
        pub fn dbus_message_iter_recurse(iter: *mut Iter, child: *mut Iter);
        pub fn dbus_message_iter_get_basic(iter: *mut Iter, value: *mut c_void);
        pub fn dbus_message_iter_append_basic(
            iter: *mut Iter,
            kind: c_int,
            value: *const c_void,
        ) -> u32;
        pub fn dbus_message_iter_open_container(
            iter: *mut Iter,
            kind: c_int,
            sig: *const c_char,
            child: *mut Iter,
        ) -> u32;
        pub fn dbus_message_iter_close_container(iter: *mut Iter, child: *mut Iter) -> u32;
        pub fn dbus_message_iter_abandon_container_if_open(iter: *mut Iter, child: *mut Iter);
    }
}

struct Connection(NonNull<raw::Connection>);
impl Connection {
    fn connect(config: &PrivateBus) -> io::Result<(Self, c_int)> {
        // SAFETY: configured address is owned and nul-terminated. All raw
        // objects stay on this worker, and are individually reference-owned.
        let connection = Self(
            NonNull::new(unsafe {
                raw::dbus_connection_open_private(config.address.as_ptr(), ptr::null_mut())
            })
            .ok_or_else(|| io::Error::other("connecting private notification bus"))?,
        );
        let c = connection.0.as_ptr();
        let mut fd = -1;
        // SAFETY: valid private connection, fd points to writable int. Do
        // not register or request a name until peer credentials are verified.
        if unsafe { raw::dbus_connection_get_unix_fd(c, &mut fd) } == 0 || !config.attest_peer(fd) {
            return Err(io::Error::other("private notification bus not verified"));
        }
        // SAFETY: valid connection and standard libdbus calls; null disables
        // the optional error details and avoids logging external strings.
        unsafe {
            raw::dbus_connection_set_exit_on_disconnect(c, 0);
            raw::dbus_connection_set_max_message_size(c, MAX_WIRE);
            raw::dbus_connection_set_max_received_size(c, MAX_WIRE * 4);
            raw::dbus_connection_set_max_message_unix_fds(c, 0);
            raw::dbus_connection_set_max_received_unix_fds(c, 1);
            if raw::dbus_bus_register(c, ptr::null_mut()) == 0
                || raw::dbus_bus_request_name(c, SERVICE.as_ptr(), 4, ptr::null_mut()) != 1
            {
                return Err(io::Error::other("notification bus name unavailable"));
            }
        }
        Ok((connection, fd))
    }

    fn sender_pid(&self, owner: &CStr) -> Option<u32> {
        // SAFETY: all parameters are static D-Bus names; caller retains the
        // message reference while libdbus sends it.
        let mut query = Message::new(unsafe {
            raw::dbus_message_new_method_call(
                BUS.as_ptr(),
                BUS_OBJECT.as_ptr(),
                BUS.as_ptr(),
                c"GetConnectionUnixProcessID".as_ptr(),
            )
        })?;
        if !append_text(&mut query.append(), owner) {
            return None;
        }
        // Ask the private daemon, never trust a PID in the notification. This
        // bounded wait is on the bus worker and holds no compositor mutex.
        let reply = Message::new(unsafe {
            raw::dbus_connection_send_with_reply_and_block(
                self.0.as_ptr(),
                query.0.as_ptr(),
                CREDENTIAL_TIMEOUT_MS,
                ptr::null_mut(),
            )
        })?;
        if reply.header(raw::dbus_message_get_sender) != Some(BUS) || !reply.signature(c"u") {
            return None;
        }
        number(&mut reply.args(), b'u', 0u32).filter(|&pid| pid != 0)
    }

    fn send(&self, message: &Message) -> bool {
        // SAFETY: libdbus takes a separate message reference on queue success.
        unsafe {
            raw::dbus_connection_send(self.0.as_ptr(), message.0.as_ptr(), ptr::null_mut()) != 0
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: one private connection ref, never a shared cached session bus.
        unsafe {
            raw::dbus_connection_close(self.0.as_ptr());
            raw::dbus_connection_unref(self.0.as_ptr());
        }
    }
}

struct Message(NonNull<raw::Message>);
impl Drop for Message {
    fn drop(&mut self) {
        // SAFETY: one message ref acquired by new/pop.
        unsafe {
            raw::dbus_message_unref(self.0.as_ptr());
        }
    }
}
impl Message {
    fn new(raw: *mut raw::Message) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }

    fn header(
        &self,
        getter: unsafe extern "C" fn(*mut raw::Message) -> *const c_char,
    ) -> Option<&CStr> {
        // SAFETY: libdbus header strings live exactly as long as the message.
        let p = unsafe { getter(self.0.as_ptr()) };
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) })
    }

    fn signature(&self, signature: &CStr) -> bool {
        // SAFETY: live message and nul-terminated signature.
        unsafe { raw::dbus_message_has_signature(self.0.as_ptr(), signature.as_ptr()) != 0 }
    }

    fn reply(&self) -> Option<Self> {
        // SAFETY: live, validated method-call message.
        Self::new(unsafe { raw::dbus_message_new_method_return(self.0.as_ptr()) })
    }

    fn error(&self, name: &CStr, text: &CStr) -> Option<Self> {
        // SAFETY: live method-call message; static valid D-Bus strings.
        Self::new(unsafe {
            raw::dbus_message_new_error(self.0.as_ptr(), name.as_ptr(), text.as_ptr())
        })
    }

    fn args(&self) -> raw::Iter {
        // SAFETY: zero is the closed/empty storage; init sets the read iterator.
        let mut it = empty_iter();
        unsafe {
            raw::dbus_message_iter_init(self.0.as_ptr(), &mut it);
        }
        it
    }

    fn append(&mut self) -> raw::Iter {
        let mut it = empty_iter();
        // SAFETY: message uniquely owned here, init sets the append iterator.
        unsafe {
            raw::dbus_message_iter_init_append(self.0.as_ptr(), &mut it);
        }
        it
    }
}
fn empty_iter() -> raw::Iter {
    // SAFETY: this public libdbus opaque iterator's C closed initializer is all zero.
    unsafe { std::mem::zeroed() }
}
fn next(iter: &mut raw::Iter) -> bool {
    // SAFETY: caller only advances initialized read iterators.
    unsafe { raw::dbus_message_iter_next(iter) != 0 }
}
fn kind(iter: &mut raw::Iter) -> u8 {
    // SAFETY: initialized read iterator, libdbus validates the wire value.
    unsafe { raw::dbus_message_iter_get_arg_type(iter) as u8 }
}
fn nested(iter: &mut raw::Iter) -> raw::Iter {
    let mut child = empty_iter();
    // SAFETY: caller guarantees a container, child storage is writable.
    unsafe {
        raw::dbus_message_iter_recurse(iter, &mut child);
    }
    child
}
fn text_arg(iter: &mut raw::Iter) -> Option<String> {
    if kind(iter) != b's' {
        return None;
    }
    let mut p = ptr::null::<c_char>();
    // SAFETY: arg checked as string, C API writes a pointer. Copy before the
    // iterator or its owning message can be released.
    unsafe {
        raw::dbus_message_iter_get_basic(iter, (&mut p as *mut *const c_char).cast());
    }
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}
fn number<T: Copy>(iter: &mut raw::Iter, expect: u8, mut value: T) -> Option<T> {
    if kind(iter) != expect {
        return None;
    }
    // SAFETY: all callers use the exact scalar ABI for the matching kind:
    // 'u'/'b' = u32, 'i' = i32, 'y' = u8.
    unsafe {
        raw::dbus_message_iter_get_basic(iter, (&mut value as *mut T).cast());
    }
    Some(value)
}
fn append_num(iter: &mut raw::Iter, value: u32) -> bool {
    // SAFETY: 'u' is 32-bit unsigned and iterator is append-initialized.
    unsafe {
        raw::dbus_message_iter_append_basic(iter, b'u'.into(), (&value as *const u32).cast()) != 0
    }
}
fn append_text(iter: &mut raw::Iter, value: &CStr) -> bool {
    let p = value.as_ptr();
    // SAFETY: string append expects pointer-to-C-string-pointer and copies it.
    unsafe {
        raw::dbus_message_iter_append_basic(iter, b's'.into(), (&p as *const *const c_char).cast())
            != 0
    }
}

fn server_info(call: &Message) -> Option<Message> {
    let mut reply = call.reply()?;
    let mut out = reply.append();
    let version = CString::new(env!("CARGO_PKG_VERSION")).ok()?;
    [c"Veyra", c"Veyra", version.as_c_str(), c"1.2"]
        .into_iter()
        .all(|s| append_text(&mut out, s))
        .then_some(reply)
}

fn capabilities(call: &Message) -> Option<Message> {
    let mut reply = call.reply()?;
    let mut out = reply.append();
    let mut strings = empty_iter();
    // SAFETY: out is initialized, 'a' with contained signature 's'.
    if unsafe {
        raw::dbus_message_iter_open_container(&mut out, b'a'.into(), c"s".as_ptr(), &mut strings)
    } == 0
    {
        return None;
    }
    let ok = append_text(&mut strings, c"body")
        && append_text(&mut strings, c"actions")
        && unsafe { raw::dbus_message_iter_close_container(&mut out, &mut strings) } != 0;
    if !ok {
        // SAFETY: child is open/closed initialized; API checks before abandoning.
        unsafe {
            raw::dbus_message_iter_abandon_container_if_open(&mut out, &mut strings);
        }
    }
    ok.then_some(reply)
}

fn bounded_actions(
    pairs: impl IntoIterator<Item = (String, String)>,
) -> Vec<LiveNotificationButton> {
    let mut actions: Vec<LiveNotificationButton> = Vec::new();
    let mut named = 0;
    for (key, label) in pairs.into_iter().take(MAX_ACTION_PAIRS) {
        // A key is opaque and returned verbatim in a signal. Never interpret
        // it as a path, URL, action executable or command.
        if key.is_empty()
            || key.len() > MAX_ACTION_KEY
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
            || actions.iter().any(|action| action.key == key)
        {
            continue;
        }
        let label = plain(&label, MAX_ACTION_LABEL);
        if key != DEFAULT_ACTION {
            if named == MAX_NAMED_ACTIONS || label.is_empty() {
                continue;
            }
            named += 1;
        }
        actions.push(LiveNotificationButton { key, label });
    }
    actions
}

fn parse_actions(args: &mut raw::Iter) -> Vec<LiveNotificationButton> {
    if kind(args) != b'a' {
        return Vec::new();
    }
    let mut entries = nested(args);
    bounded_actions(std::iter::from_fn(|| {
        let key = text_arg(&mut entries)?;
        if !next(&mut entries) {
            return None;
        }
        let label = text_arg(&mut entries)?;
        next(&mut entries);
        Some((key, label))
    }))
}

struct NotifyRequest {
    replace: u32,
    notification: Notification,
    icon_name: Option<String>,
    desktop_entry: Option<String>,
    resident: bool,
}

fn icon_name(value: String) -> Option<String> {
    let bytes = value.as_bytes();
    (bytes.len() <= MAX_ICON_NAME
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
        && !value.contains("..")
        && !value.ends_with('.'))
    .then_some(value)
}

fn sender_executable(pid: u32, uid: u32) -> Option<PathBuf> {
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    let before = fs::symlink_metadata(&proc_dir).ok()?;
    if !before.is_dir() || before.uid() != uid {
        return None;
    }
    let executable = fs::read_link(proc_dir.join("exe")).ok()?;
    let after = fs::symlink_metadata(&proc_dir).ok()?;
    // Fail closed for exited/reused PIDs, deleted executables, and Linux
    // processes whose executable identity our UID is not allowed to inspect.
    (after.uid() == uid
        && (after.dev(), after.ino()) == (before.dev(), before.ino())
        && executable.is_absolute()
        && !executable.as_os_str().as_bytes().ends_with(b" (deleted)"))
    .then_some(executable)
}

fn parse_notify(message: &Message, owner: &CStr) -> Option<NotifyRequest> {
    if !message.signature(c"susssasa{sv}i") {
        return None;
    }
    let mut args = message.args();
    let app = plain(&text_arg(&mut args)?, MAX_APP_NAME);
    next(&mut args);
    let replace = number(&mut args, b'u', 0u32)?;
    next(&mut args);
    let icon_name_arg = icon_name(text_arg(&mut args)?);
    next(&mut args);
    let title = plain(&text_arg(&mut args)?, 96);
    next(&mut args);
    let body = plain(&text_arg(&mut args)?, 512);
    next(&mut args);
    let actions = parse_actions(&mut args);
    next(&mut args);
    if kind(&mut args) != b'a' {
        return None;
    }
    let mut urgency = 1;
    let mut transient = false;
    let mut suppress_sound = false;
    let mut resident = false;
    let mut desktop_entry = None;
    let mut hints = nested(&mut args);
    for _ in 0..64 {
        if kind(&mut hints) != b'e' {
            break;
        }
        let mut pair = nested(&mut hints);
        let key = text_arg(&mut pair)?;
        if next(&mut pair) && kind(&mut pair) == b'v' {
            let mut value = nested(&mut pair);
            match key.as_str() {
                "urgency" => {
                    urgency = number(&mut value, b'y', 0u8)
                        .filter(|&v| v <= 2)
                        .unwrap_or(1)
                }
                "transient" => transient = number(&mut value, b'b', 0u32) == Some(1),
                "suppress-sound" => suppress_sound = number(&mut value, b'b', 0u32) == Some(1),
                "resident" => resident = number(&mut value, b'b', 0u32) == Some(1),
                "desktop-entry" => desktop_entry = text_arg(&mut value).and_then(icon_name),
                _ => {}
            }
        }
        if !next(&mut hints) {
            break;
        }
    }
    next(&mut args);
    let duration = number(&mut args, b'i', 0i32)?;
    Some(NotifyRequest {
        replace,
        icon_name: icon_name_arg,
        desktop_entry,
        resident,
        notification: Notification {
            id: 0,
            generation: 0,
            sender: owner.to_str().ok()?.to_owned(),
            app: if app.is_empty() {
                "Приложение".into()
            } else {
                app
            },
            title: if title.is_empty() {
                "Уведомление".into()
            } else {
                title
            },
            body,
            timeout_ms: timeout(duration, urgency),
            urgency,
            transient,
            suppress_sound,
            icon: None,
            desktop_id: None,
            dock_app: None,
            actions,
        },
    })
}

const INTROSPECT: &CStr = c"<node><interface name='org.freedesktop.DBus.Introspectable'><method name='Introspect'><arg type='s' direction='out'/></method></interface><interface name='org.freedesktop.Notifications'><method name='GetCapabilities'><arg name='capabilities' type='as' direction='out'/></method><method name='GetServerInformation'><arg type='s' direction='out'/><arg type='s' direction='out'/><arg type='s' direction='out'/><arg type='s' direction='out'/></method><method name='Notify'><arg type='s'/><arg type='u'/><arg type='s'/><arg type='s'/><arg type='s'/><arg type='as'/><arg type='a{sv}'/><arg type='i'/><arg type='u' direction='out'/></method><method name='CloseNotification'><arg type='u'/></method><signal name='NotificationClosed'><arg type='u'/><arg type='u'/></signal><signal name='ActionInvoked'><arg type='u'/><arg type='s'/></signal></interface></node>";

fn handle(
    call: &Message,
    connection: &Connection,
    resolver: &mut Resolver,
    uid: u32,
    shared: &Mutex<State>,
    event_bell: &UnixStream,
) -> Option<Message> {
    // SAFETY: raw read-only access to live message; 1 is METHOD_CALL.
    if unsafe { raw::dbus_message_get_type(call.0.as_ptr()) } != 1 {
        return None;
    }
    let path = call.header(raw::dbus_message_get_path);
    let iface = call.header(raw::dbus_message_get_interface);
    let member = call.header(raw::dbus_message_get_member)?;
    let bad = || {
        call.error(
            c"org.freedesktop.DBus.Error.InvalidArgs",
            c"Invalid notification request.",
        )
    };
    let limit = || {
        call.error(
            c"org.freedesktop.DBus.Error.LimitsExceeded",
            c"Notification limit reached.",
        )
    };
    if path != Some(OBJECT) {
        return call.error(
            c"org.freedesktop.DBus.Error.UnknownObject",
            c"Unknown notification object.",
        );
    }
    if iface == Some(c"org.freedesktop.DBus.Introspectable")
        && member == c"Introspect"
        && call.signature(c"")
    {
        let mut reply = call.reply()?;
        return append_text(&mut reply.append(), INTROSPECT).then_some(reply);
    }
    if iface == Some(c"org.freedesktop.DBus.Peer") && member == c"Ping" && call.signature(c"") {
        return call.reply();
    }
    if iface.is_some_and(|i| i != SERVICE) {
        return call.error(
            c"org.freedesktop.DBus.Error.UnknownInterface",
            c"Unknown notification interface.",
        );
    }
    match member.to_bytes() {
        b"GetCapabilities" if call.signature(c"") => capabilities(call),
        b"GetServerInformation" if call.signature(c"") => server_info(call),
        b"Notify" | b"CloseNotification" => {
            let Some(owner) = call
                .header(raw::dbus_message_get_sender)
                .filter(|s| s.to_bytes().starts_with(b":") && s.to_bytes().len() <= 64)
            else {
                return bad();
            };
            if member == c"Notify" {
                let Some(NotifyRequest {
                    replace,
                    mut notification,
                    icon_name,
                    desktop_entry,
                    resident,
                }) = parse_notify(call, owner)
                else {
                    return bad();
                };
                // Return promptly on existing backpressure before any optional artwork work.
                if shared.lock().ok()?.events.len() >= MAX_EVENTS - MAX_LIVE {
                    return limit();
                }
                if icon_name.is_some() || desktop_entry.is_some() {
                    let sender_exe = connection
                        .sender_pid(owner)
                        .and_then(|pid| sender_executable(pid, uid));
                    let source = sender_exe.as_deref().and_then(|exe| {
                        resolver.resolve(
                            icon_name.as_deref().unwrap_or(""),
                            desktop_entry.as_deref(),
                            Some(exe),
                        )
                    });
                    if let Some(source) = source {
                        notification.apply_verified_application(source);
                    }
                }
                let mut reply = call.reply()?;
                let mut state = shared.lock().ok()?;
                if state.events.len() >= MAX_EVENTS - MAX_LIVE {
                    return limit();
                }
                let deadline = (notification.timeout_ms != 0).then(|| {
                    Instant::now() + Duration::from_millis(u64::from(notification.timeout_ms))
                });
                let Some((id, generation)) =
                    state.allocate(replace, owner, &notification.actions, deadline, resident)
                else {
                    return limit();
                };
                if !append_num(&mut reply.append(), id) {
                    return None;
                }
                notification.id = id;
                notification.generation = generation;
                state.events.push_back(Event::Notify(notification));
                ring(event_bell);
                Some(reply)
            } else {
                if !call.signature(c"u") {
                    return bad();
                }
                let id = number(&mut call.args(), b'u', 0u32)?;
                let reply = call.reply()?;
                let mut state = shared.lock().ok()?;
                if state
                    .ids
                    .get(&id)
                    .is_none_or(|v| v.owner.as_c_str() != owner)
                {
                    return bad();
                }
                if state.events.len() >= MAX_EVENTS || !state.retire(id, None, 3) {
                    return limit();
                }
                state.events.push_back(Event::Closed(id));
                ring(event_bell);
                Some(reply)
            }
        }
        b"GetCapabilities" | b"GetServerInformation" => bad(),
        _ => call.error(
            c"org.freedesktop.DBus.Error.UnknownMethod",
            c"Unknown notification method.",
        ),
    }
}

fn signal_message(signal: &Signal) -> Option<Message> {
    let member = match &signal.body {
        SignalBody::Closed(_) => c"NotificationClosed",
        SignalBody::Invoked { .. } => c"ActionInvoked",
    };
    // SAFETY: path/interface/member are static valid, owner is bus-validated.
    let mut msg = Message::new(unsafe {
        raw::dbus_message_new_signal(OBJECT.as_ptr(), SERVICE.as_ptr(), member.as_ptr())
    })?;
    if unsafe { raw::dbus_message_set_destination(msg.0.as_ptr(), signal.owner.as_ptr()) } == 0 {
        return None;
    }
    let mut args = msg.append();
    if !append_num(&mut args, signal.id) {
        return None;
    }
    match &signal.body {
        SignalBody::Closed(reason) => append_num(&mut args, *reason).then_some(msg),
        SignalBody::Invoked { key, .. } => append_text(&mut args, key).then_some(msg),
    }
}

fn run(
    config: &PrivateBus,
    state: &Mutex<State>,
    input: UnixStream,
    event_bell: &mut UnixStream,
) -> io::Result<()> {
    let (connection, fd) = Connection::connect(config)?;
    let raw = connection.0.as_ptr();
    // Test artwork is disabled in release and considered only after the demo
    // daemon has been attested and the notification bus name acquired.
    #[cfg(debug_assertions)]
    let mut resolver = Resolver::test_xvfb()
        .unwrap_or_else(Resolver::new)
        .notification_resolution();
    #[cfg(not(debug_assertions))]
    let mut resolver = Resolver::new().notification_resolution();
    if let Ok(mut data) = state.lock() {
        data.events.push_back(Event::Ready);
        ring(event_bell);
    }
    let mut more = false;
    loop {
        let mut fds = [
            libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: input.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: live connection, polling its FD without reading it directly.
        if unsafe { raw::dbus_connection_has_messages_to_send(raw) } != 0 {
            fds[0].events |= libc::POLLOUT;
        }
        let result =
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, if more { 0 } else { -1 }) };
        if result < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if fds[1].revents != 0 && !drain_bell(&input) {
            return Ok(());
        }
        // SAFETY: libdbus owns framing, read_write(0) never blocks here.
        if unsafe { raw::dbus_connection_read_write(raw, 0) } == 0
            || (fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0
        {
            return Ok(());
        }
        more = true;
        // Bounded dispatch quota gives closes and shutdown a chance even
        // when a sender continuously floods the isolated bus.
        for _ in 0..64 {
            let Some(call) = Message::new(unsafe { raw::dbus_connection_pop_message(raw) }) else {
                more = false;
                break;
            };
            let reply = handle(
                &call,
                &connection,
                &mut resolver,
                config.uid,
                state,
                event_bell,
            );
            if let Some(reply) = reply
                && unsafe { raw::dbus_message_get_no_reply(call.0.as_ptr()) } == 0
            {
                connection.send(&reply);
            }
        }
        let (signals, queued_closes) = state
            .lock()
            .map(|mut s| s.take_signals(Instant::now()))
            .unwrap_or_default();
        if queued_closes {
            ring(event_bell);
        }
        for signal in signals {
            if let Some(msg) = signal_message(&signal) {
                connection.send(&msg);
            }
        }
        // An unresponsive private daemon must not cause unbounded replies.
        if unsafe { raw::dbus_connection_get_outgoing_size(raw) } > MAX_WIRE * 8 {
            return Err(io::Error::other("notification bus backpressure"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_only_address_and_permissions() {
        let directory = tempfile::Builder::new()
            .prefix("veyra-notify.")
            .tempdir_in("/tmp")
            .unwrap();
        let address = format!("unix:path={}/bus", directory.path().display());
        assert!(PrivateBus::verified(directory.path(), b"unix:path=/run/user/1000/bus").is_none());
        assert!(PrivateBus::verified(directory.path(), address.as_bytes()).is_none());
        let socket = std::os::unix::net::UnixListener::bind(directory.path().join("bus")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(PrivateBus::verified(directory.path(), address.as_bytes()).is_some());
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(PrivateBus::verified(directory.path(), address.as_bytes()).is_none());
        drop(socket);
    }

    #[test]
    fn launch_probe_rejects_non_daemon_and_socket_replacement() {
        use std::os::unix::{fs::PermissionsExt, net::UnixListener};

        let path = tempfile::Builder::new()
            .prefix("veyra-notify.")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(path.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let bus = path.path().join("bus");
        let fake = UnixListener::bind(&bus).unwrap();
        let address = format!("unix:path={}", bus.display());
        let config = PrivateBus::verified(path.path(), address.as_bytes()).unwrap();
        assert!(config.socket_is_unchanged());
        assert!(!config.probe_launch_peer());
        fs::rename(&bus, path.path().join("old-socket")).unwrap();
        let _new_fake = UnixListener::bind(&bus).unwrap();
        assert!(!config.socket_is_unchanged());
        assert!(!config.probe_launch_peer());
        drop(fake);
    }

    #[test]
    #[ignore = "starts a real disposable dbus-daemon on a temporary local socket"]
    fn launch_probe_attests_private_daemon_without_registering() {
        use std::{
            os::unix::fs::PermissionsExt,
            process::{Child, Command, Stdio},
        };
        struct KillOnDrop(Child);
        impl Drop for KillOnDrop {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let path = tempfile::Builder::new()
            .prefix("veyra-notify.")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(path.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let bus = path.path().join("bus");
        let address = format!("unix:path={}", bus.display());
        let daemon_config = path.path().join("bus.conf");
        fs::write(
            &daemon_config,
            format!("<busconfig><type>session</type><listen>{address}</listen><auth>EXTERNAL</auth></busconfig>"),
        )
        .unwrap();
        let mut daemon = KillOnDrop(
            Command::new("/usr/bin/dbus-daemon")
                .arg(format!("--config-file={}", daemon_config.display()))
                .arg(format!("--address={address}"))
                .args(["--nofork", "--nopidfile"])
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let mut configuration = None;
        for _ in 0..80 {
            if let Some(candidate) = PrivateBus::verified(path.path(), address.as_bytes()) {
                configuration = Some(candidate);
                break;
            }
            assert!(
                daemon.0.try_wait().unwrap().is_none(),
                "private daemon exited"
            );
            thread::sleep(Duration::from_millis(15));
        }
        let configuration = configuration.expect("private test socket never appeared");
        assert!(configuration.probe_launch_peer());
        assert_eq!(configuration.address.to_str().unwrap(), address);
    }

    #[test]
    fn owner_ids_limits_and_close_only_once() {
        let mut s = State::default();
        let (a, a_generation) = s.allocate(0, c":1.2", &[], None, false).unwrap();
        let (replacement, current_generation) = s.allocate(a, c":1.2", &[], None, false).unwrap();
        assert_eq!(replacement, a);
        assert_ne!(current_generation, a_generation);
        let (b, _) = s.allocate(a, c":1.3", &[], None, false).unwrap();
        assert_ne!(a, b);
        assert!(!s.retire(a, Some(a_generation), CloseReason::Expired as u32));
        assert!(s.retire(a, Some(current_generation), CloseReason::Dismissed as u32));
        assert!(!s.retire(a, None, CloseReason::Undefined as u32));
        let signal = s.signals.pop_front().unwrap();
        assert_eq!((signal.id, signal.owner.as_c_str()), (a, c":1.2"));
        assert!(matches!(signal.body, SignalBody::Closed(2)));
        for _ in 1..MAX_LIVE {
            assert!(s.allocate(0, c":1.2", &[], None, false).is_some());
        }
        assert_eq!(s.allocate(0, c":1.3", &[], None, false), None);
        assert_eq!(
            s.allocate(b, c":1.3", &[], None, false).map(|(id, _)| id),
            Some(b)
        );
    }

    #[test]
    fn parses_bounded_actions_without_inventing_keys_or_labels() {
        let actions = bounded_actions([
            ("".into(), "Invalid".into()),
            ("file:///tmp/x".into(), "Invalid".into()),
            ("x".repeat(MAX_ACTION_KEY + 1), "Invalid".into()),
            ("ignore".into(), " ".into()),
            ("accept".into(), "  Подтвердить ".into()),
            ("accept".into(), "Duplicate".into()),
            ("reply".into(), "Ответить".into()),
            ("archive".into(), "а".repeat(MAX_ACTION_LABEL + 1)),
            ("extra".into(), "Refused by bound".into()),
            ("default".into(), "".into()),
        ]);
        assert_eq!(
            actions
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>(),
            ["accept", "reply", "archive", "default"]
        );
        assert_eq!(actions[0].label, "Подтвердить");
        assert_eq!(actions[2].label.chars().count(), MAX_ACTION_LABEL);
    }

    #[test]
    fn action_is_unicast_once_and_revision_and_deadline_bound() {
        let now = Instant::now();
        let actions = bounded_actions([("open".into(), "Открыть".into())]);
        let mut state = State::default();
        let (id, generation) = state
            .allocate(
                0,
                c":1.77",
                &actions,
                Some(now + Duration::from_secs(1)),
                true,
            )
            .unwrap();
        assert!(!state.invoke(id, generation, "unknown", now));
        assert!(!state.invoke(id, generation + 1, "open", now));
        assert!(state.invoke(id, generation, "open", now));
        assert!(!state.invoke(id, generation, "open", now));
        let signal = state.take_signals(now).0.pop_front().unwrap();
        assert_eq!(signal.owner.as_c_str(), c":1.77");
        let message = signal_message(&signal).unwrap();
        assert_eq!(
            message.header(raw::dbus_message_get_member),
            Some(c"ActionInvoked")
        );
        assert_eq!(
            message.header(raw::dbus_message_get_destination),
            Some(c":1.77")
        );
        assert!(message.signature(c"us"));
        let mut args = message.args();
        assert_eq!(number(&mut args, b'u', 0u32), Some(id));
        assert!(next(&mut args));
        assert_eq!(text_arg(&mut args).as_deref(), Some("open"));
        let (_, updated) = state
            .allocate(
                id,
                c":1.77",
                &actions,
                Some(now + Duration::from_secs(1)),
                true,
            )
            .unwrap();
        assert!(!state.invoke(id, generation, "open", now));
        assert!(state.invoke(id, updated, "open", now));
        assert!(
            state
                .take_signals(now + Duration::from_secs(1))
                .0
                .is_empty()
        );
        let (_, updated) = state
            .allocate(
                id,
                c":1.77",
                &actions,
                Some(now + Duration::from_secs(1)),
                true,
            )
            .unwrap();
        assert!(!state.invoke(id, updated, "open", now + Duration::from_secs(1)));
        assert!(state.invoke(id, updated, "open", now));
        let (_, _) = state.allocate(id, c":1.77", &actions, None, true).unwrap();
        assert!(state.take_signals(now).0.is_empty());
    }

    #[test]
    fn nonresident_action_retires_after_the_callback_in_wire_order() {
        let now = Instant::now();
        let actions = bounded_actions([
            ("default".into(), "".into()),
            ("other".into(), "Другое".into()),
        ]);
        let mut state = State::default();
        let (id, generation) = state.allocate(0, c":1.45", &actions, None, false).unwrap();
        assert!(state.invoke(id, generation, "default", now));
        assert!(!state.invoke(id, generation, "other", now));
        let (mut signals, closed) = state.take_signals(now);
        assert!(closed);
        assert!(matches!(
            signals.pop_front().unwrap().body,
            SignalBody::Invoked { .. }
        ));
        assert!(matches!(
            signals.pop_front().unwrap().body,
            SignalBody::Closed(2)
        ));
        assert!(matches!(state.events.pop_front(), Some(Event::Closed(exact)) if exact == id));
        assert!(!state.ids.contains_key(&id));
        assert!(!state.invoke(id, generation, "default", now));
        assert!(!state.retire(id, Some(generation), 3));
    }

    #[test]
    fn canonical_app_name_does_not_depend_on_an_icon() {
        let mut notification = Notification {
            id: 1,
            generation: 4,
            sender: ":1.2".into(),
            app: "Присланное имя".into(),
            title: "Обычное уведомление".into(),
            body: "Текст".into(),
            timeout_ms: 5_000,
            urgency: 1,
            transient: false,
            suppress_sound: false,
            icon: None,
            desktop_id: None,
            dock_app: None,
            actions: Vec::new(),
        };
        assert_eq!(notification.app, "Присланное имя");
        assert!(notification.desktop_id.is_none());
        notification.apply_verified_application(VerifiedApplication {
            name: None,
            icon: None,
            desktop_id: "org.veyra.Test".into(),
            dock_app: None,
        });
        assert_eq!(notification.app, "org.veyra.Test");
        assert_eq!(notification.desktop_id.as_deref(), Some("org.veyra.Test"));
        notification.apply_verified_application(VerifiedApplication {
            name: Some("  ".into()),
            icon: None,
            desktop_id: "org.veyra.Test".into(),
            dock_app: None,
        });
        assert_eq!(notification.app, "org.veyra.Test");
        notification.apply_verified_application(VerifiedApplication {
            name: Some("  Проверенное приложение  ".into()),
            icon: None,
            desktop_id: "org.veyra.Test".into(),
            dock_app: None,
        });
        assert_eq!(notification.app, "Проверенное приложение");
        assert_eq!(notification.sender, ":1.2");
        assert_eq!(notification.title, "Обычное уведомление");
        assert_eq!(notification.body, "Текст");
        assert!(notification.icon.is_none());
        notification.apply_verified_application(VerifiedApplication {
            name: Some("я".repeat(MAX_APP_NAME + 1)),
            icon: None,
            desktop_id: "org.veyra.Test".into(),
            dock_app: None,
        });
        assert_eq!(notification.app.chars().count(), MAX_APP_NAME);
    }

    #[test]
    fn notification_artwork_names_are_not_paths_or_urls() {
        for rejected in [
            "",
            "/usr/share/icons/test.png",
            "../test",
            "local/test",
            r"C:\test",
            "https://example.test/fake.png",
            "https:fake",
            "file:///tmp/fake.png",
            "data:image/png;base64,AA",
            "test%2Fsecret",
            "org..test",
            "ok.",
            ".hidden",
            "same state",
            "тест",
            "x\n",
        ] {
            assert_eq!(icon_name(rejected.to_owned()), None);
        }
        assert_eq!(icon_name("a".repeat(MAX_ICON_NAME + 1)), None);
        for accepted in ["org.Veyra.Test.desktop", "some-PNG_icon", "a"] {
            assert_eq!(icon_name(accepted.to_owned()).as_deref(), Some(accepted));
        }
    }

    #[test]
    fn resolved_executable_matches_same_uid_process_only() {
        // SAFETY: geteuid reads the current task credentials, no pointers.
        let uid = unsafe { libc::geteuid() };
        let pid = std::process::id();
        assert_eq!(
            sender_executable(pid, uid).as_deref(),
            std::env::current_exe().ok().as_deref(),
        );
        assert!(sender_executable(pid, uid.wrapping_add(1)).is_none());
        assert!(sender_executable(u32::MAX, uid).is_none());
    }

    #[test]
    fn plain_text_and_small_timeouts() {
        assert_eq!(plain("  Раз\n\tДва\u{202e}  три  ", 7), "Раз Два");
        assert_eq!(plain("<a href='x'>Текст</a>", 32), "<a href='x'>Текст</a>");
        assert_eq!(
            (
                timeout(-1, 1),
                timeout(0, 1),
                timeout(-1, 2),
                timeout(2_000, 2),
                timeout(60, 1),
                timeout(100_000, 1)
            ),
            (5000, 0, 0, 0, 1000, 30_000)
        );
        assert_eq!(CloseReason::Expired as u32, 1);
    }
}
