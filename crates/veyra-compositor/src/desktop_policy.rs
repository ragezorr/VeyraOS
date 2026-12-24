//! The nested desktop may launch only its allowlisted sibling native clients.
use smithay::{
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Size},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    io::{self, Write},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{
            net::{UnixDatagram, UnixStream},
            process::CommandExt,
        },
    },
    path::PathBuf,
    process::{Child, Command},
    time::{Duration, Instant},
};
use veyra_shell::{App, Layout};
use veyra_ui::files_menu_ipc::{Action, Availability, FD_ENV, Request};
use veyra_ui::native_lifecycle;
use veyra_ui::system_control_ipc as controls;

pub(crate) const FILES_PROGRESS_APP_ID: &str = "local.veyra.Files.Progress";
pub(crate) const FILES_PROGRESS_SIZE: (i32, i32) = (405, 84);

pub(crate) fn matches_toplevel_app_id(surface: &WlSurface, expected: &str) -> bool {
    with_states(surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|attrs| {
                attrs
                    .lock()
                    .ok()
                    .map(|attrs| attrs.app_id.as_deref() == Some(expected))
            })
            .unwrap_or(false)
    })
}

/// Initial client window position, relative to the owner's desktop tiles.
/// Keep the main toolbar and sidebar exposed where the output permits it.
pub(crate) fn files_progress_position(
    owner: (i32, i32),
    owner_width: i32,
    child: Size<i32, Logical>,
    output: Size<i32, Logical>,
    menu_bottom: i32,
    dock_top: i32,
) -> (i32, i32) {
    let rail = match owner_width {
        701.. => (owner_width as f32 * 0.188).clamp(148., 170.),
        561..=700 => 119.,
        310..=560 => 110.,
        _ => 85.,
    }
    .min(owner_width.max(0) as f32 * 0.42)
    .ceil() as i32;
    let right = (output.w - child.w).max(0);
    let bottom = (output.h - child.h).max(0);
    let top = menu_bottom.clamp(0, bottom);
    let above_dock = (dock_top - child.h - 8).clamp(top, bottom);
    (
        (owner.0 + (owner_width - child.w - 10).max(rail + 8)).clamp(0, right),
        (owner.1 + 58).clamp(top, above_dock),
    )
}

struct FilesMenu {
    socket: UnixDatagram,
    availability: Option<Availability>,
    dispatched: Option<u64>,
}

struct SettingsControl {
    socket: UnixDatagram,
    last_sequence: u64,
    interest: controls::Interest,
    sent_generation: Option<u64>,
}

pub(crate) enum ControlDelivery {
    Sent,
    Retry,
    NoPeer,
}

const DND_KEY_ENV: &str = "VEYRA_FILES_DND_KEY_FD";
const EXTRA_FILES_MAX: usize = 4;

fn session_drag_key() -> Option<[u8; 32]> {
    let mut key = [0u8; 32];
    let mut pos = 0;
    while pos < key.len() {
        let n = unsafe { libc::getrandom(key[pos..].as_mut_ptr().cast(), key.len() - pos, 0) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if n <= 0 {
            return None;
        }
        pos += n as usize;
    }
    Some(key)
}
/// Never expose the session key in argv, environment values or to unrelated
/// application children. The anonymous stream is closed after spawn/read.
fn drag_key_fd(command: &mut Command, key: Option<&[u8; 32]>) -> io::Result<Option<UnixStream>> {
    command.env_remove(DND_KEY_ENV);
    let Some(key) = key else { return Ok(None) };
    let (mut sender, receiver) = UnixStream::pair()?;
    sender.write_all(key)?;
    sender.shutdown(std::net::Shutdown::Write)?;
    let fd = receiver.as_raw_fd();
    command.env(DND_KEY_ENV, fd.to_string());
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(Some(receiver))
}

pub struct Desktop {
    socket: PathBuf,
    children: [Option<Child>; App::COUNT],
    extra_files: Vec<Child>,
    extra_wait_until: Option<Instant>,
    drag_key: Option<[u8; 32]>,
    last_exit: [Option<(u32, bool)>; App::COUNT],
    lifecycle: [Option<UnixDatagram>; App::COUNT],
    wait_until: [Option<Instant>; App::COUNT],
    legacy_two: bool,
    files_menu: Option<FilesMenu>,
    settings_control: Option<SettingsControl>,
    controls_available: bool,
    notification_dir: Option<PathBuf>,
    pub pressed: Option<(veyra_shell::DockTarget, u64)>,
    pub trace: bool,
}

impl Desktop {
    pub fn new(socket: PathBuf, legacy_two: bool) -> Self {
        Self {
            socket,
            children: std::array::from_fn(|_| None),
            extra_files: Vec::new(),
            extra_wait_until: None,
            drag_key: session_drag_key(),
            last_exit: [None; App::COUNT],
            lifecycle: std::array::from_fn(|_| None),
            wait_until: [None; App::COUNT],
            legacy_two,
            files_menu: None,
            settings_control: None,
            controls_available: false,
            notification_dir: None,
            pressed: None,
            trace: std::env::var("VEYRA_DESKTOP_TRACE").as_deref() == Ok("1"),
        }
    }

    pub fn set_notification_dir(&mut self, path: PathBuf) {
        self.notification_dir = Some(path);
    }

    pub fn layout(&self, extent: Size<i32, Logical>) -> Layout {
        Layout::new(extent.w.max(1) as u32, extent.h.max(1) as u32).with_legacy_two(self.legacy_two)
    }

    pub fn move_y_bounds(&self, extent: Size<i32, Logical>) -> (i32, i32) {
        let layout = self.layout(extent);
        let top = (layout.bar().height as i32).min((extent.h - 48).max(0));
        (top, (layout.dock().y - 48).max(top))
    }

    pub fn reap(&mut self) -> bool {
        let mut changed = false;
        for (index, slot) in self.children.iter_mut().enumerate() {
            let Some(child) = slot else {
                continue;
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    if self.trace {
                        eprintln!("desktop child exit pid={} status={status}", child.id());
                    }
                    self.last_exit[index] = Some((child.id(), status.success()));
                    *slot = None;
                    self.lifecycle[index] = None;
                    self.wait_until[index] = None;
                    changed = true;
                }
                Ok(None) => (),
                Err(err) => eprintln!("desktop reap pid={}: {err}", child.id()),
            }
        }
        self.extra_files.retain_mut(|child| match child.try_wait() {
            Ok(Some(status)) => {
                if self.trace {
                    eprintln!(
                        "desktop extra Files exit pid={} status={status}",
                        child.id()
                    );
                }
                changed = true;
                false
            }
            _ => true,
        });
        if self.extra_files.is_empty() {
            self.extra_wait_until = None;
        }
        if self.children[App::Files as usize].is_none() {
            self.files_menu = None;
        }
        if self.children[App::Settings as usize].is_none() {
            self.settings_control = None;
        }
        changed
    }

    pub fn owned(&self, app: App) -> bool {
        self.children[app as usize].is_some() || (app == App::Files && !self.extra_files.is_empty())
    }

    pub(crate) fn has_extra_files(&self) -> bool {
        !self.extra_files.is_empty()
    }
    pub(crate) fn owns_files_pid(&self, pid: u32) -> bool {
        self.children[App::Files as usize]
            .as_ref()
            .is_some_and(|child| child.id() == pid)
            || self.extra_files.iter().any(|child| child.id() == pid)
    }

    pub(crate) fn open_extra_files(&mut self) -> io::Result<bool> {
        self.reap();
        if self.drag_key.is_none() || self.extra_files.len() >= EXTRA_FILES_MAX {
            return Ok(false);
        }
        let exe = std::env::current_exe()?;
        let sibling = exe
            .parent()
            .ok_or_else(|| io::Error::other("missing binary directory"))?
            .join(App::Files.binary());
        let mut command = Command::new(sibling);
        command
            .env("WAYLAND_DISPLAY", &self.socket)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove(FD_ENV)
            .env_remove(controls::FD_ENV)
            .env_remove(native_lifecycle::FD_ENV)
            .env_remove(veyra_ui::notification_prefs::DIR_ENV);
        let _key_fd = drag_key_fd(&mut command, self.drag_key.as_ref())?;
        let child = command.spawn()?;
        if self.trace {
            eprintln!("desktop extra Files launch pid={}", child.id());
        }
        self.extra_files.push(child);
        self.extra_wait_until = Some(Instant::now() + Duration::from_secs(5));
        Ok(true)
    }

    pub fn pid(&self, app: App) -> Option<u32> {
        self.children[app as usize].as_ref().map(Child::id)
    }

    pub fn supports_lifecycle(&self, app: App) -> bool {
        self.lifecycle[app as usize].is_some()
    }

    pub fn native_command(
        &mut self,
        app: App,
        command: native_lifecycle::Command,
    ) -> io::Result<()> {
        self.reap();
        if app == App::Files
            && self.has_extra_files()
            && matches!(command, native_lifecycle::Command::Quit)
        {
            return Err(io::Error::other(
                "close secondary Files windows before quitting",
            ));
        }
        let endpoint = self.lifecycle[app as usize]
            .as_ref()
            .ok_or_else(|| io::Error::other("native application unavailable"))?;
        command.send(endpoint)?;
        // No unconditional idle poll for an intentionally windowless app.
        // Allow a bounded startup/quit acknowledgement window only.
        self.wait_until[app as usize] = Some(Instant::now() + Duration::from_secs(5));
        Ok(())
    }

    pub fn session_child_exit(&self, app: App, pid: u32) -> Option<bool> {
        self.last_exit[app as usize]
            .filter(|(observed, _)| *observed == pid)
            .map(|(_, success)| success)
    }

    pub fn session_quit_answer(
        &self,
        app: App,
        token: u64,
    ) -> io::Result<Option<native_lifecycle::QuitAnswer>> {
        let endpoint = self.lifecycle[app as usize]
            .as_ref()
            .ok_or_else(|| io::Error::other("native application unavailable"))?;
        native_lifecycle::QuitAnswer::receive(endpoint, token)
    }

    pub(crate) fn extra_reap_pending(&self) -> bool {
        self.extra_wait_until
            .is_some_and(|end| Instant::now() < end)
    }

    pub fn waiting_for_native_window(&self, app: App) -> bool {
        self.owned(app) && self.wait_until[app as usize].is_some_and(|end| Instant::now() < end)
    }

    // Wayland destruction can precede waitpid becoming ready, including
    // an uncommitted dormant toplevel on process shutdown. Give the reaper
    // a short bounded grace period; stable windowless apps then go idle.
    pub fn note_toplevel_destroyed(&mut self) {
        let grace = Instant::now() + Duration::from_secs(1);
        if !self.extra_files.is_empty() {
            self.extra_wait_until = Some(grace);
        }
        for (index, child) in self.children.iter().enumerate() {
            if child.is_some() {
                self.wait_until[index] = Some(grace);
            }
        }
    }

    pub fn owns_surface(&self, app: App, surface: &WlSurface, dh: &DisplayHandle) -> bool {
        let Some(creds) = surface.client().and_then(|c| c.get_credentials(dh).ok()) else {
            return false;
        };
        let pid = creds.pid as u32;
        if !(if app == App::Files {
            self.owns_files_pid(pid)
        } else {
            self.children[app as usize]
                .as_ref()
                .is_some_and(|child| child.id() == pid)
        }) {
            return false;
        }
        matches_toplevel_app_id(surface, app.app_id())
    }

    pub fn files_menu_pid(&self) -> Option<u32> {
        self.files_menu.as_ref()?;
        Some(self.children[App::Files as usize].as_ref()?.id())
    }

    pub fn files_menu_watch(&self) -> io::Result<Option<OwnedFd>> {
        self.files_menu
            .as_ref()
            .map(|menu| menu.socket.as_fd().try_clone_to_owned())
            .transpose()
    }

    pub fn files_menu_availability(&self) -> Option<Availability> {
        let menu = self.files_menu.as_ref()?;
        menu.availability
            .filter(|availability| Some(availability.generation) != menu.dispatched)
    }

    pub fn drain_files_menu(&mut self) -> bool {
        let Some(menu) = self.files_menu.as_mut() else {
            return false;
        };
        let previous = menu.availability;
        let mut buf = [0u8; 13];
        // Bound work per wake; level-triggered readiness drains the rest.
        for _ in 0..32 {
            match menu.socket.recv(&mut buf) {
                Ok(len) => {
                    if let Some(next) = Availability::decode(&buf[..len]) {
                        if menu
                            .availability
                            .is_none_or(|cur| next.generation > cur.generation)
                        {
                            menu.availability = Some(next);
                        }
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.files_menu = None;
                    return true;
                }
            }
        }
        previous != menu.availability
    }

    pub fn send_files_menu(&mut self, expected: Availability, action: Action) -> bool {
        self.drain_files_menu();
        if self.files_menu_availability() != Some(expected)
            || !match action {
                Action::NewFolder => expected.create,
                Action::Rename => expected.rename,
                Action::ShowCopyProgress => expected.show_copy_progress,
            }
        {
            return false;
        }
        let Some(menu) = self.files_menu.as_mut() else {
            return false;
        };
        let request = Request {
            generation: expected.generation,
            action,
        };
        let packet = request.encode();
        match menu.socket.send(&packet) {
            Ok(n) if n == packet.len() => {
                menu.dispatched = Some(expected.generation);
                true
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                false
            }
            // A dead client endpoint is no longer eligible. Never retain
            // previously enabled commands after a permanent transport error.
            _ => {
                self.files_menu = None;
                false
            }
        }
    }

    pub fn set_controls_available(&mut self, value: bool) {
        self.controls_available = value;
    }

    pub fn settings_control_pid(&self) -> Option<u32> {
        self.settings_control.as_ref()?;
        Some(self.children[App::Settings as usize].as_ref()?.id())
    }

    pub fn settings_control_watch(&self) -> io::Result<Option<OwnedFd>> {
        self.settings_control
            .as_ref()
            .map(|session| session.socket.as_fd().try_clone_to_owned())
            .transpose()
    }

    pub fn settings_control_interest(&self) -> controls::Interest {
        self.settings_control
            .as_ref()
            .map_or(controls::Interest::None, |session| session.interest)
    }

    pub fn set_settings_control_interest(&mut self, interest: controls::Interest) {
        if let Some(session) = &mut self.settings_control {
            session.interest = interest;
        }
    }

    pub fn settings_control_generation(&self) -> Option<u64> {
        self.settings_control.as_ref()?.sent_generation
    }

    pub fn settings_control_requests(&mut self) -> Vec<controls::Request> {
        let Some(session) = &mut self.settings_control else {
            return Vec::new();
        };
        let mut requests = Vec::new();
        let mut buf = [0u8; controls::MAX_PACKET + 1];
        // Fixed work per level-triggered wake; a malformed or oversize
        // datagram never becomes a request, and replayed sequence is inert.
        for _ in 0..32 {
            match session.socket.recv(&mut buf) {
                Ok(len) => {
                    if let Some(request) = controls::Request::decode(&buf[..len])
                        && request.sequence > session.last_sequence
                    {
                        session.last_sequence = request.sequence;
                        requests.push(request);
                    }
                    veyra_ui::network_ipc::wipe(&mut buf[..len]);
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.settings_control = None;
                    break;
                }
            }
        }
        requests
    }

    pub fn send_settings_control(&mut self, snapshot: &controls::Snapshot) -> ControlDelivery {
        let Some(session) = &mut self.settings_control else {
            return ControlDelivery::NoPeer;
        };
        let Some(packet) = snapshot.encode() else {
            return ControlDelivery::NoPeer;
        };
        match session.socket.send(&packet) {
            Ok(n) if n == packet.len() => {
                session.sent_generation = Some(snapshot.generation);
                ControlDelivery::Sent
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                ControlDelivery::Retry
            }
            _ => {
                self.settings_control = None;
                ControlDelivery::NoPeer
            }
        }
    }

    pub fn launch(&mut self, app: App) -> io::Result<()> {
        self.launch_if_needed(app).map(|_| ())
    }

    pub fn launch_if_needed(&mut self, app: App) -> io::Result<bool> {
        self.reap();
        let slot = &mut self.children[app as usize];
        if slot.is_some() {
            return Ok(false);
        }
        let exe = std::env::current_exe()?;
        let sibling = exe
            .parent()
            .ok_or_else(|| io::Error::other("missing Veyra binary directory"))?
            .join(app.binary());
        let mut command = Command::new(sibling);
        command
            .env("WAYLAND_DISPLAY", &self.socket)
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .env_remove(FD_ENV)
            .env_remove(controls::FD_ENV)
            .env_remove(native_lifecycle::FD_ENV)
            .env_remove(veyra_ui::notification_prefs::DIR_ENV);
        if app == App::Settings
            && let Some(dir) = &self.notification_dir
        {
            command.env(veyra_ui::notification_prefs::DIR_ENV, dir);
        }
        let lifecycle = if std::env::var("VEYRA_NATIVE_LIFECYCLE").as_deref() != Ok("legacy") {
            let (lifecycle_parent, lifecycle_child) = UnixDatagram::pair()?;
            lifecycle_parent.set_nonblocking(true)?;
            lifecycle_child.set_nonblocking(true)?;
            let lifecycle_fd = lifecycle_child.as_raw_fd();
            command.env(native_lifecycle::FD_ENV, lifecycle_fd.to_string());
            // SAFETY: fcntl is async-signal-safe. Only our native child inherits
            // the client end; the compositor keeps its CLOEXEC endpoint.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(lifecycle_fd, libc::F_SETFD, 0) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            Some((lifecycle_parent, lifecycle_child))
        } else {
            None
        };
        let files_menu = if app == App::Files {
            let (parent, child) = UnixDatagram::pair()?;
            parent.set_nonblocking(true)?;
            child.set_nonblocking(true)?;
            let fd = child.as_raw_fd();
            command.env(FD_ENV, fd.to_string());
            // SAFETY: fcntl is async-signal-safe. Only the new process may
            // inherit this end; the current process keeps its CLOEXEC flag.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            Some((parent, child))
        } else {
            None
        };
        let settings_control = if app == App::Settings && self.controls_available {
            let (parent, child) = UnixDatagram::pair()?;
            parent.set_nonblocking(true)?;
            child.set_nonblocking(true)?;
            let fd = child.as_raw_fd();
            command.env(controls::FD_ENV, fd.to_string());
            // SAFETY: async-signal-safe fcntl; only the allowlisted Settings
            // child gets this endpoint, never unrelated native/external apps.
            unsafe {
                command.pre_exec(move || {
                    if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            Some((parent, child))
        } else {
            None
        };
        let _drag_key = drag_key_fd(
            &mut command,
            if app == App::Files {
                self.drag_key.as_ref()
            } else {
                None
            },
        )?;
        let child = command.spawn()?;
        self.wait_until[app as usize] = Some(Instant::now() + Duration::from_secs(5));
        if let Some((parent, child)) = lifecycle {
            drop(child);
            self.lifecycle[app as usize] = Some(parent);
        }
        if let Some((socket, _)) = settings_control {
            self.settings_control = Some(SettingsControl {
                socket,
                last_sequence: 0,
                interest: controls::Interest::None,
                sent_generation: None,
            });
        }
        if let Some((socket, _)) = files_menu {
            self.files_menu = Some(FilesMenu {
                socket,
                availability: None,
                dispatched: None,
            });
        }
        if self.trace {
            eprintln!("dock launch {} pid={}", app.app_id(), child.id());
        }
        self.last_exit[app as usize] = None;
        *slot = Some(child);
        Ok(true)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // Secondary Files clients have no lifecycle endpoint; graceful session
        // end refuses while they exist. On unexpected compositor exit the
        // Wayland connection will close and their event loops exit; don't kill
        // them mid-operation or confuse their PIDs with another process.
        for child in &mut self.extra_files {
            let _ = child.try_wait();
        }
        for child in self.children.iter_mut().flatten() {
            // Child handles come only from successful launches in this Desktop.
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_requires_latest_generation_and_consumes_each_generation_once() {
        let mut desktop = Desktop::new(PathBuf::new(), false);
        let (socket, client) = UnixDatagram::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        client.set_nonblocking(true).unwrap();
        desktop.files_menu = Some(FilesMenu {
            socket,
            availability: None,
            dispatched: None,
        });
        let first = Availability {
            generation: 1,
            create: true,
            rename: false,
            show_copy_progress: false,
        };
        client.send(&first.encode()).unwrap();
        assert!(desktop.drain_files_menu());
        assert!(!desktop.send_files_menu(first, Action::Rename));
        let second = Availability {
            generation: 2,
            rename: true,
            ..first
        };
        client.send(&second.encode()).unwrap();
        assert!(!desktop.send_files_menu(first, Action::NewFolder));
        assert!(desktop.send_files_menu(second, Action::Rename));
        assert!(!desktop.send_files_menu(second, Action::NewFolder));
        let mut bytes = [0; 13];
        let len = client.recv(&mut bytes).unwrap();
        assert_eq!(
            Request::decode(&bytes[..len]),
            Some(Request {
                generation: 2,
                action: Action::Rename
            })
        );
        assert_eq!(
            client.recv(&mut bytes).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        client.send(&first.encode()).unwrap();
        assert!(!desktop.drain_files_menu());
        assert_eq!(desktop.files_menu_availability(), None);
    }
}

#[cfg(test)]
mod settings_control_tests {
    use super::*;
    #[test]
    fn private_pair_rejects_replay_malformed_and_cross_direction() {
        let mut desktop = Desktop::new(PathBuf::new(), false);
        let (socket, peer) = UnixDatagram::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        desktop.settings_control = Some(SettingsControl {
            socket,
            last_sequence: 0,
            interest: controls::Interest::None,
            sent_generation: None,
        });
        let first = controls::Request {
            sequence: 1,
            generation: 0,
            command: controls::Command::Interest(controls::Interest::Sound),
        };
        peer.send(&first.encode()).unwrap();
        peer.send(&first.encode()).unwrap();
        peer.send(&controls::Snapshot::default().encode().unwrap())
            .unwrap();
        peer.send(&vec![0; controls::MAX_PACKET + 1]).unwrap();
        let second = controls::Request {
            sequence: 2,
            generation: 1,
            command: controls::Command::Set(controls::Action::OutputVolume(33)),
        };
        peer.send(&second.encode()).unwrap();
        assert_eq!(desktop.settings_control_requests(), vec![first, second]);
        assert!(desktop.settings_control_requests().is_empty());
        let snapshot = controls::Snapshot {
            generation: 7,
            ..Default::default()
        };
        assert!(matches!(
            desktop.send_settings_control(&snapshot),
            ControlDelivery::Sent
        ));
        assert_eq!(desktop.settings_control_generation(), Some(7));
        let mut buf = [0u8; controls::MAX_PACKET];
        let n = peer.recv(&mut buf).unwrap();
        assert_eq!(controls::Snapshot::decode(&buf[..n]), Some(snapshot));
    }
}

#[cfg(test)]
mod files_progress_tests {
    use super::*;

    #[test]
    fn progress_starts_right_of_the_default_files_sidebar_and_below_header() {
        assert_eq!(
            files_progress_position((30, 34), 708, (405, 84).into(), (1000, 670).into(), 28, 610),
            (323, 92),
        );
    }

    #[test]
    fn progress_clamps_to_available_desktop_and_keeps_dock_clear() {
        assert_eq!(
            files_progress_position(
                (670, 490),
                708,
                (405, 84).into(),
                (1000, 670).into(),
                28,
                610
            ),
            (595, 518),
        );
        assert_eq!(
            files_progress_position((30, 34), 450, (400, 60).into(), (400, 60).into(), 28, 10),
            (0, 0),
        );
    }
}
