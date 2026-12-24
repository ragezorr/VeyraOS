//! Narrow NetworkManager/BlueZ radio controls. These functions belong to the
//! background Control Center worker, never the compositor's render loop.
//! Mutations require the caller's explicit live-control gate and UI action.
use crate::service_command;
use std::{fmt, fs, io};

const NMCLI: &str = "/usr/bin/nmcli";
const BUSCTL: &str = "/usr/bin/busctl";
const NM_STATUS: &[&str] = &[
    "-w",
    "1",
    "-t",
    "-f",
    "RUNNING,WIFI-HW,WIFI",
    "general",
    "status",
];
const BUS_FLAGS: &[&str] = &[
    "--system",
    "--no-pager",
    "--auto-start=no",
    "--allow-interactive-authorization=no",
    "--timeout=1s",
];
const DBUS_PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RadioError {
    Unavailable,
    Rejected,
    TimedOut,
    Unconfirmed,
}

impl fmt::Display for RadioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "radio unavailable",
            Self::Rejected => "radio service rejected the change",
            Self::TimedOut => "radio service timed out",
            Self::Unconfirmed => "radio change was not confirmed",
        })
    }
}

impl From<io::Error> for RadioError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Unavailable,
            io::ErrorKind::TimedOut => Self::TimedOut,
            _ => Self::Rejected,
        }
    }
}

fn parse_wifi(s: &str) -> Option<bool> {
    // The global software state is meaningful only when NM is running and
    // can see unblocked Wi-Fi hardware. Never guess a state from a fallback.
    match s.trim() {
        "running:enabled:enabled" => Some(true),
        "running:enabled:disabled" => Some(false),
        _ => None,
    }
}

fn parse_powered(s: &str) -> Option<bool> {
    let mut tokens = s.split_ascii_whitespace();
    match (tokens.next(), tokens.next(), tokens.next(), tokens.next()) {
        (Some("v"), Some("b"), Some("true"), None) => Some(true),
        (Some("v"), Some("b"), Some("false"), None) => Some(false),
        _ => None,
    }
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

fn unique_adapter(indices: impl Iterator<Item = u16>) -> Option<u16> {
    let mut indices = indices;
    let first = indices.next()?;
    indices.next().is_none().then_some(first)
}

fn bluetooth_adapter() -> Option<u16> {
    // Only kernel controller names are read. Do not enumerate addresses,
    // devices, pairing keys or discovery data from BlueZ's object tree.
    let entries = fs::read_dir("/sys/class/bluetooth").ok()?;
    let mut indices = Vec::new();
    for (i, entry) in entries.enumerate() {
        // Fail closed on incomplete enumeration rather than choosing a
        // controller arbitrarily, even if one valid name has appeared.
        if i >= 64 {
            return None;
        }
        let name = entry.ok()?.file_name();
        if let Some(index) = name.to_str().and_then(adapter_index) {
            indices.push(index);
        }
    }
    unique_adapter(indices.into_iter())
}

fn bus_call(
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
    service: &str,
    path: &str,
    method: &str,
    signature: &str,
    values: &[&str],
) -> Result<String, RadioError> {
    let mut args = BUS_FLAGS.to_vec();
    args.extend(["call", service, path, DBUS_PROPERTIES, method, signature]);
    args.extend_from_slice(values);
    run(BUSCTL, &args).map_err(RadioError::from)
}

fn read_wifi(
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
) -> Result<bool, RadioError> {
    parse_wifi(&run(NMCLI, NM_STATUS)?).ok_or(RadioError::Unavailable)
}

fn read_bluetooth(
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
    path: &str,
) -> Result<bool, RadioError> {
    parse_powered(&bus_call(
        run,
        BLUEZ,
        path,
        "Get",
        "ss",
        &[ADAPTER, "Powered"],
    )?)
    .ok_or(RadioError::Unavailable)
}

/// (Wi-Fi software radio enabled, unique Bluetooth controller powered).
/// The independent Wi-Fi menu continues to show actual link/connection state.
pub(crate) fn read() -> (Option<bool>, Option<bool>) {
    let mut run = service_command::run;
    let wifi = read_wifi(&mut run).ok();
    let bluetooth = bluetooth_adapter()
        .and_then(|index| read_bluetooth(&mut run, &format!("/org/bluez/hci{index}")).ok());
    (wifi, bluetooth)
}

fn set_wifi_with(
    enabled: bool,
    mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
) -> Result<(), RadioError> {
    if read_wifi(&mut run)? == enabled {
        return Ok(());
    }
    let value = if enabled { "true" } else { "false" };
    // Equivalent to nmcli radio wifi on/off, but the flags on this method
    // call prevent service activation or interaction with an auth agent.
    bus_call(
        &mut run,
        NM,
        NM_PATH,
        "Set",
        "ssv",
        &[NM, "WirelessEnabled", "b", value],
    )?;
    confirmed(read_wifi(&mut run), enabled)
}

fn set_bluetooth_with(
    powered: bool,
    index: Option<u16>,
    mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
) -> Result<(), RadioError> {
    let index = index.ok_or(RadioError::Unavailable)?;
    let path = format!("/org/bluez/hci{index}");
    if read_bluetooth(&mut run, &path)? == powered {
        return Ok(());
    }
    let value = if powered { "true" } else { "false" };
    bus_call(
        &mut run,
        BLUEZ,
        &path,
        "Set",
        "ssv",
        &[ADAPTER, "Powered", "b", value],
    )?;
    confirmed(read_bluetooth(&mut run, &path), powered)
}

fn confirmed(observed: Result<bool, RadioError>, wanted: bool) -> Result<(), RadioError> {
    match observed {
        Ok(actual) if actual == wanted => Ok(()),
        Err(RadioError::TimedOut) => Err(RadioError::TimedOut),
        _ => Err(RadioError::Unconfirmed),
    }
}

pub(crate) fn set_wifi(enabled: bool) -> Result<(), RadioError> {
    set_wifi_with(enabled, service_command::run)
}

pub(crate) fn set_bluetooth(powered: bool) -> Result<(), RadioError> {
    set_bluetooth_with(powered, bluetooth_adapter(), service_command::run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_requires_running_nm_and_present_unblocked_hardware() {
        assert_eq!(parse_wifi("running:enabled:enabled\n"), Some(true));
        assert_eq!(parse_wifi("running:enabled:disabled\n"), Some(false));
        for bad in [
            "running:disabled:disabled",
            "running:missing:enabled",
            "not running:enabled:disabled",
            "running:enabled:enabled\nadditional output",
            "running:enabled:unknown",
            "",
        ] {
            assert_eq!(parse_wifi(bad), None);
        }
    }

    #[test]
    fn powered_is_a_single_dbus_variant_boolean_and_indices_are_canonical() {
        assert_eq!(parse_powered("v b true\n"), Some(true));
        assert_eq!(parse_powered("v b false\n"), Some(false));
        for bad in ["b true", "v b 1", "v s false", "v b false true"] {
            assert_eq!(parse_powered(bad), None);
        }
        assert_eq!(adapter_index("hci0"), Some(0));
        assert_eq!(adapter_index("hci123"), Some(123));
        for bad in [
            "hci", "hci01", "hci1:1", "hci/1", "hci99999", "hci１", "wlan0",
        ] {
            assert_eq!(adapter_index(bad), None);
        }
        assert_eq!(unique_adapter([].into_iter()), None);
        assert_eq!(unique_adapter([123].into_iter()), Some(123));
        assert_eq!(unique_adapter([1, 0].into_iter()), None);
    }

    #[test]
    fn wifi_mutation_is_guarded_and_requires_actual_readback() {
        for (after, outcome) in [
            ("running:enabled:disabled", Ok(())),
            ("running:enabled:enabled", Err(RadioError::Unconfirmed)),
            ("running:disabled:disabled", Err(RadioError::Unconfirmed)),
        ] {
            let mut calls = 0;
            let result = set_wifi_with(false, |cmd, args| {
                calls += 1;
                match calls {
                    1 | 3 => {
                        assert_eq!(cmd, NMCLI);
                        assert_eq!(args, NM_STATUS);
                        Ok(if calls == 1 {
                            "running:enabled:enabled"
                        } else {
                            after
                        }
                        .into())
                    }
                    2 => {
                        assert_eq!(cmd, BUSCTL);
                        let mut expected = BUS_FLAGS.to_vec();
                        expected.extend([
                            "call",
                            NM,
                            NM_PATH,
                            DBUS_PROPERTIES,
                            "Set",
                            "ssv",
                            NM,
                            "WirelessEnabled",
                            "b",
                            "false",
                        ]);
                        assert_eq!(args, expected);
                        Ok(String::new())
                    }
                    _ => panic!("unbounded or repeated mutation"),
                }
            });
            assert_eq!(calls, 3);
            assert_eq!(result, outcome);
        }
    }

    #[test]
    fn wifi_unavailable_and_dbus_denial_timeout_do_not_retry_or_fake_success() {
        assert_eq!(
            set_wifi_with(true, |cmd, _| {
                assert_eq!(cmd, NMCLI);
                Ok("running:missing:disabled".into())
            }),
            Err(RadioError::Unavailable),
        );
        for (kind, outcome) in [
            (io::ErrorKind::PermissionDenied, RadioError::Rejected),
            (io::ErrorKind::TimedOut, RadioError::TimedOut),
        ] {
            let mut calls = 0;
            assert_eq!(
                set_wifi_with(true, |cmd, _| {
                    calls += 1;
                    match cmd {
                        NMCLI => Ok("running:enabled:disabled".into()),
                        BUSCTL => Err(io::Error::from(kind)),
                        _ => panic!("invalid executable"),
                    }
                }),
                Err(outcome),
            );
            assert_eq!(calls, 2);
        }
        assert_eq!(
            set_wifi_with(true, |cmd, _| {
                assert_eq!(cmd, NMCLI);
                Ok("running:enabled:enabled".into())
            }),
            Ok(())
        );
    }

    #[test]
    fn bluetooth_stays_on_the_verified_controller_and_never_starts_service() {
        assert_eq!(
            set_bluetooth_with(true, None, |_, _| panic!("ambiguous controller")),
            Err(RadioError::Unavailable),
        );
        let mut calls = 0;
        let result = set_bluetooth_with(true, Some(9), |cmd, args| {
            calls += 1;
            assert_eq!(cmd, BUSCTL);
            let mut expected = BUS_FLAGS.to_vec();
            expected.extend(["call", BLUEZ, "/org/bluez/hci9", DBUS_PROPERTIES]);
            match calls {
                1 | 3 => {
                    expected.extend(["Get", "ss", ADAPTER, "Powered"]);
                    assert_eq!(args, expected);
                    Ok(if calls == 1 { "v b false" } else { "v b true" }.into())
                }
                2 => {
                    expected.extend(["Set", "ssv", ADAPTER, "Powered", "b", "true"]);
                    assert_eq!(args, expected);
                    Ok(String::new())
                }
                _ => panic!("repeated request"),
            }
        });
        assert_eq!(result, Ok(()));
        assert_eq!(calls, 3);
    }
}
