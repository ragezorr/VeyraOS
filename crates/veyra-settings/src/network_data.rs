//! Real, read-only radio status for Settings. This is called only by its
//! background probe worker. Read NetworkManager's existing AP cache with
//! explicit --rescan no, and only BlueZ adapter power/connected-device
//! names. No scan, connect, disconnect, secret, changes or external requests.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    time::{Duration, Instant},
};

const NMCLI: &str = "/usr/bin/nmcli";
const BUSCTL: &str = "/usr/bin/busctl";
const NM: &str = "org.freedesktop.NetworkManager";
const BLUEZ: &str = "org.bluez";
const BUS_FLAGS: &[&str] = &[
    "--system",
    "--no-pager",
    "--full",
    "--auto-start=no",
    "--allow-interactive-authorization=no",
    "--timeout=1s",
];
const NM_GENERAL: &[&str] = &[
    "-w",
    "1",
    "-t",
    "-e",
    "yes",
    "-f",
    "RUNNING,WIFI-HW,WIFI",
    "general",
    "status",
];
const NM_DEVICES: &[&str] = &[
    "-w",
    "1",
    "-t",
    "-e",
    "yes",
    "-f",
    "TYPE,STATE",
    "device",
    "status",
];
const NM_CACHE: &[&str] = &[
    "-w",
    "1",
    "-t",
    "-e",
    "yes",
    "-f",
    "IN-USE,SSID,SIGNAL",
    "device",
    "wifi",
    "list",
    "--rescan",
    "no",
];
const MAX_CACHED_NETWORKS: usize = 16;
const MAX_DEVICE_PATHS: usize = 16;
const MAX_ADAPTERS: usize = 4;
const WIFI_BUDGET: Duration = Duration::from_millis(2_500);
const BLUETOOTH_BUDGET: Duration = Duration::from_millis(3_000);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WifiState {
    #[default]
    Unknown,
    ServiceUnavailable,
    NoAdapter,
    HardwareBlocked,
    Unavailable,
    Disabled,
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct WifiData {
    pub state: WifiState,
    /// Software radio setting if NetworkManager confirms it.
    pub enabled: Option<bool>,
    /// One unambiguous, actually active, non-hidden SSID from existing cache.
    pub connected_ssid: Option<String>,
    /// Some(empty) means an observed empty cache; None means unavailable
    /// or inapplicable. The list is not a scan nor a completeness claim.
    pub cached_networks: Option<Vec<CachedNetwork>>,
    pub cached_truncated: bool,
}

impl fmt::Debug for WifiData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WifiData")
            .field("state", &self.state)
            .field("enabled", &self.enabled)
            .field("has_connected_ssid", &self.connected_ssid.is_some())
            .field("cached_count", &self.cached_networks.as_ref().map(Vec::len))
            .field("cached_truncated", &self.cached_truncated)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CachedNetwork {
    pub ssid: String,
    pub active: bool,
    /// Observed NetworkManager signal 0–100, not a fabricated quality.
    pub signal: Option<u8>,
}

impl fmt::Debug for CachedNetwork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedNetwork")
            .field("active", &self.active)
            .field("signal", &self.signal)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BluetoothState {
    #[default]
    Unknown,
    ServiceUnavailable,
    NoAdapter,
    Off,
    On,
    Mixed,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct BluetoothData {
    pub state: BluetoothState,
    /// Known for all-on or all-off adapters; not a pretend default for mixed.
    pub enabled: Option<bool>,
    /// Connected names only, no address/identifier. Names can be unavailable
    /// for some confirmed connected devices (for example alias is a MAC).
    pub connected_devices: Option<Vec<String>>,
    pub connected_count: Option<usize>,
}

impl fmt::Debug for BluetoothData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BluetoothData")
            .field("state", &self.state)
            .field("enabled", &self.enabled)
            .field("connected_count", &self.connected_count)
            .field(
                "known_name_count",
                &self.connected_devices.as_ref().map(Vec::len),
            )
            .finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NetworkData {
    pub wifi: WifiData,
    pub bluetooth: BluetoothData,
}

/// Read the selected backend domain only; the worker decides scheduling and
/// does not need to query wireless devices while on an unrelated page.
pub(crate) fn read_wifi() -> WifiData {
    let start = Instant::now();
    wifi_with(|exe, args| read_local(exe, args, start, WIFI_BUDGET))
}

/// Bluetooth probe uses the same bounded local runner, but keeps a separate
/// total-stage budget across adapter and connected boolean/name queries.
pub(crate) fn read_bluetooth() -> BluetoothData {
    let start = Instant::now();
    bluetooth_with(|exe, args| read_local(exe, args, start, BLUETOOTH_BUDGET))
}

#[cfg(test)]
pub(crate) fn read() -> NetworkData {
    NetworkData {
        wifi: read_wifi(),
        bluetooth: read_bluetooth(),
    }
}

fn read_local(exe: &str, args: &[&str], start: Instant, budget: Duration) -> Option<String> {
    if start.elapsed() >= budget {
        return None;
    }
    // The shared runner has its own 1.5s process deadline, output cap,
    // fixed executables and environment; no stderr/raw replies are logged.
    let bytes = crate::hardware_data::read_command(exe, args).ok()?;
    String::from_utf8(bytes).ok()
}

type Run<'a> = dyn FnMut(&str, &[&str]) -> Option<String> + 'a;

fn bus(run: &mut Run<'_>, values: &[&str]) -> Option<String> {
    let mut args = BUS_FLAGS.to_vec();
    args.extend(values);
    run(BUSCTL, &args)
}

fn bus_bool(raw: &str) -> Option<bool> {
    match raw.trim() {
        "b true" => Some(true),
        "b false" => Some(false),
        _ => None,
    }
}

fn service_owned(run: &mut Run<'_>, name: &str) -> Option<bool> {
    bus(
        run,
        &[
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            "s",
            name,
        ],
    )
    .as_deref()
    .and_then(bus_bool)
}

/// NetworkManager terse mode escapes colons and backslashes. Reject a
/// malformed field rather than split or display an unintended value.
fn split_escaped(row: &str) -> Option<Vec<String>> {
    let mut fields = vec![String::new()];
    let mut chars = row.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next()? {
                quoted @ (':' | '\\') => fields.last_mut()?.push(quoted),
                _ => return None,
            },
            ':' => fields.push(String::new()),
            ch => fields.last_mut()?.push(ch),
        }
        if fields.len() > 4 {
            return None;
        }
    }
    Some(fields)
}

fn display_name(raw: &str, limit: usize) -> Option<String> {
    let clean = raw
        .chars()
        .filter(|ch| {
            !ch.is_control()
                && !matches!(
                    *ch,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .take(limit)
        .collect::<String>();
    (!clean.trim().is_empty() && clean != "--").then_some(clean)
}

fn signal(raw: &str) -> Option<u8> {
    raw.parse::<u8>().ok().filter(|value| *value <= 100)
}

#[derive(Default)]
struct WifiCache {
    networks: Vec<CachedNetwork>,
    active: Option<String>,
    truncated: bool,
}

fn parse_cache(raw: &str) -> Option<WifiCache> {
    let mut networks = BTreeMap::<String, CachedNetwork>::new();
    let mut active_names = BTreeSet::new();
    let mut hidden_active = false;
    for (index, row) in raw.lines().enumerate() {
        if index >= 256 {
            return None; // incomplete output cannot confirm the active SSID
        }
        if row.is_empty() {
            continue;
        }
        let values = split_escaped(row)?;
        let [marked, ssid, level] = values.as_slice() else {
            return None;
        };
        let active = match marked.as_str() {
            "*" => true,
            "" | " " => false,
            _ => return None,
        };
        let Some(name) = display_name(ssid, 32) else {
            hidden_active |= active;
            continue;
        };
        if active {
            active_names.insert(name.clone());
        }
        let observed = signal(level);
        let network = networks.entry(name.clone()).or_insert(CachedNetwork {
            ssid: name,
            active: false,
            signal: None,
        });
        network.active |= active;
        network.signal = network.signal.max(observed);
    }
    let active = if !hidden_active && active_names.len() == 1 {
        active_names.into_iter().next()
    } else {
        None
    };
    let mut networks = networks.into_values().collect::<Vec<_>>();
    networks.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    let truncated = networks.len() > MAX_CACHED_NETWORKS;
    networks.truncate(MAX_CACHED_NETWORKS);
    Some(WifiCache {
        networks,
        active,
        truncated,
    })
}

fn wifi_with(mut run: impl FnMut(&str, &[&str]) -> Option<String>) -> WifiData {
    let mut data = WifiData::default();
    match service_owned(&mut run, NM) {
        Some(true) => (),
        Some(false) => {
            data.state = WifiState::ServiceUnavailable;
            return data;
        }
        None => return data,
    }
    let Some(raw) = run(NMCLI, NM_GENERAL) else {
        return data;
    };
    let Some(values) = split_escaped(raw.trim()) else {
        return data;
    };
    let [running, hw, sw] = values.as_slice() else {
        return data;
    };
    if running == "not running" {
        data.state = WifiState::ServiceUnavailable;
        return data;
    }
    if running != "running" {
        return data;
    }
    data.enabled = match sw.as_str() {
        "enabled" => Some(true),
        "disabled" => Some(false),
        _ => None,
    };
    if hw == "missing" {
        data.state = WifiState::NoAdapter;
        data.enabled = None;
        return data;
    }
    if hw == "disabled" {
        data.state = WifiState::HardwareBlocked;
        return data;
    }
    if hw != "enabled" {
        return data;
    }
    let Some(devices) = run(NMCLI, NM_DEVICES) else {
        if data.enabled == Some(false) {
            data.state = WifiState::Disabled;
        }
        return data;
    };
    let mut adapters = 0;
    let mut connected = false;
    let mut connecting = false;
    let mut unavailable = false;
    let mut disconnected = false;
    for (index, row) in devices.lines().enumerate() {
        if index >= 128 {
            return data;
        }
        if row.is_empty() {
            continue;
        }
        let Some(values) = split_escaped(row) else {
            return data;
        };
        let [kind, state] = values.as_slice() else {
            return data;
        };
        if kind != "wifi" {
            continue;
        }
        adapters += 1;
        connected |= state == "connected" || state == "connected (externally)";
        connecting |= state == "connecting" || state.starts_with("connecting (");
        unavailable |= matches!(state.as_str(), "unavailable" | "unmanaged");
        disconnected |= matches!(state.as_str(), "disconnected" | "deactivating" | "failed");
    }
    if adapters == 0 {
        data.state = WifiState::NoAdapter;
        data.enabled = None;
        return data;
    }
    if data.enabled == Some(false) {
        data.state = WifiState::Disabled;
        return data;
    }
    if data.enabled != Some(true) {
        return data;
    }
    data.state = if connected {
        WifiState::Connected
    } else if connecting {
        WifiState::Connecting
    } else if disconnected {
        WifiState::Disconnected
    } else if unavailable {
        WifiState::Unavailable
    } else {
        WifiState::Unknown
    };
    if !matches!(
        data.state,
        WifiState::Connected | WifiState::Connecting | WifiState::Disconnected
    ) {
        return data;
    }
    // No address, access-point identity, profile, password, device/ifname,
    // IP, or scan request. Existing cache only, and not queried while off.
    if let Some(cache) = run(NMCLI, NM_CACHE).as_deref().and_then(parse_cache) {
        // The link may change between the small D-Bus queries. Do not expose
        // a stale active row under a contradicted disconnected summary.
        if !connected && cache.networks.iter().any(|network| network.active) {
            return data;
        }
        data.connected_ssid = if connected { cache.active } else { None };
        data.cached_networks = Some(cache.networks);
        data.cached_truncated = cache.truncated;
    }
    data
}

fn adapter_index(name: &str) -> Option<u16> {
    let digits = name.strip_prefix("hci")?;
    if digits.is_empty()
        || digits.len() > 5
        || (digits.len() > 1 && digits.starts_with('0'))
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok()
}

fn device_segment(segment: &str) -> bool {
    let Some(address) = segment.strip_prefix("dev_") else {
        return false;
    };
    let bytes = address.as_bytes();
    bytes.len() == 17
        && bytes.iter().copied().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                b == b'_'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

#[derive(Default)]
struct BluezTree {
    adapters: BTreeSet<u16>,
    // Ephemeral local D-Bus handles only. Never part of renderer snapshot,
    // formatted in Debug, logged, persisted or returned to a caller.
    devices: BTreeMap<u16, BTreeSet<String>>,
}

fn bluez_tree(raw: &str) -> Option<BluezTree> {
    let mut result = BluezTree::default();
    for (index, line) in raw.lines().enumerate() {
        if index >= 1024 {
            return None;
        }
        let path = line.trim();
        if path.is_empty() {
            continue;
        }
        // The service may have auxiliary paths. Only canonical direct
        // adapter/device objects are ever accepted as a getter target.
        if !path.starts_with('/') {
            return None;
        }
        let Some(tail) = path.strip_prefix("/org/bluez/") else {
            continue;
        };
        let mut parts = tail.split('/');
        let Some(index) = parts.next().and_then(adapter_index) else {
            continue;
        };
        match (parts.next(), parts.next()) {
            (None, None) => {
                result.adapters.insert(index);
            }
            (Some(device), None) if device_segment(device) => {
                result
                    .devices
                    .entry(index)
                    .or_default()
                    .insert(path.to_owned());
            }
            _ => (),
        }
    }
    Some(result)
}

fn property(run: &mut Run<'_>, path: &str, interface: &str, name: &str) -> Option<String> {
    bus(run, &["get-property", BLUEZ, path, interface, name])
}

/// Decode one busctl display string. Accept C escapes emitted by busctl,
/// not a shell argument parser, and fail closed on malformed quoting.
fn bus_string(raw: &str) -> Option<String> {
    let quoted = raw.trim().strip_prefix("s \"")?;
    let mut bytes = quoted.as_bytes().iter().copied().peekable();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => {
                return bytes
                    .all(|b| b.is_ascii_whitespace())
                    .then(|| String::from_utf8(decoded).ok())
                    .flatten();
            }
            b'\\' => match bytes.next()? {
                b'\\' => decoded.push(b'\\'),
                b'"' => decoded.push(b'"'),
                b'n' => decoded.push(b'\n'),
                b'r' => decoded.push(b'\r'),
                b't' => decoded.push(b'\t'),
                b'b' => decoded.push(8),
                b'f' => decoded.push(12),
                b'v' => decoded.push(11),
                b'a' => decoded.push(7),
                b'x' => {
                    let hex = |b| {
                        char::from(b)
                            .to_digit(16)
                            .and_then(|n| u8::try_from(n).ok())
                    };
                    decoded.push(hex(bytes.next()?)? * 16 + hex(bytes.next()?)?);
                }
                digit @ b'0'..=b'7' => {
                    let mut value = u16::from(digit - b'0');
                    for _ in 0..2 {
                        let Some(next @ b'0'..=b'7') = bytes.peek().copied() else {
                            break;
                        };
                        bytes.next();
                        value = value * 8 + u16::from(next - b'0');
                    }
                    decoded.push(u8::try_from(value).ok()?);
                }
                _ => return None,
            },
            byte => decoded.push(byte),
        }
    }
    None
}

fn has_address(raw: &str) -> bool {
    let trimmed = raw.trim().as_bytes();
    // Alias can be the address when a device has no actual remote name.
    // Never display a MAC suffix or formatted device object as a name.
    (trimmed.len() == 12 && trimmed.iter().all(u8::is_ascii_hexdigit))
        || trimmed.windows(17).any(|window| {
            let sep = window[2];
            matches!(sep, b':' | b'-' | b'_')
                && window.iter().copied().enumerate().all(|(i, byte)| {
                    if i % 3 == 2 {
                        byte == sep
                    } else {
                        byte.is_ascii_hexdigit()
                    }
                })
        })
}

fn bluetooth_name(raw: &str) -> Option<String> {
    let value = bus_string(raw)?;
    let display = display_name(&value, 64)?;
    (!has_address(&value) && !has_address(&display)).then_some(display)
}

fn bluetooth_with(mut run: impl FnMut(&str, &[&str]) -> Option<String>) -> BluetoothData {
    let mut data = BluetoothData::default();
    match service_owned(&mut run, BLUEZ) {
        Some(true) => (),
        Some(false) => {
            data.state = BluetoothState::ServiceUnavailable;
            return data;
        }
        None => return data,
    }
    let Some(tree) = bus(&mut run, &["--list", "tree", BLUEZ])
        .as_deref()
        .and_then(bluez_tree)
    else {
        return data;
    };
    if tree.adapters.is_empty() {
        data.state = BluetoothState::NoAdapter;
        return data;
    }
    if tree.adapters.len() > MAX_ADAPTERS {
        return data;
    }
    let mut powered = BTreeSet::new();
    for index in &tree.adapters {
        let path = format!("/org/bluez/hci{index}");
        match property(&mut run, &path, "org.bluez.Adapter1", "Powered")
            .as_deref()
            .and_then(bus_bool)
        {
            Some(true) => {
                powered.insert(*index);
            }
            Some(false) => (),
            None => return data,
        }
    }
    if powered.is_empty() {
        data.state = BluetoothState::Off;
        data.enabled = Some(false);
        data.connected_count = Some(0);
        data.connected_devices = Some(Vec::new());
        return data;
    }
    if powered.len() == tree.adapters.len() {
        data.state = BluetoothState::On;
        data.enabled = Some(true);
    } else {
        data.state = BluetoothState::Mixed;
    }
    let candidates = powered
        .iter()
        .filter_map(|adapter| tree.devices.get(adapter))
        .flatten()
        .collect::<Vec<_>>();
    if candidates.len() > MAX_DEVICE_PATHS {
        return data; // no partial or fabricated connected-device count
    }
    let mut connected = Vec::new();
    for path in candidates {
        match property(&mut run, path, "org.bluez.Device1", "Connected")
            .as_deref()
            .and_then(bus_bool)
        {
            Some(true) => connected.push(path),
            Some(false) => (), // never read the name of a non-connected device
            None => return data,
        }
    }
    data.connected_count = Some(connected.len());
    let mut names = Vec::new();
    for path in connected {
        let name = property(&mut run, path, "org.bluez.Device1", "Alias")
            .as_deref()
            .and_then(bluetooth_name)
            .or_else(|| {
                property(&mut run, path, "org.bluez.Device1", "Name")
                    .as_deref()
                    .and_then(bluetooth_name)
            });
        if let Some(name) = name {
            names.push(name);
        }
    }
    names.sort();
    data.connected_devices = Some(names);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner_args(service: &str) -> Vec<&str> {
        let mut args = BUS_FLAGS.to_vec();
        args.extend([
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            "s",
            service,
        ]);
        args
    }

    fn tree_args() -> Vec<&'static str> {
        let mut args = BUS_FLAGS.to_vec();
        args.extend(["--list", "tree", BLUEZ]);
        args
    }

    fn property_args<'a>(path: &'a str, interface: &'a str, name: &'a str) -> Vec<&'a str> {
        let mut args = BUS_FLAGS.to_vec();
        args.extend(["get-property", BLUEZ, path, interface, name]);
        args
    }

    fn wifi_fixture(
        general: &str,
        devices: Option<&str>,
        cache: Option<&str>,
    ) -> (WifiData, usize) {
        let mut calls = 0;
        let value = wifi_with(|exe, args| {
            calls += 1;
            match calls {
                1 => {
                    assert_eq!(exe, BUSCTL);
                    assert_eq!(args, owner_args(NM));
                    Some("b true".into())
                }
                2 => {
                    assert_eq!(exe, NMCLI);
                    assert_eq!(args, NM_GENERAL);
                    Some(general.into())
                }
                3 => {
                    assert_eq!(exe, NMCLI);
                    assert_eq!(args, NM_DEVICES);
                    devices.map(str::to_owned)
                }
                4 => {
                    assert_eq!(exe, NMCLI);
                    assert_eq!(args, NM_CACHE);
                    assert!(args.ends_with(&["--rescan", "no"]));
                    cache.map(str::to_owned)
                }
                _ => panic!("unexpected call #{calls}"),
            }
        });
        (value, calls)
    }

    #[test]
    fn actual_connected_ssid_cached_rows_and_real_signal_without_scan_or_secrets() {
        let (data, calls) = wifi_fixture(
            "running:enabled:enabled\n",
            Some("ethernet:connected\nwifi:connected\n"),
            Some(
                "*:My\\: WiFi\\\\home:57\n:another:95\n:My\\: WiFi\\\\home:88\n:unknown:101\n:--:99\n",
            ),
        );
        assert_eq!(calls, 4);
        assert_eq!(data.state, WifiState::Connected);
        assert_eq!(data.enabled, Some(true));
        assert_eq!(data.connected_ssid.as_deref(), Some("My: WiFi\\home"));
        let cached = data.cached_networks.as_ref().unwrap();
        assert_eq!(cached.len(), 3);
        assert_eq!(cached[0].ssid, "My: WiFi\\home");
        assert!(cached[0].active);
        assert_eq!(cached[0].signal, Some(88));
        assert_eq!(cached[1].ssid, "another");
        assert_eq!(cached[1].signal, Some(95));
        assert_eq!(cached[2].signal, None);
        assert!(!format!("{data:?}").contains("home"));
        assert!(!format!("{cached:?}").contains("another"));
    }

    #[test]
    fn wifi_status_distinguishes_service_missing_adapter_radio_and_link() {
        for reply in ["b false", "nonsense"] {
            let mut calls = 0;
            let data = wifi_with(|exe, args| {
                calls += 1;
                assert_eq!(exe, BUSCTL);
                assert_eq!(args, owner_args(NM));
                Some(reply.into())
            });
            assert_eq!(calls, 1);
            assert_eq!(
                data.state,
                if reply == "b false" {
                    WifiState::ServiceUnavailable
                } else {
                    WifiState::Unknown
                }
            );
            assert_eq!(data.enabled, None);
        }
        for (general, devices, expected, enabled, calls) in [
            (
                "not running:unknown:unknown",
                None,
                WifiState::ServiceUnavailable,
                None,
                2,
            ),
            (
                "running:missing:disabled",
                None,
                WifiState::NoAdapter,
                None,
                2,
            ),
            (
                "running:disabled:enabled",
                None,
                WifiState::HardwareBlocked,
                Some(true),
                2,
            ),
            (
                "running:enabled:disabled",
                Some("wifi:unavailable"),
                WifiState::Disabled,
                Some(false),
                3,
            ),
            (
                "running:enabled:enabled",
                Some("ethernet:connected"),
                WifiState::NoAdapter,
                None,
                3,
            ),
            (
                "running:enabled:enabled",
                Some("wifi:unavailable"),
                WifiState::Unavailable,
                Some(true),
                3,
            ),
            (
                "running:enabled:enabled",
                Some("wifi:unmanaged"),
                WifiState::Unavailable,
                Some(true),
                3,
            ),
            (
                "running:enabled:enabled",
                Some("wifi:connecting (configuring)"),
                WifiState::Connecting,
                Some(true),
                4,
            ),
            (
                "running:enabled:enabled",
                Some("wifi:disconnected"),
                WifiState::Disconnected,
                Some(true),
                4,
            ),
        ] {
            let (data, observed_calls) = wifi_fixture(general, devices, None);
            assert_eq!(data.state, expected);
            assert_eq!(data.enabled, enabled);
            assert_eq!(observed_calls, calls);
            assert!(data.cached_networks.is_none());
        }
    }

    #[test]
    fn cache_unknown_empty_ambiguous_and_stale_are_distinct() {
        let general = "running:enabled:enabled";
        let empty = wifi_fixture(general, Some("wifi:disconnected"), Some("")).0;
        assert_eq!(empty.cached_networks, Some(vec![]));
        assert_eq!(empty.connected_ssid, None);
        let hidden = wifi_fixture(general, Some("wifi:connected"), Some("*:--:88\n:known:70")).0;
        assert_eq!(hidden.state, WifiState::Connected);
        assert_eq!(hidden.connected_ssid, None);
        assert_eq!(hidden.cached_networks.as_ref().unwrap().len(), 1);
        let ambiguous = wifi_fixture(
            general,
            Some("wifi:connected\nwifi:connected"),
            Some("*:one:88\n*:two:90"),
        )
        .0;
        assert_eq!(ambiguous.connected_ssid, None);
        assert_eq!(
            ambiguous
                .cached_networks
                .as_ref()
                .unwrap()
                .iter()
                .filter(|row| row.active)
                .count(),
            2
        );
        let stale = wifi_fixture(general, Some("wifi:disconnected"), Some("*:previous:70")).0;
        assert_eq!(stale.state, WifiState::Disconnected);
        assert_eq!(stale.cached_networks, None);
        let unavailable = wifi_fixture(general, Some("wifi:connected"), None).0;
        assert_eq!(unavailable.state, WifiState::Connected);
        assert_eq!(unavailable.connected_ssid, None);
        assert_eq!(unavailable.cached_networks, None);
    }

    #[test]
    fn named_cache_is_bounded_and_active_kept_even_if_weak() {
        let mut rows = (0..25)
            .map(|i| format!(":fixture{i}:{}", 100 - i))
            .collect::<Vec<_>>();
        rows.push("*:active-weak:1".into());
        let parsed = parse_cache(&rows.join("\n")).unwrap();
        assert_eq!(parsed.networks.len(), MAX_CACHED_NETWORKS);
        assert_eq!(parsed.active.as_deref(), Some("active-weak"));
        assert_eq!(parsed.networks[0].ssid, "active-weak");
        assert!(parsed.truncated);
        assert!(parse_cache(&":name:12\n".repeat(257)).is_none());
        assert!(parse_cache("oops").is_none());
        assert!(parse_cache("?:ssid:50").is_none());
        assert!(split_escaped("name\\q").is_none());
        assert!(split_escaped("name\\").is_none());
        assert_eq!(display_name("A\u{202e}B\nC", 3).as_deref(), Some("ABC"));
    }

    #[test]
    fn bluetooth_service_missing_no_adapter_and_off_are_explicit() {
        let mut calls = 0;
        let missing = bluetooth_with(|exe, args| {
            calls += 1;
            assert_eq!(exe, BUSCTL);
            assert_eq!(args, owner_args(BLUEZ));
            Some("b false".into())
        });
        assert_eq!(missing.state, BluetoothState::ServiceUnavailable);
        assert_eq!(missing.connected_count, None);
        assert_eq!(calls, 1);
        let mut calls = 0;
        let no_adapter = bluetooth_with(|exe, args| {
            calls += 1;
            assert_eq!(exe, BUSCTL);
            if calls == 1 {
                assert_eq!(args, owner_args(BLUEZ));
                Some("b true".into())
            } else {
                assert_eq!(args, tree_args());
                Some("/\n/org\n/org/bluez\n".into())
            }
        });
        assert_eq!(calls, 2);
        assert_eq!(no_adapter.state, BluetoothState::NoAdapter);
        assert_eq!(no_adapter.enabled, None);
        let mut calls = 0;
        let off = bluetooth_with(|exe, args| {
            calls += 1;
            assert_eq!(exe, BUSCTL);
            match calls {
                1 => {
                    assert_eq!(args, owner_args(BLUEZ));
                    Some("b true".into())
                }
                2 => {
                    assert_eq!(args, tree_args());
                    Some("/org/bluez/hci0\n/org/bluez/hci0/dev_0A_01_02_03_04_05\n".into())
                }
                3 => {
                    assert_eq!(
                        args,
                        property_args("/org/bluez/hci0", "org.bluez.Adapter1", "Powered")
                    );
                    Some("b false".into())
                }
                _ => panic!("off adapter must not query devices"),
            }
        });
        assert_eq!(off.state, BluetoothState::Off);
        assert_eq!(off.enabled, Some(false));
        assert_eq!(off.connected_count, Some(0));
        assert_eq!(off.connected_devices, Some(vec![]));
    }

    #[test]
    fn bluetooth_queries_names_only_for_connected_devices_and_discards_addresses() {
        const A: &str = "/org/bluez/hci0/dev_0A_01_02_03_04_05";
        const B: &str = "/org/bluez/hci0/dev_0B_01_02_03_04_05";
        const C: &str = "/org/bluez/hci0/dev_0C_01_02_03_04_05";
        const D: &str = "/org/bluez/hci1/dev_0D_01_02_03_04_05";
        let mut calls = 0;
        let data = bluetooth_with(|exe, args| {
            calls += 1;
            assert_eq!(exe, BUSCTL);
            match calls {
                1 => {
                    assert_eq!(args, owner_args(BLUEZ));
                    Some("b true".into())
                }
                2 => {
                    assert_eq!(args, tree_args());
                    Some(format!(
                        "/org/bluez/hci0\n{A}\n{B}\n{C}\n{C}/service001\n/org/bluez/hci1\n{D}\n"
                    ))
                }
                3 | 4 => {
                    let path = if calls == 3 {
                        "/org/bluez/hci0"
                    } else {
                        "/org/bluez/hci1"
                    };
                    assert_eq!(args, property_args(path, "org.bluez.Adapter1", "Powered"));
                    Some(if calls == 3 { "b true" } else { "b false" }.into())
                }
                5..=7 => {
                    assert_eq!(
                        args,
                        property_args([A, B, C][calls - 5], "org.bluez.Device1", "Connected")
                    );
                    Some(if calls == 6 { "b false" } else { "b true" }.into())
                }
                8 => {
                    assert_eq!(args, property_args(A, "org.bluez.Device1", "Alias"));
                    Some("s \"My \\\"Headphones\\\"\"".into())
                }
                9 => {
                    assert_eq!(args, property_args(C, "org.bluez.Device1", "Alias"));
                    Some("s \"00:11:22:33:44:55\"".into())
                }
                10 => {
                    assert_eq!(args, property_args(C, "org.bluez.Device1", "Name"));
                    Some("s \"00_11_22_33_44_55\"".into())
                }
                _ => panic!("unexpected call #{calls}"),
            }
        });
        assert_eq!(calls, 10);
        assert_eq!(data.state, BluetoothState::Mixed);
        assert_eq!(data.enabled, None);
        assert_eq!(data.connected_count, Some(2));
        assert_eq!(
            data.connected_devices,
            Some(vec!["My \"Headphones\"".into()])
        );
        let debug = format!("{data:?}");
        assert!(!debug.contains("Headphones"));
        assert!(!debug.contains("00:11"));
        assert!(!debug.contains("dev_"));
    }

    #[test]
    fn bluetooth_does_not_claim_count_on_failed_or_excessive_device_probe() {
        let mut calls = 0;
        let failed = bluetooth_with(|_, args| {
            calls += 1;
            match calls {
                1 => Some("b true".into()),
                2 => Some("/org/bluez/hci0\n/org/bluez/hci0/dev_0A_01_02_03_04_05".into()),
                3 => Some("b true".into()),
                4 => {
                    assert_eq!(args.last(), Some(&"Connected"));
                    None
                }
                _ => panic!("must not read name after failed state"),
            }
        });
        assert_eq!(failed.state, BluetoothState::On);
        assert_eq!(failed.enabled, Some(true));
        assert_eq!(failed.connected_count, None);
        assert_eq!(failed.connected_devices, None);

        let mut calls = 0;
        let bounded = bluetooth_with(|_, _| {
            calls += 1;
            match calls {
                1 => Some("b true".into()),
                2 => {
                    let mut paths = vec!["/org/bluez/hci0".to_owned()];
                    paths.extend(
                        (0..=MAX_DEVICE_PATHS)
                            .map(|n| format!("/org/bluez/hci0/dev_00_11_22_33_44_{n:02X}")),
                    );
                    Some(paths.join("\n"))
                }
                3 => Some("b true".into()),
                _ => panic!("too many paths must not probe devices"),
            }
        });
        assert_eq!(calls, 3);
        assert_eq!(bounded.state, BluetoothState::On);
        assert_eq!(bounded.connected_count, None);
    }

    #[test]
    fn strict_bluetooth_path_and_string_parsing() {
        for invalid in [
            "hci",
            "hci00",
            "hci-1",
            "hci65536",
            "hci1/evil",
            "hci１",
            "hci0\n",
        ] {
            assert!(adapter_index(invalid).is_none());
        }
        assert!(device_segment("dev_00_Aa_22_33_44_FF"));
        assert!(!device_segment("dev_00_Aa_22_33_44_FG"));
        assert!(!device_segment("dev_00_Aa_22_33_44_FF/service"));
        assert!(bluez_tree("garbage").is_none());
        assert_eq!(
            bus_string("s \"\\x41\\101\\\\B\"\n").as_deref(),
            Some("AA\\B")
        );
        assert!(bus_string("s \"missing close").is_none());
        assert!(bus_string("s \"ok\" extra").is_none());
        assert!(bus_string("v s \"wrong signature\"").is_none());
        assert!(bluetooth_name("s \"device 00:11:22:33:44:55\"").is_none());
        assert!(bluetooth_name("s \"001122334455\"").is_none());
        assert_eq!(
            bluetooth_name("s \"Наушники\"").as_deref(),
            Some("Наушники")
        );
    }

    #[test]
    #[ignore = "Explicit read-only local status probe; no SSID, address or device names printed"]
    fn live_readonly_redacted() {
        // The formatter is intentionally redacted; no raw command data,
        // wireless names, device names or BlueZ object handles are printed.
        let actual = read();
        println!("{actual:?}");
    }
}
