//! Native, bounded BlueZ controller. One private system-bus connection owns
//! each explicit discovery/pairing operation; no CLI subprocess, MAC logging,
//! implicit adapter selection, automatic trust/default agent or unattended
//! authentication. The Settings broker verifies the presented generation;
//! this backend independently re-resolves the exact live service/device.
use crate::network_bus::{Bus, Message};
use std::{
    collections::{HashSet, hash_map::RandomState},
    ffi::{CStr, c_char, c_int, c_void},
    hash::BuildHasher,
    io,
    ptr::{self, NonNull},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use veyra_ui::network_ipc::{
    BluetoothAction, BluetoothCapabilities, BluetoothDevice, BluetoothSnapshot, MAX_NETWORKS,
    NetworkKey, PairPrompt, PairPromptKind, PairResponse, RadioAction, RadioSnapshot, RadioState,
    Secret,
};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const AGENT_MANAGER: &str = "org.bluez.AgentManager1";
const AGENT_PATH: &str = "/org/veyra/BluetoothAgent";
const AGENT_IFACE: &str = "org.bluez.Agent1";
const READ_TIMEOUT: Duration = Duration::from_millis(1500);
const SCAN_TIME: Duration = Duration::from_secs(12);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const PAIR_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OBJECTS: usize = 128;
const MAX_PROPERTIES: usize = 128;
const MAX_INTERFACES: usize = 32;
const MAX_DISPATCH: usize = 32;
const LABEL_BYTES: usize = 128;
static KEYS: OnceLock<RandomState> = OnceLock::new();
static PROMPTS: AtomicU64 = AtomicU64::new(1);

fn bad() -> io::Error {
    io::Error::other("invalid or unavailable Bluetooth data")
}

#[derive(Clone, Eq, PartialEq)]
struct Identity {
    bus_id: String,
    owner: String,
    adapter: String,
    adapter_address: String,
}

#[derive(Clone, Eq, PartialEq)]
struct Record {
    pub device: BluetoothDevice,
    path: String,
    blocked: bool,
    address_type: Option<String>,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Reading {
    pub state: BluetoothSnapshot,
    identity: Option<Identity>,
    records: Vec<Record>,
}
impl std::fmt::Debug for Reading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BluetoothReading")
            .field("state", &self.state)
            .field("record_count", &self.records.len())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct AdapterInfo {
    path: String,
    powered: Option<bool>,
    address: Option<String>,
}
#[derive(Default)]
struct DeviceInfo {
    path: String,
    adapter: Option<String>,
    alias: Option<String>,
    name: Option<String>,
    paired: Option<bool>,
    connected: Option<bool>,
    blocked: Option<bool>,
    address_type: Option<String>,
}
#[derive(Default)]
struct Objects {
    adapters: Vec<AdapterInfo>,
    devices: Vec<DeviceInfo>,
}

/// Canonical BlueZ paths are validated privately; the address-bearing device
/// path can never leave this module as an IPC value or diagnostics field.
fn adapter_path(path: &str) -> bool {
    let Some(index) = path.strip_prefix("/org/bluez/hci") else {
        return false;
    };
    !index.is_empty()
        && index.len() <= 5
        && !(index.len() > 1 && index.starts_with('0'))
        && index.bytes().all(|b| b.is_ascii_digit())
        && index.parse::<u16>().is_ok()
}
fn device_adapter(path: &str) -> Option<&str> {
    let (adapter, address) = path.split_once("/dev_")?;
    if !adapter_path(adapter) {
        return None;
    }
    let octets: Vec<_> = address.split('_').collect();
    (octets.len() == 6
        && octets
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit())))
    .then_some(adapter)
}
fn address_like(text: &str) -> bool {
    // BlueZ's fallback Alias may be an address with ':' / '-' / '_'
    // separators, possibly embedded in a longer label. Never publish it.
    text.as_bytes().windows(17).any(|part| {
        let separator = part[2];
        matches!(separator, b':' | b'-' | b'_')
            && part.iter().enumerate().all(|(i, b)| {
                if i % 3 == 2 {
                    *b == separator
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    })
}
fn adapter_address(raw: &str) -> Option<String> {
    let parts: Vec<_> = raw.split(':').collect();
    (parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit())))
    .then(|| raw.to_ascii_uppercase())
}
fn clean_label(raw: &str) -> Option<String> {
    if address_like(raw) {
        return None;
    }
    let mut out = String::new();
    for ch in raw.chars().filter(|&ch|!ch.is_control()&&!matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')){
        if out.len()+ch.len_utf8()>LABEL_BYTES{break;}
        out.push(ch);
    }
    let clean = out.trim();
    (!clean.is_empty() && !address_like(clean)).then(|| clean.to_owned())
}
fn token(identity: &Identity, path: &str) -> NetworkKey {
    NetworkKey(
        KEYS.get_or_init(RandomState::new)
            .hash_one((
                &identity.bus_id,
                &identity.owner,
                &identity.adapter,
                &identity.adapter_address,
                path,
            ))
            .max(1),
    )
}

fn variant_bool(message: &mut Message) -> io::Result<bool> {
    if !message.enter(b'v', "b")? {
        return Err(bad());
    }
    let value = message.read_bool()?;
    message.exit()?;
    Ok(value)
}
fn variant_text(message: &mut Message, path: bool) -> io::Result<String> {
    if !message.enter(b'v', if path { "o" } else { "s" })? {
        return Err(bad());
    }
    let value = if path {
        message.read_path(256)?
    } else {
        message.read_str(1024)?
    };
    message.exit()?;
    Ok(value)
}

fn parse_adapter(message: &mut Message, path: String) -> io::Result<AdapterInfo> {
    let mut result = AdapterInfo {
        path,
        ..Default::default()
    };
    if !message.enter(b'a', "{sv}")? {
        return Err(bad());
    }
    let mut count = 0;
    while message.enter(b'e', "sv")? {
        count += 1;
        if count > MAX_PROPERTIES {
            return Err(bad());
        }
        let key = message.read_str(96)?;
        match key.as_str() {
            "Powered" => result.powered = Some(variant_bool(message)?),
            "Address" => result.address = adapter_address(&variant_text(message, false)?),
            _ => message.skip("v")?,
        }
        message.exit()?;
    }
    message.exit()?;
    Ok(result)
}
fn parse_device(message: &mut Message, path: String) -> io::Result<DeviceInfo> {
    let mut result = DeviceInfo {
        path,
        ..Default::default()
    };
    if !message.enter(b'a', "{sv}")? {
        return Err(bad());
    }
    let mut count = 0;
    while message.enter(b'e', "sv")? {
        count += 1;
        if count > MAX_PROPERTIES {
            return Err(bad());
        }
        let key = message.read_str(96)?;
        match key.as_str() {
            "Alias" => result.alias = clean_label(&variant_text(message, false)?),
            "Name" => result.name = clean_label(&variant_text(message, false)?),
            "Adapter" => result.adapter = Some(variant_text(message, true)?),
            "Paired" => result.paired = Some(variant_bool(message)?),
            "Connected" => result.connected = Some(variant_bool(message)?),
            "Blocked" => result.blocked = Some(variant_bool(message)?),
            "AddressType" => {
                let value = variant_text(message, false)?;
                if matches!(value.as_str(), "public" | "random") {
                    result.address_type = Some(value);
                }
            }
            // Do not copy address, manufacturer data, service data,
            // UUIDs, vendor identifiers, keys, or arbitrary properties.
            _ => message.skip("v")?,
        }
        message.exit()?;
    }
    message.exit()?;
    Ok(result)
}
fn parse_objects(message: &mut Message) -> io::Result<Objects> {
    let mut result = Objects::default();
    if !message.enter(b'a', "{oa{sa{sv}}}")? {
        return Err(bad());
    }
    let mut count = 0;
    while message.enter(b'e', "oa{sa{sv}}")? {
        count += 1;
        if count > MAX_OBJECTS {
            return Err(bad());
        }
        let path = message.read_path(256)?;
        if !message.enter(b'a', "{sa{sv}}")? {
            return Err(bad());
        }
        let mut interfaces = 0;
        while message.enter(b'e', "sa{sv}")? {
            interfaces += 1;
            if interfaces > MAX_INTERFACES {
                return Err(bad());
            }
            let interface = message.read_str(96)?;
            match interface.as_str() {
                ADAPTER if adapter_path(&path) => {
                    result.adapters.push(parse_adapter(message, path.clone())?)
                }
                DEVICE if device_adapter(&path).is_some() => {
                    result.devices.push(parse_device(message, path.clone())?)
                }
                _ => message.skip("a{sv}")?,
            }
            message.exit()?;
        }
        message.exit()?;
        message.exit()?;
    }
    message.exit()?;
    if !message.end()? {
        return Err(bad());
    }
    Ok(result)
}

fn unavailable(state: RadioState) -> Reading {
    Reading {
        state: BluetoothSnapshot {
            state,
            ..Default::default()
        },
        ..Default::default()
    }
}
fn project(bus_id: String, owner: String, objects: Objects) -> Reading {
    let [adapter] = objects.adapters.as_slice() else {
        return unavailable(if objects.adapters.is_empty() {
            RadioState::NoAdapter
        } else {
            RadioState::Unknown
        });
    };
    let Some(powered) = adapter.powered else {
        return unavailable(RadioState::Unknown);
    };
    let Some(adapter_address) = adapter.address.clone() else {
        return unavailable(RadioState::Unknown);
    };
    let identity = Identity {
        bus_id,
        owner,
        adapter: adapter.path.clone(),
        adapter_address,
    };
    let mut records = Vec::new();
    let mut keys = HashSet::new();
    for info in objects.devices {
        if info.adapter.as_deref() != Some(identity.adapter.as_str())
            || device_adapter(&info.path) != Some(identity.adapter.as_str())
        {
            continue;
        }
        // Missing booleans are unknown, not false. Unverified rows cannot
        // become an action target.
        let (Some(paired), Some(connected), Some(blocked)) =
            (info.paired, info.connected, info.blocked)
        else {
            continue;
        };
        let label = info.alias.or(info.name);
        let named = label.is_some();
        let key = token(&identity, &info.path);
        if !keys.insert(key) {
            return unavailable(RadioState::Unknown);
        }
        let device = BluetoothDevice {
            key,
            label: label.unwrap_or_else(|| "Устройство без имени".into()),
            paired,
            connected,
            pairable: !paired && !connected && !blocked && named,
            connectable: paired && !blocked,
        };
        records.push(Record {
            device,
            path: info.path,
            blocked,
            address_type: info.address_type,
        });
    }
    records.sort_by(|a, b| {
        b.device
            .connected
            .cmp(&a.device.connected)
            .then(b.device.paired.cmp(&a.device.paired))
            .then(b.device.pairable.cmp(&a.device.pairable))
            .then(
                a.device
                    .label
                    .to_lowercase()
                    .cmp(&b.device.label.to_lowercase()),
            )
            .then(a.device.key.0.cmp(&b.device.key.0))
    });
    let connected = records.iter().any(|r| r.device.connected);
    let state = BluetoothSnapshot {
        enabled: Some(powered),
        state: if !powered {
            RadioState::Disabled
        } else if connected {
            RadioState::Connected
        } else {
            RadioState::Disconnected
        },
        devices: Some(
            records
                .iter()
                .take(MAX_NETWORKS)
                .map(|r| r.device.clone())
                .collect(),
        ),
        capabilities: BluetoothCapabilities {
            power: true,
            scan: powered,
            pair: powered && records.iter().any(|r| r.device.pairable),
            connect: powered
                && records
                    .iter()
                    .any(|r| r.device.connectable && !r.device.connected),
            disconnect: powered && connected,
        },
    };
    Reading {
        state,
        identity: Some(identity),
        records,
    }
}
fn read_on(bus: &Bus) -> Reading {
    let Ok(bus_id) = bus.id() else {
        return unavailable(RadioState::ServiceUnavailable);
    };
    let Ok(Some(owner)) = bus.owner(BLUEZ) else {
        return unavailable(RadioState::ServiceUnavailable);
    };
    let Ok(mut message) = bus.call(
        &owner,
        "/",
        OBJECT_MANAGER,
        "GetManagedObjects",
        READ_TIMEOUT,
        |_| Ok(()),
    ) else {
        return unavailable(RadioState::Unknown);
    };
    let Ok(objects) = parse_objects(&mut message) else {
        return unavailable(RadioState::Unknown);
    };
    project(bus_id, owner, objects)
}
pub(crate) fn read() -> Reading {
    Bus::open().map_or_else(
        |_| unavailable(RadioState::ServiceUnavailable),
        |bus| read_on(&bus),
    )
}

fn same_owner(bus: &Bus, identity: &Identity) -> bool {
    bus.id().ok().as_deref() == Some(identity.bus_id.as_str())
        && bus.owner(BLUEZ).ok().flatten().as_deref() == Some(identity.owner.as_str())
}
fn call_empty(
    bus: &Bus,
    owner: &str,
    path: &str,
    iface: &str,
    method: &str,
    timeout: Duration,
) -> bool {
    bus.call(owner, path, iface, method, timeout, |_| Ok(()))
        .and_then(|mut m| m.end())
        .unwrap_or(false)
}
fn set_power(bus: &Bus, id: &Identity, powered: bool) -> bool {
    bus.call(
        &id.owner,
        &id.adapter,
        PROPERTIES,
        "Set",
        READ_TIMEOUT,
        |m| {
            m.append_str(ADAPTER)?;
            m.append_str("Powered")?;
            m.open(b'v', "b")?;
            m.append_bool(powered)?;
            m.close()
        },
    )
    .and_then(|mut m| m.end())
    .unwrap_or(false)
}

// Additional, narrowly scoped sd-bus Agent1/event-loop operations. The
// shared network_bus wrapper owns connection, message and sensitive data RAII.
mod agent_raw {
    use super::{c_char, c_int, c_void};
    pub type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int;
    #[link(name = "systemd")]
    unsafe extern "C" {
        pub fn sd_bus_add_object(
            bus: *mut c_void,
            slot: *mut *mut c_void,
            path: *const c_char,
            callback: Handler,
            userdata: *mut c_void,
        ) -> c_int;
        pub fn sd_bus_call_async(
            bus: *mut c_void,
            slot: *mut *mut c_void,
            message: *mut c_void,
            callback: Handler,
            userdata: *mut c_void,
            usec: u64,
        ) -> c_int;
        pub fn sd_bus_slot_unref(slot: *mut c_void) -> *mut c_void;
        pub fn sd_bus_process(bus: *mut c_void, message: *mut *mut c_void) -> c_int;
        pub fn sd_bus_wait(bus: *mut c_void, usec: u64) -> c_int;
        pub fn sd_bus_message_ref(message: *mut c_void) -> *mut c_void;
        pub fn sd_bus_message_get_sender(message: *mut c_void) -> *const c_char;
        pub fn sd_bus_message_get_path(message: *mut c_void) -> *const c_char;
        pub fn sd_bus_message_get_interface(message: *mut c_void) -> *const c_char;
        pub fn sd_bus_message_get_member(message: *mut c_void) -> *const c_char;
        pub fn sd_bus_message_get_signature(message: *mut c_void, complete: c_int)
        -> *const c_char;
        pub fn sd_bus_message_is_method_error(message: *mut c_void, name: *const c_char) -> c_int;
        pub fn sd_bus_message_new_method_return(
            call: *mut c_void,
            reply: *mut *mut c_void,
        ) -> c_int;
        pub fn sd_bus_send(bus: *mut c_void, message: *mut c_void, cookie: *mut u64) -> c_int;
        pub fn sd_bus_reply_method_errorf(
            call: *mut c_void,
            name: *const c_char,
            format: *const c_char,
            ...
        ) -> c_int;
        pub fn sd_bus_error_set_const(
            error: *mut c_void,
            name: *const c_char,
            message: *const c_char,
        ) -> c_int;
    }
}
struct Slot(NonNull<c_void>);
impl Slot {
    fn new(raw: *mut c_void) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        // SAFETY: one slot reference; callback userdata remains alive until
        // after this guard is dropped.
        unsafe {
            agent_raw::sd_bus_slot_unref(self.0.as_ptr());
        }
    }
}

fn header_eq(
    message: *mut c_void,
    getter: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    expected: &str,
) -> bool {
    // SAFETY: message live during callback/worker; header remains borrowed.
    let raw = unsafe { getter(message) };
    !raw.is_null() && unsafe { CStr::from_ptr(raw) }.to_bytes() == expected.as_bytes()
}
fn signature(message: *mut c_void, expected: &str) -> bool {
    // SAFETY: sd-bus returns a NUL-terminated message-owned signature.
    let raw = unsafe { agent_raw::sd_bus_message_get_signature(message, 1) };
    !raw.is_null() && unsafe { CStr::from_ptr(raw) }.to_bytes() == expected.as_bytes()
}
fn member(message: *mut c_void) -> Option<String> {
    // SAFETY: live message, bounded member copied before release.
    let raw = unsafe { agent_raw::sd_bus_message_get_member(message) };
    if raw.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(raw) }.to_str().ok()?;
    (text.len() <= 64).then(|| text.to_owned())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MethodOutcome {
    Success,
    DefiniteError,
    Interrupted,
}
struct MethodReply {
    owner: String,
    outcome: Option<MethodOutcome>,
}
unsafe extern "C" fn method_reply(
    message: *mut c_void,
    userdata: *mut c_void,
    _error: *mut c_void,
) -> c_int {
    if message.is_null() || userdata.is_null() {
        return -libc::EINVAL;
    }
    // SAFETY: the worker's boxed reply context is alive through its slot.
    let result = unsafe { &mut *userdata.cast::<MethodReply>() };
    let owner = header_eq(message, agent_raw::sd_bus_message_get_sender, &result.owner);
    result.outcome = Some(if !owner {
        MethodOutcome::Interrupted
    } else if unsafe { agent_raw::sd_bus_message_is_method_error(message, ptr::null()) } == 0
        && signature(message, "")
    {
        MethodOutcome::Success
    } else {
        MethodOutcome::DefiniteError
    });
    1
}
struct AgentInbox {
    owner: String,
    pending: Option<Message>,
}
unsafe extern "C" fn agent_callback(
    message: *mut c_void,
    userdata: *mut c_void,
    error: *mut c_void,
) -> c_int {
    if message.is_null() || userdata.is_null() {
        return -libc::EINVAL;
    }
    // SAFETY: boxed inbox is stable and lives until object slot removal.
    let inbox = unsafe { &mut *userdata.cast::<AgentInbox>() };
    let trusted = header_eq(message, agent_raw::sd_bus_message_get_sender, &inbox.owner)
        && header_eq(message, agent_raw::sd_bus_message_get_path, AGENT_PATH)
        && header_eq(
            message,
            agent_raw::sd_bus_message_get_interface,
            AGENT_IFACE,
        );
    if !trusted || inbox.pending.is_some() {
        // Static error strings, no addresses, labels, credentials or details.
        if !error.is_null() {
            // SAFETY: callback's sd_bus_error output and static valid strings.
            unsafe {
                agent_raw::sd_bus_error_set_const(
                    error,
                    c"org.bluez.Error.Rejected".as_ptr(),
                    c"Unexpected pairing request".as_ptr(),
                );
            }
        }
        return -libc::EACCES;
    }
    // SAFETY: acquire one new reference for the worker to respond outside the
    // C callback rather than block or reenter sd_bus_process on the stack.
    let raw = unsafe { agent_raw::sd_bus_message_ref(message) };
    let Ok(owned) = (unsafe { Message::from_owned(raw) }) else {
        return -libc::ENOMEM;
    };
    inbox.pending = Some(owned);
    1
}

fn reply_empty(bus: &Bus, call: &Message) -> bool {
    reply_with(bus, call, |_| Ok(()))
}
fn reply_with(
    bus: &Bus,
    call: &Message,
    build: impl FnOnce(&mut Message) -> io::Result<()>,
) -> bool {
    let mut raw = ptr::null_mut();
    // SAFETY: valid call and output pointer, method reply newly referenced.
    if unsafe { agent_raw::sd_bus_message_new_method_return(call.raw(), &mut raw) } < 0 {
        return false;
    }
    let Ok(mut reply) = (unsafe { Message::from_owned(raw) }) else {
        return false;
    };
    if reply.sensitive().is_err() || build(&mut reply).is_err() {
        return false;
    }
    // SAFETY: valid bus and reply; bus retains an outgoing reference.
    (unsafe { agent_raw::sd_bus_send(bus.raw(), reply.raw(), ptr::null_mut()) }) >= 0
}
fn reject(call: &Message, canceled: bool) -> bool {
    let name = if canceled {
        c"org.bluez.Error.Canceled"
    } else {
        c"org.bluez.Error.Rejected"
    };
    // Static format with no interpolations; no secret or device data in error.
    // SAFETY: valid live method call and literal error strings.
    (unsafe {
        agent_raw::sd_bus_reply_method_errorf(
            call.raw(),
            name.as_ptr(),
            c"Pairing was not authorized".as_ptr(),
        )
    }) >= 0
}

#[derive(Eq, PartialEq)]
enum Challenge {
    Prompt(PairPromptKind),
    Cancel,
    Unsupported,
}
fn valid_pin(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 16 && raw.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn classify_prompt(
    method: &str,
    signature: &str,
    device_matches: bool,
    passkey: Option<u32>,
    pin: Option<&str>,
) -> Challenge {
    if matches!((method, signature), ("Cancel" | "Release", "")) {
        return Challenge::Cancel;
    }
    if !device_matches {
        return Challenge::Unsupported;
    }
    let kind = match (method, signature) {
        ("RequestPinCode", "o") => PairPromptKind::EnterPin,
        ("RequestPasskey", "o") => PairPromptKind::EnterPasskey,
        ("RequestConfirmation", "ou") if passkey.is_some_and(|n| n <= 999999) => {
            PairPromptKind::ConfirmPasskey(passkey.unwrap_or_default())
        }
        ("RequestAuthorization", "o") => PairPromptKind::ConfirmDevice,
        ("DisplayPasskey", "ouq") if passkey.is_some_and(|n| n <= 999999) => {
            PairPromptKind::DisplayPasskey(passkey.unwrap_or_default())
        }
        ("DisplayPinCode", "os") if pin.is_some_and(valid_pin) => {
            PairPromptKind::DisplayPin(pin.unwrap_or_default().to_owned())
        }
        _ => return Challenge::Unsupported,
    };
    Challenge::Prompt(kind)
}
fn prompt_id() -> Option<u64> {
    let mut current = PROMPTS.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(1)?;
        match PROMPTS.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Some(current),
            Err(observed) => current = observed,
        }
    }
}

struct PairAgent<'a> {
    bus: &'a Bus,
    device: &'a Record,
    owner: &'a str,
    alive: &'a dyn Fn() -> bool,
    prompt: &'a mut dyn FnMut(PairPrompt) -> Option<PairResponse>,
    approved_display: Option<PairPromptKind>,
    canceled: bool,
    own_challenge: bool,
}
impl PairAgent<'_> {
    fn handle(&mut self, mut call: Message) -> bool {
        // Repeat the callback's origin check at the operation boundary.
        if !header_eq(call.raw(), agent_raw::sd_bus_message_get_sender, self.owner)
            || !header_eq(call.raw(), agent_raw::sd_bus_message_get_path, AGENT_PATH)
            || !header_eq(
                call.raw(),
                agent_raw::sd_bus_message_get_interface,
                AGENT_IFACE,
            )
        {
            return reject(&call, false);
        }
        let Some(method) = member(call.raw()) else {
            return reject(&call, false);
        };
        if matches!(method.as_str(), "Cancel" | "Release") && signature(call.raw(), "") {
            self.canceled = true;
            return reply_empty(self.bus, &call);
        }
        if !(self.alive)() || self.canceled {
            self.canceled = true;
            return reject(&call, true);
        }
        let expected = match method.as_str() {
            "RequestPinCode" | "RequestPasskey" | "RequestAuthorization" => "o",
            "RequestConfirmation" => "ou",
            "DisplayPasskey" => "ouq",
            "DisplayPinCode" => "os",
            _ => return reject(&call, false),
        };
        if !signature(call.raw(), expected) {
            return reject(&call, false);
        }
        let Ok(path) = call.read_path(256) else {
            return reject(&call, false);
        };
        if path != self.device.path {
            return reject(&call, false);
        }
        let mut passkey = None;
        let mut pin = None;
        if matches!(method.as_str(), "RequestConfirmation" | "DisplayPasskey") {
            passkey = call.read_u32().ok();
        }
        if method == "DisplayPasskey" {
            // 'entered' is a uint16; skip it (not input authorization).
            if call.skip("q").is_err() {
                return reject(&call, false);
            }
        }
        if method == "DisplayPinCode" {
            // Treat the incoming transient PIN as sensitive too.
            let _ = call.sensitive();
            pin = call.read_str(16).ok();
        }
        if !call.end().unwrap_or(false) {
            return reject(&call, false);
        }
        let Challenge::Prompt(kind) =
            classify_prompt(&method, expected, true, passkey, pin.as_deref())
        else {
            return reject(&call, false);
        };
        self.own_challenge = true;
        // Repeated DisplayPasskey calls report digits entered. Acknowledging
        // the already shown exact code is NOT authorization of another
        // method: RequestConfirmation always creates a fresh user prompt.
        if matches!(
            kind,
            PairPromptKind::DisplayPasskey(_) | PairPromptKind::DisplayPin(_)
        ) && self.approved_display.as_ref() == Some(&kind)
        {
            return reply_empty(self.bus, &call);
        }
        let Some(token) = prompt_id() else {
            return reject(&call, false);
        };
        let prompt = PairPrompt {
            token,
            device: self.device.device.key,
            kind,
        };
        let Some(response) = (self.prompt)(prompt.clone()) else {
            self.canceled = true;
            return reject(&call, true);
        };
        if !(self.alive)() || !response.valid_for(&prompt) || !response.accepted {
            self.canceled = true;
            return reject(&call, true);
        }
        match &prompt.kind {
            PairPromptKind::EnterPin => {
                let Some(secret) = response.secret.as_ref() else {
                    return reject(&call, false);
                };
                reply_with(self.bus, &call, |message| {
                    message.append_secret(secret.expose())
                })
            }
            PairPromptKind::EnterPasskey => {
                let Some(secret) = response.secret.as_ref() else {
                    return reject(&call, false);
                };
                // Input is exactly six ASCII digits, already validated.
                let value = secret
                    .expose()
                    .iter()
                    .fold(0u32, |value, byte| value * 10 + u32::from(*byte - b'0'));
                reply_with(self.bus, &call, |message| message.append_u32(value))
            }
            PairPromptKind::DisplayPasskey(_) | PairPromptKind::DisplayPin(_) => {
                self.approved_display = Some(prompt.kind);
                reply_empty(self.bus, &call)
            }
            PairPromptKind::ConfirmPasskey(_) | PairPromptKind::ConfirmDevice => {
                reply_empty(self.bus, &call)
            }
        }
    }
}

/// Nonblocking D-Bus call on the same connection as the pairing agent.
/// A pending Pair can receive and answer authenticated Agent1 methods.
#[allow(clippy::too_many_arguments)] // explicit method target+deadline+cancel context
fn async_method(
    bus: &Bus,
    owner: &str,
    path: &str,
    iface: &str,
    method: &str,
    timeout: Duration,
    alive: &dyn Fn() -> bool,
    mut agent: Option<(&mut AgentInbox, &mut PairAgent<'_>)>,
) -> MethodOutcome {
    if !alive() {
        return MethodOutcome::Interrupted;
    }
    let Ok(message) = bus.new_call(owner, path, iface, method) else {
        return MethodOutcome::Interrupted;
    };
    let mut reply = Box::new(MethodReply {
        owner: owner.to_owned(),
        outcome: None,
    });
    let mut raw_slot = ptr::null_mut();
    // SAFETY: live connection/message and boxed reply context retained until
    // the RAII slot is dropped on all return paths.
    let rc = unsafe {
        agent_raw::sd_bus_call_async(
            bus.raw(),
            &mut raw_slot,
            message.raw(),
            method_reply,
            (&mut *reply as *mut MethodReply).cast(),
            timeout.as_micros().min(u128::from(u64::MAX)) as u64,
        )
    };
    if rc < 0 {
        return MethodOutcome::Interrupted;
    }
    let Some(_slot) = Slot::new(raw_slot) else {
        return MethodOutcome::Interrupted;
    };
    let deadline = Instant::now() + timeout;
    loop {
        if !alive() || Instant::now() >= deadline {
            return MethodOutcome::Interrupted;
        }
        for _ in 0..MAX_DISPATCH {
            // SAFETY: single worker drives its private connection, never
            // reenters from within the registered callback.
            let processed = unsafe { agent_raw::sd_bus_process(bus.raw(), ptr::null_mut()) };
            if processed < 0 {
                return MethodOutcome::Interrupted;
            }
            if let Some((inbox, agent)) = agent.as_mut() {
                if let Some(incoming) = inbox.pending.take() {
                    if !agent.handle(incoming) || agent.canceled {
                        return MethodOutcome::Interrupted;
                    }
                }
            }
            if let Some(outcome) = reply.outcome {
                return outcome;
            }
            if processed == 0 {
                break;
            }
        }
        // Bounded wait permits close/timeout cancellation; this is worker-only.
        if unsafe { agent_raw::sd_bus_wait(bus.raw(), 50_000) } < 0 {
            return MethodOutcome::Interrupted;
        }
    }
}
fn pair(
    bus: &Bus,
    identity: &Identity,
    record: &Record,
    alive: &dyn Fn() -> bool,
    prompt: &mut dyn FnMut(PairPrompt) -> Option<PairResponse>,
) -> bool {
    // Advertise only our supported explicit confirmation/keyboard/display
    // methods; never NoInputNoOutput, never RequestDefaultAgent, never Trust.
    let mut inbox = Box::new(AgentInbox {
        owner: identity.owner.clone(),
        pending: None,
    });
    let mut raw_slot = ptr::null_mut();
    // SAFETY: path static and inbox lives until object slot removal.
    if unsafe {
        agent_raw::sd_bus_add_object(
            bus.raw(),
            &mut raw_slot,
            c"/org/veyra/BluetoothAgent".as_ptr(),
            agent_callback,
            (&mut *inbox as *mut AgentInbox).cast(),
        )
    } < 0
    {
        return false;
    }
    let Some(object_slot) = Slot::new(raw_slot) else {
        return false;
    };
    let registered = bus
        .call(
            &identity.owner,
            "/org/bluez",
            AGENT_MANAGER,
            "RegisterAgent",
            READ_TIMEOUT,
            |m| {
                m.append_path(AGENT_PATH)?;
                m.append_str("KeyboardDisplay")
            },
        )
        .and_then(|mut m| m.end())
        .unwrap_or(false);
    if !registered {
        return false;
    }
    let mut agent = PairAgent {
        bus,
        device: record,
        owner: &identity.owner,
        alive,
        prompt,
        approved_display: None,
        canceled: false,
        own_challenge: false,
    };
    let outcome = async_method(
        bus,
        &identity.owner,
        &record.path,
        DEVICE,
        "Pair",
        PAIR_TIMEOUT,
        alive,
        Some((&mut inbox, &mut agent)),
    );
    if outcome == MethodOutcome::Interrupted && agent.own_challenge {
        // CancelPairing is not client-scoped. Only call it after receiving
        // an authenticated challenge for our exact own agent and target.
        // A definite BlueZ error (such as another client's InProgress)
        // or an unproven operation must not cancel another user's pair.
        let _ = call_empty(
            bus,
            &identity.owner,
            &record.path,
            DEVICE,
            "CancelPairing",
            READ_TIMEOUT,
        );
    }
    let _ = bus.call(
        &identity.owner,
        "/org/bluez",
        AGENT_MANAGER,
        "UnregisterAgent",
        READ_TIMEOUT,
        |m| m.append_path(AGENT_PATH),
    );
    drop(object_slot);
    outcome == MethodOutcome::Success && alive()
}

fn discovery_session(
    start: impl FnOnce() -> MethodOutcome,
    wait: impl FnOnce(),
    stop: impl FnOnce() -> bool,
    alive: &dyn Fn() -> bool,
) -> bool {
    let started = start() == MethodOutcome::Success;
    if started {
        wait();
    }
    let stopped = stop();
    started && stopped && alive()
}
fn scan(bus: &Bus, identity: &Identity, alive: &dyn Fn() -> bool) -> bool {
    // Both methods use this SAME connection. Even an uncertain start
    // releases only our own discovery session; connection Drop is fallback.
    discovery_session(
        || {
            async_method(
                bus,
                &identity.owner,
                &identity.adapter,
                ADAPTER,
                "StartDiscovery",
                READ_TIMEOUT,
                alive,
                None,
            )
        },
        || {
            let deadline = Instant::now() + SCAN_TIME;
            while alive() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(50));
            }
        },
        || {
            call_empty(
                bus,
                &identity.owner,
                &identity.adapter,
                ADAPTER,
                "StopDiscovery",
                READ_TIMEOUT,
            )
        },
        alive,
    )
}

fn same_device<'a>(fresh: &'a Reading, presented: &Reading, key: NetworkKey) -> Option<&'a Record> {
    let before = presented.records.iter().find(|r| r.device.key == key)?;
    let now = fresh
        .records
        .iter()
        .find(|r| r.device.key == key && r.path == before.path)?;
    (now.device.paired == before.device.paired
        && now.device.connected == before.device.connected
        && now.blocked == before.blocked
        && now.address_type == before.address_type
        && now.device.label == before.device.label)
        .then_some(now)
}
fn connected_keys(reading: &Reading) -> HashSet<NetworkKey> {
    reading
        .records
        .iter()
        .filter(|r| r.device.connected)
        .map(|r| r.device.key)
        .collect()
}

/// Apply only the exact authorized, still-live record. Every success is
/// checked by a new authoritative readback, never a command's exit status.
pub(crate) fn apply(
    action: BluetoothAction,
    confirmed: bool,
    secret: Option<&Secret>,
    presented: &Reading,
    alive: &dyn Fn() -> bool,
    prompt: &mut dyn FnMut(PairPrompt) -> Option<PairResponse>,
) -> bool {
    let snapshot = RadioSnapshot {
        bluetooth: presented.state.clone(),
        ..Default::default()
    };
    let radio_action = RadioAction::Bluetooth(action);
    if !alive()
        || secret.is_some()
        || !radio_action.available(&snapshot)
        || (radio_action.requires_confirmation(&snapshot) && !confirmed)
    {
        return false;
    }
    let Ok(bus) = Bus::open() else {
        return false;
    };
    let fresh = read_on(&bus);
    let Some(identity) = fresh.identity.as_ref() else {
        return false;
    };
    if presented.identity.as_ref() != Some(identity)
        || fresh.state.enabled != presented.state.enabled
        || !same_owner(&bus, identity)
        || !alive()
    {
        return false;
    }
    let fresh_snapshot = RadioSnapshot {
        bluetooth: fresh.state.clone(),
        ..Default::default()
    };
    if !radio_action.available(&fresh_snapshot) {
        return false;
    }
    let applied = match action {
        BluetoothAction::Power(powered) => {
            if !powered && connected_keys(&fresh) != connected_keys(presented) {
                return false;
            }
            set_power(&bus, identity, powered)
        }
        BluetoothAction::Scan => scan(&bus, identity, alive),
        BluetoothAction::Pair(key) => {
            let Some(record) = same_device(&fresh, presented, key) else {
                return false;
            };
            if record.blocked || !record.device.pairable {
                return false;
            }
            pair(&bus, identity, record, alive, prompt)
        }
        BluetoothAction::Connect(key) | BluetoothAction::Disconnect(key) => {
            let Some(record) = same_device(&fresh, presented, key) else {
                return false;
            };
            let method = if matches!(action, BluetoothAction::Connect(_)) {
                if record.blocked || !record.device.connectable {
                    return false;
                }
                "Connect"
            } else {
                "Disconnect"
            };
            async_method(
                &bus,
                &identity.owner,
                &record.path,
                DEVICE,
                method,
                CONNECT_TIMEOUT,
                alive,
                None,
            ) == MethodOutcome::Success
        }
    };
    if !applied || !alive() {
        return false;
    }
    let observed = read_on(&bus);
    if observed.identity.as_ref() != Some(identity) {
        return false;
    }
    radio_action.confirmed(&RadioSnapshot {
        bluetooth: observed.state,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn adapter(powered: bool) -> AdapterInfo {
        AdapterInfo {
            path: "/org/bluez/hci0".into(),
            powered: Some(powered),
            address: Some("00:11:22:33:44:55".into()),
        }
    }
    fn fixture_device(
        n: u8,
        label: &str,
        paired: bool,
        connected: bool,
        blocked: bool,
    ) -> DeviceInfo {
        DeviceInfo {
            path: format!("/org/bluez/hci0/dev_00_11_22_33_44_{n:02X}"),
            adapter: Some("/org/bluez/hci0".into()),
            alias: Some(label.into()),
            name: None,
            paired: Some(paired),
            connected: Some(connected),
            blocked: Some(blocked),
            address_type: Some("public".into()),
        }
    }
    fn fixture(devices: Vec<DeviceInfo>) -> Reading {
        project(
            "qa-bus".into(),
            ":1.42".into(),
            Objects {
                adapters: vec![adapter(true)],
                devices,
            },
        )
    }
    #[test]
    fn cancelled_or_uncertain_discovery_always_releases_same_session() {
        use std::cell::Cell;
        for outcome in [
            MethodOutcome::Success,
            MethodOutcome::Interrupted,
            MethodOutcome::DefiniteError,
        ] {
            let stopped = Cell::new(false);
            let waited = Cell::new(false);
            let result = discovery_session(
                || outcome,
                || waited.set(true),
                || {
                    stopped.set(true);
                    true
                },
                &|| false,
            );
            assert!(!result && stopped.get());
            assert_eq!(waited.get(), outcome == MethodOutcome::Success);
        }
    }
    #[test]
    fn adapter_reuse_changes_private_identity_and_tokens() {
        let before = fixture(vec![fixture_device(1, "QA", true, false, false)]);
        let mut adapter = adapter(true);
        adapter.address = Some("01:11:22:33:44:55".into());
        let after = project(
            "qa-bus".into(),
            ":1.42".into(),
            Objects {
                adapters: vec![adapter],
                devices: vec![fixture_device(1, "QA", true, false, false)],
            },
        );
        assert!(before.identity != after.identity);
        assert_ne!(before.records[0].device.key, after.records[0].device.key);
    }
    #[test]
    fn real_paths_validated_and_public_labels_never_address_like() {
        assert!(adapter_path("/org/bluez/hci0"));
        assert!(!adapter_path("/org/bluez/hci01"));
        assert_eq!(
            device_adapter("/org/bluez/hci2/dev_12_AB_34_CD_56_EF"),
            Some("/org/bluez/hci2")
        );
        assert_eq!(
            device_adapter("/org/bluez/hci2/dev_12_AB_34_CD_56_XY"),
            None
        );
        assert_eq!(clean_label("Headset 00:11:22:33:44:55"), None);
        assert_eq!(clean_label("00-11-22-33-44-55"), None);
        assert_eq!(
            clean_label("Device\u{202e}\n name"),
            Some("Device name".into())
        );
        let r = fixture(vec![fixture_device(1, "QA Headset", true, true, false)]);
        let debug = format!("{r:?}");
        assert!(
            !debug.contains("00_11") && !debug.contains("QA Headset") && !debug.contains(":1.42")
        );
    }
    #[test]
    fn no_or_multiple_adapter_unavailable_and_unknown_props_never_guessed() {
        assert_eq!(
            project("a".into(), ":1.1".into(), Objects::default())
                .state
                .state,
            RadioState::NoAdapter
        );
        let mut other = adapter(true);
        other.path = "/org/bluez/hci1".into();
        let r = project(
            "a".into(),
            ":1.1".into(),
            Objects {
                adapters: vec![adapter(true), other],
                devices: vec![],
            },
        );
        assert_eq!(r.state.state, RadioState::Unknown);
        assert!(!r.state.capabilities.power);
        let mut unknown = fixture_device(1, "Unknown", true, false, false);
        unknown.connected = None;
        let r = fixture(vec![unknown]);
        assert_eq!(r.state.devices, Some(vec![]));
    }
    #[test]
    fn actual_blocked_device_visible_but_not_connectable_and_keys_stable() {
        let records = || {
            vec![
                fixture_device(1, "Paired", true, false, true),
                fixture_device(2, "Nearby", false, false, false),
            ]
        };
        let a = fixture(records());
        let b = fixture(records());
        assert_eq!(a, b);
        let rows = a.state.devices.as_ref().unwrap();
        let blocked = rows.iter().find(|r| r.label == "Paired").unwrap();
        assert!(!blocked.connectable && !blocked.pairable);
        let nearby = rows.iter().find(|r| r.label == "Nearby").unwrap();
        assert!(nearby.pairable && !nearby.paired);
        let changed_owner = project(
            "qa-bus".into(),
            ":1.43".into(),
            Objects {
                adapters: vec![adapter(true)],
                devices: records(),
            },
        );
        assert_ne!(a.state.devices, changed_owner.state.devices);
        let changed = fixture(vec![fixture_device(1, "Paired", true, true, true)]);
        assert!(same_device(&changed, &a, blocked.key).is_none());
    }
    #[test]
    fn named_cache_bounded_connected_and_paired_prioritized() {
        let mut list: Vec<_> = (0..25)
            .map(|n| fixture_device(n, &format!("Fixture {n}"), false, false, false))
            .collect();
        list.push(fixture_device(99, "Connected", true, true, false));
        let r = fixture(list);
        assert_eq!(r.state.devices.as_ref().unwrap().len(), MAX_NETWORKS);
        assert!(r.state.devices.as_ref().unwrap()[0].connected);
        assert_eq!(r.state.state, RadioState::Connected);
    }
    #[test]
    fn agent_requires_exact_path_and_signature_and_never_auto_accepts() {
        assert!(matches!(
            classify_prompt("RequestConfirmation", "ou", true, Some(123456), None),
            Challenge::Prompt(PairPromptKind::ConfirmPasskey(123456))
        ));
        assert!(matches!(
            classify_prompt("RequestConfirmation", "ou", false, Some(123456), None),
            Challenge::Unsupported
        ));
        assert!(matches!(
            classify_prompt("RequestConfirmation", "ou", true, Some(1_000_000), None),
            Challenge::Unsupported
        ));
        assert!(matches!(
            classify_prompt("AuthorizeService", "os", true, None, None),
            Challenge::Unsupported
        ));
        assert!(matches!(
            classify_prompt("RequestAuthorization", "o", true, None, None),
            Challenge::Prompt(PairPromptKind::ConfirmDevice)
        ));
        assert!(matches!(
            classify_prompt("DisplayPinCode", "os", true, None, Some("AA:BB")),
            Challenge::Unsupported
        ));
        assert!(matches!(
            classify_prompt("Cancel", "", false, None, None),
            Challenge::Cancel
        ));
        let prompt = PairPrompt {
            token: 7,
            device: NetworkKey(11),
            kind: PairPromptKind::EnterPasskey,
        };
        assert!(
            !PairResponse {
                token: 8,
                accepted: true,
                secret: Secret::new(b"123456")
            }
            .valid_for(&prompt)
        );
        assert!(
            !PairResponse {
                token: 7,
                accepted: true,
                secret: None
            }
            .valid_for(&prompt)
        );
        assert!(
            PairResponse {
                token: 7,
                accepted: true,
                secret: Secret::new(b"012345")
            }
            .valid_for(&prompt)
        );
    }
    #[test]
    #[ignore = "explicit read-only real BlueZ availability probe; no scans or addresses"]
    fn real_read_only() {
        let r = read();
        println!(
            "bluetooth actual state={:?}, adapter_known={}, rows={}",
            r.state.state,
            r.identity.is_some(),
            r.state.devices.as_ref().map_or(0, Vec::len)
        );
    }
}
