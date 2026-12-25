//! Explicit, worker-only NetworkManager operations. Every public key is tied
//! to the displayed daemon/device/AP/profile snapshot; no external commands,
//! default-SSID guessing, secret lookup, or idle scan. Remembering a network
//! requires the separately verified installed-native account and explicit consent.
//! A service may still change its state between two D-Bus messages. Mutations
//! target the verified unique daemon, device and AP and are read back, never
//! retried or "rolled back" after an uncertain result.
use crate::network_bus::{Bus, Message};
use std::{
    io, thread,
    time::{Duration, Instant},
};
use veyra_ui::network_ipc::{
    MAX_NETWORKS, NetworkKey, RadioState, Secret, WifiAction, WifiCapabilities, WifiNetwork,
    WifiSecurity, WifiSnapshot,
};

const NM: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const WIRELESS_TYPE: &str = "802-11-wireless";
const SECURITY_TYPE: &str = "802-11-wireless-security";
const PATH_LIMIT: usize = 200;
const READ_LIMIT: Duration = Duration::from_secs(3);
const CALL_LIMIT: Duration = Duration::from_secs(1);
const MAX_APS: usize = 64;
const MAX_PROFILES: usize = 32;
const MAX_DEVICES: usize = 32;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Wi-Fi service data")
}
fn require(condition: bool) -> io::Result<()> {
    if condition { Ok(()) } else { Err(invalid()) }
}
fn enter(m: &mut Message, kind: u8, sig: &str) -> io::Result<()> {
    require(m.enter(kind, sig)?)
}
fn complete(m: &mut Message) -> io::Result<()> {
    require(m.end()?)
}
fn variant<T>(
    m: &mut Message,
    sig: &str,
    read: impl FnOnce(&mut Message) -> io::Result<T>,
) -> io::Result<T> {
    enter(m, b'v', sig)?;
    let value = read(m)?;
    complete(m)?;
    m.exit()?;
    Ok(value)
}
fn paths(m: &mut Message, max: usize) -> io::Result<Vec<String>> {
    enter(m, b'a', "o")?;
    let mut values = Vec::new();
    while !m.end()? {
        require(values.len() < max)?;
        let value = m.read_path(PATH_LIMIT)?;
        require(!values.contains(&value))?;
        values.push(value);
    }
    m.exit()?;
    Ok(values)
}
fn properties(
    m: &mut Message,
    mut visit: impl FnMut(&str, &mut Message) -> io::Result<()>,
) -> io::Result<()> {
    enter(m, b'a', "{sv}")?;
    let mut keys = Vec::new();
    while m.enter(b'e', "sv")? {
        require(keys.len() < 128)?;
        let key = m.read_str(128)?;
        require(!keys.contains(&key))?;
        visit(&key, m)?;
        keys.push(key);
        complete(m)?;
        m.exit()?;
    }
    m.exit()?;
    Ok(())
}
fn numeric_path(path: &str, prefix: &str) -> Option<u64> {
    let suffix = path.strip_prefix(prefix)?;
    let id = suffix.parse::<u64>().ok()?;
    (id > 0 && suffix == id.to_string()).then_some(id)
}
fn device_path(path: &str) -> bool {
    numeric_path(path, "/org/freedesktop/NetworkManager/Devices/").is_some()
}
fn profile_path(path: &str) -> bool {
    numeric_path(path, "/org/freedesktop/NetworkManager/Settings/").is_some()
}
fn active_path(path: &str) -> bool {
    path == "/" || numeric_path(path, "/org/freedesktop/NetworkManager/ActiveConnection/").is_some()
}
fn ap_key(path: &str) -> Option<NetworkKey> {
    numeric_path(path, "/org/freedesktop/NetworkManager/AccessPoint/").map(NetworkKey)
}
fn ap_path(path: &str) -> bool {
    path == "/" || ap_key(path).is_some()
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    bus: String,
    owner: String,
}
struct Client<'a> {
    bus: &'a Bus,
    stamp: &'a Stamp,
    deadline: Instant,
}
impl Client<'_> {
    fn call(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        build: impl FnOnce(&mut Message) -> io::Result<()>,
    ) -> io::Result<Message> {
        self.bus.call(
            &self.stamp.owner,
            path,
            interface,
            method,
            self.deadline.saturating_duration_since(Instant::now()),
            build,
        )
    }
    fn all(&self, path: &str, interface: &str) -> io::Result<Message> {
        self.call(path, PROPERTIES, "GetAll", |m| m.append_str(interface))
    }
    fn get<T>(
        &self,
        path: &str,
        interface: &str,
        key: &str,
        sig: &str,
        read: impl FnOnce(&mut Message) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut m = self.call(path, PROPERTIES, "Get", |m| {
            m.append_str(interface)?;
            m.append_str(key)
        })?;
        let value = variant(&mut m, sig, read)?;
        complete(&mut m)?;
        Ok(value)
    }
    fn device_paths(&self) -> io::Result<Vec<String>> {
        let mut m = self.call(ROOT, NM, "GetDevices", |_| Ok(()))?;
        let all = paths(&mut m, MAX_DEVICES)?;
        complete(&mut m)?;
        require(all.iter().all(|p| device_path(p)))?;
        Ok(all)
    }
    fn permissions(&self) -> io::Result<Permissions> {
        let mut m = self.call(ROOT, NM, "GetPermissions", |_| Ok(()))?;
        enter(&mut m, b'a', "{ss}")?;
        let mut p = Permissions::default();
        let mut count = 0;
        while m.enter(b'e', "ss")? {
            count += 1;
            require(count <= 128)?;
            let name = m.read_str(160)?;
            let yes = m.read_str(16)? == "yes";
            match name.as_str() {
                "org.freedesktop.NetworkManager.enable-disable-wifi" => p.power = yes,
                "org.freedesktop.NetworkManager.wifi.scan" => p.scan = yes,
                "org.freedesktop.NetworkManager.network-control" => p.control = yes,
                "org.freedesktop.NetworkManager.settings.modify.system" => p.create = yes,
                "org.freedesktop.NetworkManager.settings.modify.own" => p.create_own = yes,
                _ => {}
            }
            complete(&mut m)?;
            m.exit()?;
        }
        m.exit()?;
        complete(&mut m)?;
        Ok(p)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Permissions {
    power: bool,
    scan: bool,
    control: bool,
    create: bool,
    create_own: bool,
}
#[derive(Clone, PartialEq, Eq)]
struct DeviceToken {
    path: String,
    interface: String,
    udi: String,
}
#[derive(Clone, Default, PartialEq, Eq)]
struct Link {
    connection: String,
    ap: String,
    device_state: u32,
}
impl Link {
    fn active(&self) -> bool {
        self.connection != "/" || self.ap != "/" || matches!(self.device_state, 40..=110)
    }
}

struct DeviceInfo {
    token: DeviceToken,
    managed: bool,
    real: bool,
    state: u32,
    active: String,
    profiles: Option<Vec<String>>,
}
fn device(c: &Client<'_>, path: String) -> io::Result<DeviceInfo> {
    let mut token = DeviceToken {
        path,
        interface: String::new(),
        udi: String::new(),
    };
    let (mut managed, mut real, mut state, mut active, mut profiles) =
        (None, None, None, None, None);
    let mut m = c.all(&token.path, DEVICE)?;
    properties(&mut m, |k, m| {
        match k {
            "Managed" => managed = Some(variant(m, "b", Message::read_bool)?),
            "Real" => real = Some(variant(m, "b", Message::read_bool)?),
            "State" => state = Some(variant(m, "u", Message::read_u32)?),
            "ActiveConnection" => active = Some(variant(m, "o", |m| m.read_path(PATH_LIMIT))?),
            "Interface" => token.interface = variant(m, "s", |m| m.read_str(32))?,
            "Udi" => token.udi = variant(m, "s", |m| m.read_str(1024))?,
            "AvailableConnections" => {
                profiles = Some(variant(m, "ao", |m| paths(m, MAX_PROFILES))?)
            }
            _ => m.skip("v")?,
        }
        Ok(())
    })?;
    complete(&mut m)?;
    require(!token.udi.is_empty() && !token.interface.is_empty())?;
    let active = active.ok_or_else(invalid)?;
    require(active_path(&active))?;
    if let Some(p) = &profiles {
        require(p.iter().all(|p| profile_path(p)))?;
    }
    Ok(DeviceInfo {
        token,
        managed: managed.ok_or_else(invalid)?,
        real: real.ok_or_else(invalid)?,
        state: state.ok_or_else(invalid)?,
        active,
        profiles,
    })
}
fn wireless_link(c: &Client<'_>, d: &DeviceInfo) -> io::Result<(Link, Option<i64>)> {
    let (mut ap, mut scan) = (None, None);
    let mut m = c.all(&d.token.path, WIRELESS)?;
    properties(&mut m, |key, m| {
        match key {
            "ActiveAccessPoint" => ap = Some(variant(m, "o", |m| m.read_path(PATH_LIMIT))?),
            "LastScan" => scan = Some(variant(m, "x", Message::read_i64)?),
            _ => m.skip("v")?,
        }
        Ok(())
    })?;
    complete(&mut m)?;
    let ap = ap.ok_or_else(invalid)?;
    require(ap_path(&ap))?;
    Ok((
        Link {
            connection: d.active.clone(),
            ap,
            device_state: d.state,
        },
        scan,
    ))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Security {
    Open,
    Psk,
    Sae,
    Transition,
    #[default]
    Unsupported,
}
impl Security {
    fn public(self) -> WifiSecurity {
        match self {
            Self::Open => WifiSecurity::Open,
            Self::Psk | Self::Sae | Self::Transition => WifiSecurity::Personal,
            Self::Unsupported => WifiSecurity::Unsupported,
        }
    }
    fn requires_secret(self) -> bool {
        matches!(self, Self::Psk | Self::Sae | Self::Transition)
    }
    fn key_mgmt(self) -> Option<&'static str> {
        match self {
            Self::Psk | Self::Transition => Some("wpa-psk"),
            Self::Sae => Some("sae"),
            _ => None,
        }
    }
    fn valid_secret(self, secret: &Secret) -> bool {
        let bytes = secret.expose();
        match self {
            Self::Psk | Self::Transition => {
                ((8..=63).contains(&bytes.len()) && bytes.iter().all(|b| (32..=126).contains(b)))
                    || (bytes.len() == 64 && bytes.iter().all(u8::is_ascii_hexdigit))
            }
            Self::Sae => !bytes.is_empty(),
            _ => false,
        }
    }
}
fn security(flags: u32, wpa: u32, rsn: u32, mode: u32) -> Security {
    // No WEP, WPA1-only, enterprise, OWE, mesh, ad-hoc, or unknown flags.
    const PSK: u32 = 0x100;
    const SAE: u32 = 0x400;
    const CIPHERS: u32 = 0xff;
    if mode != 2 || flags & !0xf != 0 {
        return Security::Unsupported;
    }
    if flags & 1 == 0 && wpa == 0 && rsn == 0 {
        return Security::Open;
    }
    if flags & 1 == 0 || (wpa | rsn) & !(PSK | SAE | CIPHERS) != 0 {
        return Security::Unsupported;
    }
    match rsn & (PSK | SAE) {
        PSK => Security::Psk,
        SAE => Security::Sae,
        n if n == PSK | SAE => Security::Transition,
        _ => Security::Unsupported,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ApToken {
    path: String,
    key: NetworkKey,
    ssid: Vec<u8>,
    bssid: [u8; 6],
    flags: u32,
    wpa: u32,
    rsn: u32,
    mode: u32,
    security: Security,
}
struct AccessPoint {
    token: ApToken,
    signal: Option<u8>,
    label: String,
    visible_name: bool,
    last_seen: Option<i32>,
}
fn bssid(s: &str) -> Option<[u8; 6]> {
    let mut result = [0u8; 6];
    let mut parts = s.split(':');
    for part in &mut result {
        let p = parts.next()?;
        if p.len() != 2 {
            return None;
        }
        *part = u8::from_str_radix(p, 16).ok()?;
    }
    (parts.next().is_none() && result != [0; 6] && result != [255; 6] && result[0] & 1 == 0)
        .then_some(result)
}
fn ssid_label(bytes: &[u8]) -> (String, bool) {
    if bytes.is_empty() {
        return ("Скрытая сеть".into(), false);
    }
    // Disallow controls and bidi overrides/isolates in untrusted display names.
    let name=std::str::from_utf8(bytes).ok().filter(|s| !s.trim().is_empty() && !s.chars().any(|c|c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200e}'|'\u{200f}'|'\u{061c}')));
    name.map(|s| (s.to_owned(), true))
        .unwrap_or(("Неизвестное имя".into(), false))
}
fn access_point(c: &Client<'_>, path: String) -> io::Result<AccessPoint> {
    let key = ap_key(&path).ok_or_else(invalid)?;
    let (mut ssid, mut address, mut flags, mut wpa, mut rsn, mut mode, mut signal) =
        (None, None, None, None, None, None, None);
    let mut last_seen = None;
    let mut m = c.all(&path, AP)?;
    properties(&mut m, |k, m| {
        match k {
            "Ssid" => ssid = Some(variant(m, "ay", |m| m.read_bytes(32))?),
            "HwAddress" => address = bssid(&variant(m, "s", |m| m.read_str(17))?),
            "Flags" => flags = Some(variant(m, "u", Message::read_u32)?),
            "WpaFlags" => wpa = Some(variant(m, "u", Message::read_u32)?),
            "RsnFlags" => rsn = Some(variant(m, "u", Message::read_u32)?),
            "Mode" => mode = Some(variant(m, "u", Message::read_u32)?),
            "LastSeen" => last_seen = Some(variant(m, "i", Message::read_i32)?),
            "Strength" => signal = Some(variant(m, "y", Message::read_byte)?).filter(|n| *n <= 100),
            _ => m.skip("v")?,
        }
        Ok(())
    })?;
    complete(&mut m)?;
    let (ssid, flags, wpa, rsn, mode) = (
        ssid.ok_or_else(invalid)?,
        flags.ok_or_else(invalid)?,
        wpa.ok_or_else(invalid)?,
        rsn.ok_or_else(invalid)?,
        mode.ok_or_else(invalid)?,
    );
    let (label, visible_name) = ssid_label(&ssid);
    Ok(AccessPoint {
        token: ApToken {
            path,
            key,
            ssid,
            bssid: address.ok_or_else(invalid)?,
            flags,
            wpa,
            rsn,
            mode,
            security: security(flags, wpa, rsn, mode),
        },
        signal,
        label,
        visible_name,
        last_seen,
    })
}

#[derive(Clone, PartialEq, Eq)]
struct ProfileToken {
    path: String,
    uuid: String,
    ssid: Vec<u8>,
    mode: Option<String>,
    hidden: bool,
    bssid: Option<Vec<u8>>,
    key_mgmt: Option<String>,
    permissions: Vec<String>,
    autoconnect: Option<bool>,
}
fn profile(c: &Client<'_>, path: String) -> io::Result<Option<ProfileToken>> {
    let mut value = ProfileToken {
        path,
        uuid: String::new(),
        ssid: Vec::new(),
        mode: None,
        hidden: false,
        bssid: None,
        key_mgmt: None,
        permissions: Vec::new(),
        autoconnect: None,
    };
    let (mut ty, mut wsec, mut enterprise) = (None, false, false);
    // GetSettings explicitly excludes NM secrets; never GetSecrets.
    let mut m = c.call(&value.path, PROFILE, "GetSettings", |_| Ok(()))?;
    enter(&mut m, b'a', "{sa{sv}}")?;
    let mut sections = Vec::new();
    while m.enter(b'e', "sa{sv}")? {
        require(sections.len() < 64)?;
        let section = m.read_str(128)?;
        require(!sections.contains(&section))?;
        if section == SECURITY_TYPE {
            wsec = true;
        }
        if section == "802-1x" {
            enterprise = true;
        }
        properties(&mut m, |key, m| {
            match (section.as_str(), key) {
                ("connection", "type") => ty = Some(variant(m, "s", |m| m.read_str(64))?),
                ("connection", "uuid") => value.uuid = variant(m, "s", |m| m.read_str(64))?,
                ("connection", "autoconnect") => value.autoconnect = Some(variant(m, "b", Message::read_bool)?),
                ("connection", "permissions") => value.permissions = variant(m,"as",|m|{
                    enter(m,b'a',"s")?;
                    let mut rows=Vec::new();
                    while !m.end()? { require(rows.len()<32)?; rows.push(m.read_str(128)?); }
                    m.exit()?;
                    Ok(rows)
                })?,
                (WIRELESS_TYPE, "ssid") => value.ssid = variant(m, "ay", |m| m.read_bytes(32))?,
                (WIRELESS_TYPE, "mode") => value.mode = Some(variant(m, "s", |m| m.read_str(32))?),
                (WIRELESS_TYPE, "hidden") => value.hidden = variant(m, "b", Message::read_bool)?,
                (WIRELESS_TYPE, "bssid") => {
                    value.bssid = Some(variant(m, "ay", |m| m.read_bytes(6))?)
                }
                (SECURITY_TYPE, "key-mgmt") => {
                    value.key_mgmt = Some(variant(m, "s", |m| m.read_str(32))?)
                }
                _ => m.skip("v")?,
            }
            Ok(())
        })?;
        sections.push(section);
        complete(&mut m)?;
        m.exit()?;
    }
    m.exit()?;
    complete(&mut m)?;
    if ty.as_deref() != Some(WIRELESS_TYPE)
        || enterprise
        || value.uuid.is_empty()
        || value.hidden
        || value.ssid.is_empty()
        || value.mode.as_deref().is_some_and(|v| v != "infrastructure")
        || (wsec && value.key_mgmt.is_none())
        || value.bssid.as_ref().is_some_and(|a| a.len() != 6)
    {
        return Ok(None);
    }
    Ok(Some(value))
}
fn compatible(p: &ProfileToken, a: &ApToken) -> bool {
    p.ssid == a.ssid
        && p.bssid.as_ref().is_none_or(|b| b == &a.bssid)
        && matches!(
            (a.security, p.key_mgmt.as_deref()),
            (Security::Open, None)
                | (Security::Psk, Some("wpa-psk"))
                | (Security::Sae, Some("sae" | "wpa-psk"))
                | (Security::Transition, Some("sae" | "wpa-psk"))
        )
}
#[derive(Clone, PartialEq, Eq)]
struct Candidate {
    ap: ApToken,
    profile: Option<ProfileToken>,
    joinable: bool,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Reading {
    pub state: WifiSnapshot,
    stamp: Option<Stamp>,
    device: Option<DeviceToken>,
    link: Option<Link>,
    candidates: Vec<Candidate>,
    last_scan: Option<i64>,
    permissions: Permissions,
    installed_user: Option<String>,
}
impl Reading {
    fn candidate(&self, key: NetworkKey) -> Option<&Candidate> {
        self.candidates.iter().find(|c| c.ap.key == key)
    }
    fn same_authority(&self, other: &Self) -> bool {
        self.stamp.is_some()
            && self.device.is_some()
            && self.stamp == other.stamp
            && self.device == other.device
            && self.link == other.link
    }
}

fn installed_user(bus:&Bus,policy:Option<&crate::native_session::Policy>)->Option<String>{
    let policy=policy.filter(|p|!p.live)?;
    if crate::native_session::Policy::load().ok().flatten().as_ref()!=Some(policy)
        || !crate::audio_brightness::active_local_session(bus) {return None;}
    Some(policy.user.clone())
}
fn read_on(bus: &Bus, policy:Option<&crate::native_session::Policy>) -> io::Result<Reading> {
    let mut r = Reading::default();
    let Some(owner) = bus.owner(NM)? else {
        r.state.state = RadioState::ServiceUnavailable;
        return Ok(r);
    };
    let stamp = Stamp {
        bus: bus.id()?,
        owner,
    };
    let c = Client {
        bus,
        stamp: &stamp,
        deadline: Instant::now() + READ_LIMIT,
    };
    let enabled = c.get(ROOT, NM, "WirelessEnabled", "b", Message::read_bool)?;
    let hardware = c.get(ROOT, NM, "WirelessHardwareEnabled", "b", Message::read_bool)?;
    r.state.enabled = Some(enabled);
    let mut wireless = Vec::new();
    for path in c.device_paths()? {
        if c.get(&path, DEVICE, "DeviceType", "u", Message::read_u32)? == 2 {
            let d = device(&c, path)?;
            if d.real {
                wireless.push(d);
            }
        }
    }
    if wireless.is_empty() {
        r.state.state = RadioState::NoAdapter;
        return Ok(r);
    }
    // Global power and connection selection must not silently target one
    // arbitrary adapter when more than one real Wi-Fi adapter exists.
    if wireless.len() != 1 {
        return Ok(r);
    }
    let d = wireless.pop().ok_or_else(invalid)?;
    let (link, last_scan) = wireless_link(&c, &d)?;
    let state = if !hardware {
        RadioState::HardwareBlocked
    } else if !enabled {
        RadioState::Disabled
    } else if !d.managed {
        RadioState::Unknown
    } else {
        match d.state {
            30 => RadioState::Disconnected,
            40..=90 => RadioState::Connecting,
            100 => RadioState::Connected,
            _ => RadioState::Unknown,
        }
    };
    r.state.state = state;
    r.state.current = ap_key(&link.ap);
    r.device = Some(d.token.clone());
    r.link = Some(link.clone());
    r.last_scan = last_scan;
    let permissions = c.permissions().unwrap_or_default();
    r.permissions = permissions;
    r.installed_user=installed_user(bus,policy);
    let scoped_create=permissions.create_own && r.installed_user.is_some();
    let operational = enabled
        && hardware
        && d.managed
        && matches!(
            state,
            RadioState::Disconnected | RadioState::Connected | RadioState::Connecting
        );
    r.state.capabilities = WifiCapabilities {
        power: hardware && d.managed && permissions.power,
        scan: operational && permissions.scan && last_scan.is_some(),
        join: false,
        disconnect: operational
            && permissions.control
            && r.state.current.is_some()
            && link.connection != "/",
        remember: operational && scoped_create && permissions.control,
    };
    if operational {
        // No profile ambiguity / malformed list is treated as known absence.
        let profiles = d
            .profiles
            .and_then(|paths| {
                paths
                    .into_iter()
                    .map(|p| profile(&c, p))
                    .collect::<io::Result<Vec<_>>>()
                    .ok()
            })
            .map(|profiles| profiles.into_iter().flatten().collect::<Vec<_>>());
        let cached = c
            .call(&d.token.path, WIRELESS, "GetAllAccessPoints", |_| Ok(()))
            .and_then(|mut result| {
                let cached = paths(&mut result, MAX_APS)?;
                complete(&mut result)?;
                Ok(cached)
            });
        if let Ok(mut paths) = cached {
            if link.ap != "/" && !paths.contains(&link.ap) && paths.len() < MAX_APS {
                paths.push(link.ap.clone());
            }
            let mut aps = Vec::new();
            let mut good = true;
            for path in paths {
                match access_point(&c, path) {
                    Ok(ap) => aps.push(ap),
                    Err(_) => {
                        good = false;
                        break;
                    }
                }
            }
            if good {
                // Keep actual active AP first, then stronger APs. A single
                // selectable entry per actual SSID/security avoids duplicate
                // rows; identity remains the selected concrete AP.
                aps.sort_by(|a, b| {
                    (b.token.path == link.ap)
                        .cmp(&(a.token.path == link.ap))
                        .then_with(|| b.signal.cmp(&a.signal))
                        .then_with(|| a.token.key.0.cmp(&b.token.key.0))
                });
                let mut rows = Vec::new();
                for ap in aps {
                    if rows.len() >= MAX_NETWORKS {
                        break;
                    }
                    if r.candidates
                        .iter()
                        .any(|c| c.ap.ssid == ap.token.ssid && c.ap.security == ap.token.security)
                    {
                        continue;
                    }
                    let mut matches = profiles
                        .as_ref()
                        .into_iter()
                        .flatten()
                        .filter(|p| compatible(p, &ap.token));
                    let saved = matches.next().cloned();
                    let ambiguous = matches.next().is_some();
                    let active = ap.token.path == link.ap;
                    let joinable = !active
                        && ap.visible_name
                        && ap.last_seen.is_some_and(|v| v >= 0)
                        && ap.token.security != Security::Unsupported
                        && permissions.control
                        && profiles.is_some()
                        && !ambiguous
                        && (saved.is_some() || permissions.create || scoped_create);
                    rows.push(WifiNetwork {
                        key: ap.token.key,
                        label: ap.label,
                        signal: ap.signal,
                        security: ap.token.security.public(),
                        saved: saved.is_some(),
                        active,
                        joinable,
                    });
                    r.candidates.push(Candidate {
                        ap: ap.token,
                        profile: saved,
                        joinable,
                    });
                }
                r.state.capabilities.join = rows.iter().any(|row| row.joinable);
                r.state.networks = Some(rows);
            }
        }
    }
    // If name changed during interrogation, disable the entire stale catalog.
    require(bus.owner(NM)?.as_deref() == Some(stamp.owner.as_str()))?;
    r.stamp = Some(stamp);
    Ok(r)
}
pub(crate) fn read(policy:Option<&crate::native_session::Policy>) -> Reading {
    Bus::open().and_then(|b| read_on(&b,policy)).unwrap_or_default()
}

fn permitted(
    action: WifiAction,
    confirmed: bool,
    secret: Option<&Secret>,
    old: &Reading,
    fresh: &Reading,
) -> bool {
    if !old.same_authority(fresh) {
        return false;
    }
    let (a, b) = (&old.state, &fresh.state);
    let Some(link) = fresh.link.as_ref() else {
        return false;
    };
    match action {
        WifiAction::Power(value) => {
            a.capabilities.power
                && b.capabilities.power
                && a.enabled == b.enabled
                && a.enabled.is_some_and(|v| v != value)
                && secret.is_none()
                && (value || confirmed)
        }
        WifiAction::Scan => {
            a.capabilities.scan
                && b.capabilities.scan
                && a.enabled == Some(true)
                && b.enabled == Some(true)
                && secret.is_none()
        }
        WifiAction::Disconnect => {
            a.capabilities.disconnect
                && b.capabilities.disconnect
                && confirmed
                && link.active()
                && secret.is_none()
        }
        WifiAction::Join(key) | WifiAction::RememberJoin(key) => {
            let remember=matches!(action,WifiAction::RememberJoin(_));
            let (Some(before), Some(now)) = (old.candidate(key), fresh.candidate(key)) else {
                return false;
            };
            if !a.capabilities.join
                || !b.capabilities.join
                || a.enabled != Some(true)
                || b.enabled != Some(true)
                || !before.joinable
                || !now.joinable
                || before != now
                || (link.active() && !confirmed)
                || (matches!(
                    fresh.state.state,
                    RadioState::Connected | RadioState::Connecting | RadioState::Unknown
                ) && !confirmed)
            {
                return false;
            }
            if remember && (!confirmed || !a.capabilities.remember || !b.capabilities.remember
                || old.installed_user.is_none() || old.installed_user!=fresh.installed_user
                || !fresh.permissions.create_own || now.profile.is_some()) {return false;}
            if now.profile.is_none() && !(fresh.permissions.create ||
                (fresh.permissions.create_own && fresh.installed_user.is_some())) {return false;}
            if now.profile.is_some() || now.ap.security == Security::Open {
                secret.is_none()
            } else {
                now.ap.security.requires_secret()
                    && secret.is_some_and(|s| now.ap.security.valid_secret(s))
            }
        }
    }
}
fn field(
    m: &mut Message,
    key: &str,
    sig: &str,
    append: impl FnOnce(&mut Message) -> io::Result<()>,
) -> io::Result<()> {
    m.open(b'e', "sv")?;
    m.append_str(key)?;
    m.open(b'v', sig)?;
    append(m)?;
    m.close()?;
    m.close()
}
fn section(
    m: &mut Message,
    name: &str,
    append: impl FnOnce(&mut Message) -> io::Result<()>,
) -> io::Result<()> {
    m.open(b'e', "sa{sv}")?;
    m.append_str(name)?;
    m.open(b'a', "{sv}")?;
    append(m)?;
    m.close()?;
    m.close()
}
fn add_connection(
    m: &mut Message,
    device: &str,
    ap: &ApToken,
    secret: Option<&Secret>,
    user: Option<&str>,
    remember: bool,
) -> io::Result<()> {
    require(!remember || user.is_some())?;
    m.open(b'a', "{sa{sv}}")?;
    section(m, "connection", |m| {
        field(m, "id", "s", |m| {
            if remember {let (label,valid)=ssid_label(&ap.ssid);require(valid)?;m.append_str(&label)}
            else {m.append_str("Veyra temporary Wi-Fi")}
        })?;
        field(m, "type", "s", |m| m.append_str(WIRELESS_TYPE))?;
        field(m, "autoconnect", "b", |m| m.append_bool(remember))?;
        if let Some(user)=user{
            field(m,"permissions","as",|m|{
                m.open(b'a',"s")?;
                m.append_str(&format!("user:{user}:"))?;
                m.close()
            })?;
        }
        Ok(())
    })?;
    section(m, WIRELESS_TYPE, |m| {
        field(m, "ssid", "ay", |m| m.append_bytes(&ap.ssid))?;
        field(m, "mode", "s", |m| m.append_str("infrastructure"))?;
        // Initial activation always targets the exact selected AP. A saved
        // SSID/security profile may roam normally on future reconnections.
        if !remember {field(m,"bssid","ay",|m|m.append_bytes(&ap.bssid))?;}
        Ok(())
    })?;
    if let Some(k) = ap.security.key_mgmt() {
        section(m, SECURITY_TYPE, |m| {
            field(m, "key-mgmt", "s", |m| m.append_str(k))?;
            field(m, "psk", "s", |m| {
                m.append_secret(secret.ok_or_else(invalid)?.expose())
            })?;
            // NetworkManager owns the deliberately saved PSK (flag 0); volatile joins never save it.
            field(m, "psk-flags", "u", |m| m.append_u32(if remember {0} else {2}))?;
            field(m, "proto", "as", |m| {
                m.open(b'a', "s")?;
                m.append_str("rsn")?;
                m.close()
            })
        })?;
    }
    for family in ["ipv4", "ipv6"] {
        section(m, family, |m| {
            field(m, "method", "s", |m| m.append_str("auto"))
        })?;
    }
    m.close()?;
    m.append_path(device)?;
    m.append_path(&ap.path)?;
    m.open(b'a', "{sv}")?;
    // NetworkManager discards this volatile in-memory profile on disconnect.
    field(m, "persist", "s", |m| m.append_str(if remember {"disk"} else {"volatile"}))?;
    m.close()
}
fn wait_for(
    bus: &Bus,
    stamp: &Stamp,
    timeout: Duration,
    alive: &dyn Fn() -> bool,
    mut query: impl FnMut(&Client<'_>) -> io::Result<Option<bool>>,
) -> bool {
    let deadline = Instant::now() + timeout;
    while alive() && Instant::now() < deadline {
        if !matches!(bus.owner(NM),Ok(Some(owner)) if owner==stamp.owner) {
            return false;
        }
        let c = Client {
            bus,
            stamp,
            deadline,
        };
        match query(&c) {
            Ok(Some(v)) => return v,
            Err(_) => return false,
            _ => {}
        }
        thread::sleep(
            Duration::from_millis(150).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    false
}
fn apply_on(
    bus: &Bus,
    action: WifiAction,
    confirmed: bool,
    secret: Option<&Secret>,
    presented: &Reading,
    alive: &dyn Fn() -> bool,
    policy:Option<&crate::native_session::Policy>,
) -> io::Result<bool> {
    if !alive() {
        return Ok(false);
    }
    let fresh = read_on(bus,policy)?;
    if !permitted(action, confirmed, secret, presented, &fresh) || !alive() {
        return Ok(false);
    }
    let stamp = fresh.stamp.as_ref().ok_or_else(invalid)?;
    let device = &fresh.device.as_ref().ok_or_else(invalid)?.path;
    let link = fresh.link.as_ref().ok_or_else(invalid)?;
    let c = Client {
        bus,
        stamp,
        deadline: Instant::now() + CALL_LIMIT,
    };
    let send = |path: &str,
                interface: &str,
                method: &str,
                build: &dyn Fn(&mut Message) -> io::Result<()>|
     -> io::Result<Message> {
        if !alive() {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let mut message = bus.new_call(&stamp.owner, path, interface, method)?;
        build(&mut message)?;
        // Query only exact present identity and link after building the
        // mutation. A vanished window or changed adapter/profile cannot
        // authorize an operation based on an old selection.
        let c = Client {
            bus,
            stamp,
            deadline: Instant::now() + CALL_LIMIT,
        };
        let d = self::device(&c, device.clone())?;
        let (actual_link, _) = wireless_link(&c, &d)?;
        let actual_enabled = c.get(ROOT, NM, "WirelessEnabled", "b", Message::read_bool)?;
        let actual_hardware =
            c.get(ROOT, NM, "WirelessHardwareEnabled", "b", Message::read_bool)?;
        require(
            d.real
                && d.managed
                && Some(&d.token) == fresh.device.as_ref()
                && &actual_link == link
                && Some(actual_enabled) == fresh.state.enabled
                && actual_hardware,
        )?;
        // Power is a global setting, never apply when another real adapter
        // appeared after the user approved the original single-adapter state.
        if matches!(action, WifiAction::Power(_)) {
            for path in c.device_paths()? {
                if path != *device
                    && c.get(&path, DEVICE, "DeviceType", "u", Message::read_u32)? == 2
                {
                    require(!self::device(&c, path)?.real)?;
                }
            }
        }
        if matches!(action,WifiAction::Join(_) | WifiAction::RememberJoin(_)) {
            let key=match action{WifiAction::Join(k)|WifiAction::RememberJoin(k)=>k,_=>unreachable!()};
            let selected=fresh.candidate(key).ok_or_else(invalid)?;
            let ap=access_point(&c,selected.ap.path.clone())?;
            require(ap.token==selected.ap && ap.last_seen.is_some_and(|v|v>=0))?;
            if let Some(saved)=&selected.profile {
                require(profile(&c,saved.path.clone())?.as_ref()==Some(saved))?;
            } else {
                let permissions=c.permissions()?;
                // A trusted installed scope is revalidated immediately before
                // any new user-owned profile (including volatile profiles).
                if fresh.installed_user.is_some() && fresh.permissions.create_own {
                    require(installed_user(bus,policy)==fresh.installed_user && permissions.create_own)?;
                } else {
                    require(!matches!(action,WifiAction::RememberJoin(_)) && permissions.create)?;
                }
                require(permissions.control)?;
            }
        }
        require(bus.owner(NM)?.as_ref() == Some(&stamp.owner) && alive())?;
        bus.call_message(&message, CALL_LIMIT)
    };
    match action {
        WifiAction::Power(value) => {
            let mut reply = send(ROOT, PROPERTIES, "Set", &|m| {
                m.append_str(NM)?;
                m.append_str("WirelessEnabled")?;
                m.open(b'v', "b")?;
                m.append_bool(value)?;
                m.close()
            })?;
            complete(&mut reply)?;
            Ok(wait_for(bus, stamp, Duration::from_secs(3), alive, |c| {
                let actual = c.get(ROOT, NM, "WirelessEnabled", "b", Message::read_bool)?;
                Ok((actual == value).then_some(true))
            }))
        }
        WifiAction::Scan => {
            let before = fresh.last_scan.ok_or_else(invalid)?;
            let mut reply = send(device, WIRELESS, "RequestScan", &|m| {
                m.open(b'a', "{sv}")?;
                m.close()
            })?;
            complete(&mut reply)?;
            Ok(wait_for(bus, stamp, Duration::from_secs(8), alive, |c| {
                let actual = c.get(device, WIRELESS, "LastScan", "x", Message::read_i64)?;
                Ok((actual >= 0 && actual > before).then_some(true))
            }))
        }
        WifiAction::Disconnect => {
            let mut reply = send(device, DEVICE, "Disconnect", &|_| Ok(()))?;
            complete(&mut reply)?;
            Ok(wait_for(bus, stamp, Duration::from_secs(4), alive, |c| {
                let actual = c.get(device, DEVICE, "ActiveConnection", "o", |m| {
                    m.read_path(PATH_LIMIT)
                })?;
                let ap = c.get(device, WIRELESS, "ActiveAccessPoint", "o", |m| {
                    m.read_path(PATH_LIMIT)
                })?;
                if actual != "/" && actual != link.connection {
                    return Ok(Some(false));
                }
                Ok((actual == "/" && ap == "/").then_some(true))
            }))
        }
        WifiAction::Join(key) | WifiAction::RememberJoin(key) => {
            let remember=matches!(action,WifiAction::RememberJoin(_));
            let selected = fresh.candidate(key).ok_or_else(invalid)?;
            // Re-read exact AP identity and saved profile after the link and
            // before connection call. The SSID never acts as authority.
            let live = access_point(&c, selected.ap.path.clone())?;
            if live.token != selected.ap || !live.last_seen.is_some_and(|v| v >= 0) {
                return Ok(false);
            }
            let profile_unchanged = match &selected.profile {
                Some(saved) => profile(&c, saved.path.clone())?.as_ref() == Some(saved),
                None => true,
            };
            if !profile_unchanged || !alive() {
                return Ok(false);
            }
            let (target, created) = if let Some(saved) = &selected.profile {
                let mut reply = send(ROOT, NM, "ActivateConnection", &|m| {
                    m.append_path(&saved.path)?;
                    m.append_path(device)?;
                    m.append_path(&selected.ap.path)
                })?;
                let target = reply.read_path(PATH_LIMIT)?;
                complete(&mut reply)?;
                (target,None)
            } else {
                let mut reply = send(ROOT, NM, "AddAndActivateConnection2", &|m| {
                    let user=fresh.installed_user.as_deref().filter(|_|fresh.permissions.create_own);
                    add_connection(m, device, &selected.ap, secret,user,remember)
                })?;
                let new_profile = reply.read_path(PATH_LIMIT)?;
                require(profile_path(&new_profile))?;
                let target = reply.read_path(PATH_LIMIT)?;
                reply.skip("a{sv}")?;
                complete(&mut reply)?;
                (target,Some(new_profile))
            };
            require(target != "/" && active_path(&target))?;
            Ok(wait_for(bus, stamp, Duration::from_secs(12), alive, |c| {
                let actual = c.get(device, DEVICE, "ActiveConnection", "o", |m| {
                    m.read_path(PATH_LIMIT)
                })?;
                if actual != "/" && actual != target && actual != link.connection {
                    return Ok(Some(false));
                }
                let state = c.get(device, DEVICE, "State", "u", Message::read_u32)?;
                if state == 120 {
                    return Ok(Some(false));
                }
                if actual != target || state != 100 {
                    return Ok(None);
                }
                let actual_ap = c.get(device, WIRELESS, "ActiveAccessPoint", "o", |m| {
                    m.read_path(PATH_LIMIT)
                })?;
                let matched=actual_ap==selected.ap.path && access_point(c,actual_ap)?.token==selected.ap;
                if !matched{return Ok(Some(false));}
                if remember {
                    let path=created.as_ref().ok_or_else(invalid)?;
                    let user=fresh.installed_user.as_ref().ok_or_else(invalid)?;
                    let saved=profile(c,path.clone())?.ok_or_else(invalid)?;
                    let unsaved=c.get(path,PROFILE,"Unsaved","b",Message::read_bool)?;
                    return Ok(Some(!unsaved && compatible(&saved,&selected.ap)
                        // NetworkManager may omit the documented default TRUE.
                        && saved.autoconnect.unwrap_or(true)
                        && saved.permissions==[format!("user:{user}:")]));
                }
                Ok(Some(true))
            }))
        }
    }
}
pub(crate) fn apply(
    action: WifiAction,
    confirmed: bool,
    secret: Option<&Secret>,
    presented: &Reading,
    alive: &dyn Fn() -> bool,
    policy:Option<&crate::native_session::Policy>,
) -> bool {
    Bus::open()
        .and_then(|b| apply_on(&b, action, confirmed, secret, presented, alive,policy))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reading() -> Reading {
        let ap = ApToken {
            path: "/org/freedesktop/NetworkManager/AccessPoint/7".into(),
            key: NetworkKey(7),
            ssid: b"fixture".to_vec(),
            bssid: [2, 1, 2, 3, 4, 5],
            flags: 1,
            wpa: 0,
            rsn: 0x108,
            mode: 2,
            security: Security::Psk,
        };
        Reading {
            state: WifiSnapshot {
                enabled: Some(true),
                state: RadioState::Disconnected,
                current: None,
                networks: Some(vec![WifiNetwork {
                    key: ap.key,
                    label: "fixture".into(),
                    signal: Some(80),
                    security: WifiSecurity::Personal,
                    saved: false,
                    active: false,
                    joinable: true,
                }]),
                capabilities: WifiCapabilities {
                    power: true,
                    scan: true,
                    join: true,
                    disconnect: false,
                    remember: false,
                },
            },
            stamp: Some(Stamp {
                bus: "fixture-bus".into(),
                owner: ":1.8".into(),
            }),
            device: Some(DeviceToken {
                path: "/org/freedesktop/NetworkManager/Devices/2".into(),
                interface: "fixture".into(),
                udi: "fixture".into(),
            }),
            link: Some(Link {
                connection: "/".into(),
                ap: "/".into(),
                device_state: 30,
            }),
            candidates: vec![Candidate {
                ap,
                profile: None,
                joinable: true,
            }],
            last_scan: Some(15),
            permissions: Permissions {
                power: true,
                scan: true,
                control: true,
                create: true,
                create_own: false,
            },
            installed_user:None,
        }
    }
    #[test]
    fn security_rejects_unsupported_and_unknown() {
        assert!(matches!(security(0, 0, 0, 2), Security::Open));
        assert!(matches!(security(1, 0, 0x108, 2), Security::Psk));
        assert!(matches!(security(1, 0, 0x408, 2), Security::Sae));
        assert!(matches!(security(1, 0, 0x508, 2), Security::Transition));
        for (f, w, r, m) in [
            (1, 0, 0, 2),
            (1, 0x108, 0, 2),
            (1, 0, 0x208, 2),
            (1, 0, 0x908, 2),
            (1, 0, 0x2108, 2),
            (1, 0, 0x8000108, 2),
            (0, 0, 0, 1),
            (1, 0, 0x308, 2),
        ] {
            assert!(matches!(security(f, w, r, m), Security::Unsupported));
        }
    }
    #[test]
    fn protected_join_requires_valid_secret_and_verified_identity() {
        let old = reading();
        let action = WifiAction::Join(NetworkKey(7));
        let pass = Secret::new(b"fixture-password").unwrap();
        assert!(!permitted(action, false, None, &old, &old));
        assert!(permitted(action, false, Some(&pass), &old, &old));
        let short = Secret::new(b"short").unwrap();
        assert!(!permitted(action, false, Some(&short), &old, &old));
        for fresh in {
            let mut a = old.clone();
            a.stamp.as_mut().unwrap().owner = ":1.9".into();
            let mut b = old.clone();
            b.candidates[0].ap.bssid[1] = 9;
            let mut c = old.clone();
            c.device.as_mut().unwrap().udi = "new".into();
            let mut d = old.clone();
            d.candidates[0].ap.rsn = 0x408;
            let mut e = old.clone();
            e.link.as_mut().unwrap().connection =
                "/org/freedesktop/NetworkManager/ActiveConnection/1".into();
            [a, b, c, d, e]
        } {
            assert!(!permitted(action, true, Some(&pass), &old, &fresh));
        }
    }
    #[test]
    fn active_disruption_needs_confirmation_and_no_surplus_secret() {
        let mut old = reading();
        old.state.state = RadioState::Connected;
        old.state.current = Some(NetworkKey(6));
        old.state.capabilities.disconnect = true;
        old.link = Some(Link {
            connection: "/org/freedesktop/NetworkManager/ActiveConnection/8".into(),
            ap: "/org/freedesktop/NetworkManager/AccessPoint/6".into(),
            device_state: 100,
        });
        let pass = Secret::new(b"fixture-password").unwrap();
        assert!(!permitted(
            WifiAction::Join(NetworkKey(7)),
            false,
            Some(&pass),
            &old,
            &old
        ));
        assert!(permitted(
            WifiAction::Join(NetworkKey(7)),
            true,
            Some(&pass),
            &old,
            &old
        ));
        for action in [WifiAction::Power(false), WifiAction::Disconnect] {
            assert!(!permitted(action, false, None, &old, &old));
            assert!(permitted(action, true, None, &old, &old));
            assert!(!permitted(action, true, Some(&pass), &old, &old));
        }
        assert!(permitted(WifiAction::Scan, false, None, &old, &old));
        assert!(!permitted(WifiAction::Scan, true, Some(&pass), &old, &old));
    }
    #[test]
    fn saved_profile_matches_exact_type_and_identity() {
        let mut old = reading();
        let mut p = ProfileToken {
            path: "/org/freedesktop/NetworkManager/Settings/1".into(),
            uuid: "fixture-uuid".into(),
            ssid: old.candidates[0].ap.ssid.clone(),
            mode: None,
            hidden: false,
            bssid: None,
            key_mgmt: Some("wpa-psk".into()),
            permissions:Vec::new(),
            autoconnect:None,
        };
        assert!(compatible(&p, &old.candidates[0].ap));
        p.key_mgmt = Some("wpa-eap".into());
        assert!(!compatible(&p, &old.candidates[0].ap));
        p.key_mgmt = Some("wpa-psk".into());
        old.candidates[0].profile = Some(p);
        let action = WifiAction::Join(NetworkKey(7));
        let pass = Secret::new(b"fixture-password").unwrap();
        assert!(permitted(action, false, None, &old, &old));
        assert!(!permitted(action, false, Some(&pass), &old, &old));
        let mut changed = old.clone();
        changed.candidates[0].profile.as_mut().unwrap().uuid = "changed".into();
        assert!(!permitted(action, false, None, &old, &changed));
    }
    #[test]
    fn hidden_invalid_ssid_and_object_paths_are_not_authority() {
        for ssid in [
            &b""[..],
            &[255][..],
            &b"\n"[..],
            "abc\u{202e}xyz".as_bytes(),
        ] {
            assert!(!ssid_label(ssid).1);
        }
        assert!(ssid_label("Сеть".as_bytes()).1);
        assert!(ap_key("/org/freedesktop/NetworkManager/AccessPoint/1").is_some());
        for path in [
            "/",
            "/org/freedesktop/NetworkManager/AccessPoint/01",
            "/org/freedesktop/NetworkManager/AccessPoint/0",
            "/org/freedesktop/NetworkManager/AccessPoint/1/x",
            "/org/freedesktop/NetworkManager/Devices/1",
        ] {
            assert!(ap_key(path).is_none());
        }
        assert!(bssid("02:01:02:03:04:05").is_some());
        assert!(bssid("ff:ff:ff:ff:ff:ff").is_none());
    }
    #[test]
    fn remembered_join_requires_explicit_installed_own_scope_and_never_replaces_saved_profile(){
        let mut trusted=reading();
        trusted.installed_user=Some("fixture".into());
        trusted.permissions.create=false;
        trusted.permissions.create_own=true;
        trusted.state.capabilities.remember=true;
        let secret=Secret::new(b"fixture-password").unwrap();
        let remembered=WifiAction::RememberJoin(NetworkKey(7));
        assert!(!permitted(remembered,false,Some(&secret),&trusted,&trusted));
        assert!(permitted(remembered,true,Some(&secret),&trusted,&trusted));
        assert!(permitted(WifiAction::Join(NetworkKey(7)),false,Some(&secret),&trusted,&trusted));
        for changed in {
            let mut a=trusted.clone();a.installed_user=None;
            let mut b=trusted.clone();b.installed_user=Some("different".into());
            let mut c=trusted.clone();c.permissions.create_own=false;
            let mut d=trusted.clone();d.state.capabilities.remember=false;
            [a,b,c,d]
        } {assert!(!permitted(remembered,true,Some(&secret),&trusted,&changed));}
        assert!(!permitted(remembered,true,Some(&secret),&reading(),&reading()));
        let mut saved=trusted.clone();
        saved.candidates[0].profile=Some(ProfileToken{
            path:"/org/freedesktop/NetworkManager/Settings/7".into(),uuid:"fixture".into(),
            ssid:saved.candidates[0].ap.ssid.clone(),mode:None,hidden:false,bssid:None,
            key_mgmt:Some("wpa-psk".into()),permissions:vec!["user:fixture:".into()],autoconnect:Some(true)
        });
        assert!(!permitted(remembered,true,None,&saved,&saved));
        assert!(permitted(WifiAction::Join(NetworkKey(7)),false,None,&saved,&saved));
    }

    #[test]
    fn remembered_profile_serialization_isolated(){
        let (bus,_peer)=Bus::isolated().unwrap();
        let old=reading();let ap=&old.candidates[0].ap;
        let device=&old.device.as_ref().unwrap().path;
        let pass=Secret::new(b"fixture-password").unwrap();
        let mut m=bus.new_call(NM,ROOT,NM,"AddAndActivateConnection2").unwrap();
        assert!(add_connection(&mut m,device,ap,Some(&pass),None,true).is_err());
        for remember in [false,true]{
            let mut m=bus.new_call(NM,ROOT,NM,"AddAndActivateConnection2").unwrap();
            add_connection(&mut m,device,ap,Some(&pass),Some("fixture"),remember).unwrap();
            m.seal_for_test().unwrap();
            enter(&mut m,b'a',"{sa{sv}}").unwrap();
            let(mut scoped,mut auto,mut flags,mut pinned)=(false,false,false,false);
            while m.enter(b'e',"sa{sv}").unwrap(){
                let section=m.read_str(128).unwrap();
                properties(&mut m,|key,m|{
                    match(section.as_str(),key){
                        ("connection","permissions")=>{
                            variant(m,"as",|m|{
                                enter(m,b'a',"s")?;assert_eq!(m.read_str(128)?,"user:fixture:");
                                complete(m)?;m.exit()
                            })?;scoped=true;
                        }
                        ("connection","autoconnect")=>{assert_eq!(variant(m,"b",Message::read_bool)?,remember);auto=true;}
                        (WIRELESS_TYPE,"bssid")=>{assert_eq!(variant(m,"ay",|m|m.read_bytes(6))?,ap.bssid);pinned=true;}
                        (SECURITY_TYPE,"psk-flags")=>{assert_eq!(variant(m,"u",Message::read_u32)?,if remember{0}else{2});flags=true;}
                        _=>m.skip("v")?,
                    }Ok(())
                }).unwrap();complete(&mut m).unwrap();m.exit().unwrap();
            }
            m.exit().unwrap();
            assert!(scoped&&auto&&flags);assert_eq!(pinned,!remember);
            assert_eq!(m.read_path(PATH_LIMIT).unwrap(),*device);
            assert_eq!(m.read_path(PATH_LIMIT).unwrap(),ap.path);
            properties(&mut m,|key,m|{
                assert_eq!(key,"persist");
                assert_eq!(variant(m,"s",|m|m.read_str(64))?,if remember{"disk"}else{"volatile"});
                Ok(())
            }).unwrap();complete(&mut m).unwrap();
        }
    }

    #[test]
    fn native_volatile_profile_serialization_isolated() {
        let (bus, _peer) = Bus::isolated().unwrap();
        let old = reading();
        for kind in [
            Security::Open,
            Security::Psk,
            Security::Sae,
            Security::Transition,
        ] {
            let mut ap = old.candidates[0].ap.clone();
            ap.security = kind;
            let secret = Secret::new(b"fixture-password").unwrap();
            let supplied = kind.requires_secret().then_some(&secret);
            let device = &old.device.as_ref().unwrap().path;
            let mut m = bus
                .new_call(NM, ROOT, NM, "AddAndActivateConnection2")
                .unwrap();
            add_connection(&mut m, device, &ap, supplied,None,false).unwrap();
            m.seal_for_test().unwrap();
            enter(&mut m, b'a', "{sa{sv}}").unwrap();
            let (
                mut have_ssid,
                mut have_bssid,
                mut have_psk,
                mut have_flags,
                mut have_key_mgmt,
                mut have_autoconnect,
            ) = (false, false, false, false, false, false);
            while m.enter(b'e', "sa{sv}").unwrap() {
                let section = m.read_str(128).unwrap();
                properties(&mut m, |key, m| {
                    match (section.as_str(), key) {
                        ("connection", "autoconnect") => {
                            assert!(!variant(m, "b", Message::read_bool)?);
                            have_autoconnect = true;
                        }
                        ("connection", "id") => assert_eq!(
                            variant(m, "s", |m| m.read_str(128))?,
                            "Veyra temporary Wi-Fi"
                        ),
                        (WIRELESS_TYPE, "ssid") => {
                            assert_eq!(variant(m, "ay", |m| m.read_bytes(32))?, ap.ssid);
                            have_ssid = true;
                        }
                        (WIRELESS_TYPE, "bssid") => {
                            assert_eq!(variant(m, "ay", |m| m.read_bytes(6))?, ap.bssid);
                            have_bssid = true;
                        }
                        (SECURITY_TYPE, "psk") => {
                            assert_eq!(variant(m, "s", |m| m.read_str(128))?, "fixture-password");
                            have_psk = true;
                        }
                        (SECURITY_TYPE, "psk-flags") => {
                            assert_eq!(variant(m, "u", Message::read_u32)?, 2);
                            have_flags = true;
                        }
                        (SECURITY_TYPE, "key-mgmt") => {
                            assert_eq!(
                                Some(variant(m, "s", |m| m.read_str(32))?.as_str()),
                                kind.key_mgmt()
                            );
                            have_key_mgmt = true;
                        }
                        _ => m.skip("v")?,
                    };
                    Ok(())
                })
                .unwrap();
                complete(&mut m).unwrap();
                m.exit().unwrap();
            }
            m.exit().unwrap();
            assert!(have_ssid && have_bssid && have_autoconnect);
            assert_eq!(have_psk, kind.requires_secret());
            assert_eq!(have_flags, kind.requires_secret());
            assert_eq!(have_key_mgmt, kind.requires_secret());
            assert_eq!(m.read_path(PATH_LIMIT).unwrap(), *device);
            assert_eq!(m.read_path(PATH_LIMIT).unwrap(), ap.path);
            let mut volatile = false;
            properties(&mut m, |key, m| {
                if key == "persist" {
                    volatile = variant(m, "s", |m| m.read_str(64))? == "volatile";
                    Ok(())
                } else {
                    Err(invalid())
                }
            })
            .unwrap();
            assert!(volatile);
            complete(&mut m).unwrap();
        }
    }
    #[test]
    #[ignore = "explicit redacted local getter probe, no mutations"]
    fn live_read_only_redacted() {
        let r = read(None);
        eprintln!(
            "wifi state {:?}, enabled {:?}, cached rows {:?}, current present {}, capabilities {:?}",
            r.state.state,
            r.state.enabled,
            r.state.networks.as_ref().map(Vec::len),
            r.state.current.is_some(),
            r.state.capabilities
        );
    }
}
