//! Private deterministic radio test service. Only the existing isolated
//! fixture gate can construct the mode; never reachable from native setters.
use veyra_ui::network_ipc::*;
fn wifi_row(
    key: u64,
    label: &str,
    security: WifiSecurity,
    saved: bool,
    active: bool,
    joinable: bool,
) -> WifiNetwork {
    WifiNetwork {
        key: NetworkKey(key),
        label: label.into(),
        signal: Some(80),
        security,
        saved,
        active,
        joinable,
    }
}
fn bt_row(key: u64, label: &str, paired: bool, connected: bool) -> BluetoothDevice {
    BluetoothDevice {
        key: NetworkKey(key),
        label: label.into(),
        paired,
        connected,
        pairable: !paired,
        connectable: paired,
    }
}
pub(super) fn initial(wifi: Option<bool>, bluetooth: Option<bool>) -> RadioSnapshot {
    let wifistate = if wifi == Some(true) {
        RadioState::Connected
    } else if wifi == Some(false) {
        RadioState::Disabled
    } else {
        RadioState::ServiceUnavailable
    };
    let btstate = if bluetooth.is_some() {
        RadioState::Connected
    } else {
        RadioState::ServiceUnavailable
    };
    RadioSnapshot {
        wifi: WifiSnapshot {
            enabled: wifi,
            state: wifistate,
            current: (wifi == Some(true)).then_some(NetworkKey(1001)),
            networks: wifi.map(|_| {
                vec![
                    wifi_row(
                        1001,
                        "QA Home",
                        WifiSecurity::Personal,
                        true,
                        wifi == Some(true),
                        true,
                    ),
                    wifi_row(1002, "QA Guest", WifiSecurity::Open, false, false, true),
                    wifi_row(
                        1003,
                        "QA Secure",
                        WifiSecurity::Personal,
                        false,
                        false,
                        true,
                    ),
                    wifi_row(
                        1004,
                        "QA Enterprise",
                        WifiSecurity::Unsupported,
                        false,
                        false,
                        false,
                    ),
                ]
            }),
            capabilities: WifiCapabilities {
                power: wifi.is_some(),
                scan: wifi == Some(true),
                join: wifi == Some(true),
                disconnect: wifi == Some(true),
                remember: false,
            },
        },
        bluetooth: BluetoothSnapshot {
            enabled: bluetooth.map(|_| true),
            state: btstate,
            devices: bluetooth.map(|_| {
                vec![
                    bt_row(2001, "QA Keyboard", true, true),
                    bt_row(2002, "QA Headphones", true, false),
                    bt_row(2003, "QA Device", false, false),
                    bt_row(2004, "QA Input Device", false, false),
                ]
            }),
            capabilities: BluetoothCapabilities {
                power: bluetooth.is_some(),
                scan: bluetooth.is_some(),
                pair: bluetooth.is_some(),
                connect: bluetooth.is_some(),
                disconnect: bluetooth.is_some(),
            },
        },
        ..Default::default()
    }
}
/// Explicit visual stress fixture only: an actual selected row from
/// this synthetic catalog, not a fabricated label in production rendering.
pub(super) fn use_long_ssid(state: &mut RadioSnapshot) {
    if let Some(current) = state.wifi.current
        && let Some(rows) = state.wifi.networks.as_mut()
        && let Some(row) = rows.iter_mut().find(|r| r.key == current && r.active)
    {
        row.label = "W".repeat(32); // maximum ordinary ASCII SSID byte length
    }
}
pub(super) fn apply(
    state: &mut RadioSnapshot,
    request: &RadioRequest,
    alive: &dyn Fn() -> bool,
    prompt: &mut dyn FnMut(PairPrompt) -> Option<PairResponse>,
    token: u64,
) -> bool {
    if !alive() || !request.valid_for(state) {
        return false;
    }
    match request.action {
        RadioAction::Wifi(WifiAction::Power(v)) => {
            state.wifi.enabled = Some(v);
            state.wifi.state = if v {
                RadioState::Disconnected
            } else {
                RadioState::Disabled
            };
            state.wifi.current = None;
            state.wifi.capabilities.scan = v;
            state.wifi.capabilities.join = v;
            state.wifi.capabilities.disconnect = v;
            if let Some(rows) = &mut state.wifi.networks {
                for row in rows {
                    row.active = false;
                }
            }
        }
        RadioAction::Wifi(WifiAction::Scan) => {
            if let Some(rows) = &mut state.wifi.networks
                && !rows.iter().any(|row| row.key == NetworkKey(1005))
            {
                rows.push(wifi_row(
                    1005,
                    "QA Scan Result",
                    WifiSecurity::Open,
                    false,
                    false,
                    true,
                ));
            }
        }
        RadioAction::Wifi(WifiAction::Join(key) | WifiAction::RememberJoin(key)) => {
            if key == NetworkKey(1003)
                && !state.wifi.networks.as_ref().is_some_and(|rows|rows.iter().any(|row|row.key==key&&row.saved))
                && !request
                    .secret
                    .as_ref()
                    .is_some_and(|secret| secret.expose() == b"fixture-pass")
            {
                return false;
            }
            state.wifi.current = Some(key);
            state.wifi.state = RadioState::Connected;
            if let Some(rows) = &mut state.wifi.networks {
                for row in rows {
                    row.active = row.key == key;
                    if row.active && matches!(request.action,RadioAction::Wifi(WifiAction::RememberJoin(_))) {row.saved=true;}
                }
            }
        }
        RadioAction::Wifi(WifiAction::Disconnect) => {
            state.wifi.current = None;
            state.wifi.state = RadioState::Disconnected;
            if let Some(rows) = &mut state.wifi.networks {
                for row in rows {
                    row.active = false;
                }
            }
        }
        RadioAction::Bluetooth(BluetoothAction::Power(v)) => {
            state.bluetooth.enabled = Some(v);
            state.bluetooth.state = if v {
                RadioState::Disconnected
            } else {
                RadioState::Disabled
            };
            state.bluetooth.capabilities.scan = v;
            state.bluetooth.capabilities.pair = v;
            state.bluetooth.capabilities.connect = v;
            state.bluetooth.capabilities.disconnect = v;
            if let Some(rows) = &mut state.bluetooth.devices {
                for row in rows {
                    row.connected = false;
                }
            }
        }
        RadioAction::Bluetooth(BluetoothAction::Scan) => {
            if let Some(rows) = &mut state.bluetooth.devices
                && !rows.iter().any(|row| row.key == NetworkKey(2005))
            {
                rows.push(bt_row(2005, "QA Newly Discovered", false, false));
            }
        }
        RadioAction::Bluetooth(BluetoothAction::Pair(key)) => {
            let challenge = PairPrompt {
                token,
                device: key,
                kind: if key == NetworkKey(2004) {
                    PairPromptKind::EnterPasskey
                } else {
                    PairPromptKind::ConfirmPasskey(246810)
                },
            };
            let Some(reply) = prompt(challenge.clone()) else {
                return false;
            };
            if !alive() || !reply.valid_for(&challenge) || !reply.accepted {
                return false;
            }
            if key == NetworkKey(2004)
                && !reply
                    .secret
                    .as_ref()
                    .is_some_and(|s| s.expose() == b"135790")
            {
                return false;
            }
            if let Some(row) = state
                .bluetooth
                .devices
                .as_mut()
                .and_then(|rows| rows.iter_mut().find(|r| r.key == key))
            {
                row.paired = true;
                row.pairable = false;
                row.connectable = true;
            } else {
                return false;
            }
        }
        RadioAction::Bluetooth(
            BluetoothAction::Connect(key) | BluetoothAction::Disconnect(key),
        ) => {
            let connect = matches!(
                request.action,
                RadioAction::Bluetooth(BluetoothAction::Connect(_))
            );
            if let Some(row) = state
                .bluetooth
                .devices
                .as_mut()
                .and_then(|rows| rows.iter_mut().find(|r| r.key == key))
            {
                row.connected = connect;
            } else {
                return false;
            }
            state.bluetooth.state = if state
                .bluetooth
                .devices
                .as_ref()
                .is_some_and(|rows| rows.iter().any(|r| r.connected))
            {
                RadioState::Connected
            } else {
                RadioState::Disconnected
            };
        }
    }
    true
}

// Test-only deterministic target replacement between presentation and
// execution. The old token is never applied or auto-retried.
pub(super) fn replace_target(state: &mut RadioSnapshot, action: RadioAction) {
    match action {
        RadioAction::Wifi(WifiAction::Join(key) | WifiAction::RememberJoin(key)) => {
            if let Some(row) = state
                .wifi
                .networks
                .as_mut()
                .and_then(|rows| rows.iter_mut().find(|r| r.key == key))
            {
                row.key = NetworkKey(key.0 + 10000);
            }
        }
        RadioAction::Bluetooth(
            BluetoothAction::Connect(key)
            | BluetoothAction::Pair(key)
            | BluetoothAction::Disconnect(key),
        ) => {
            if let Some(row) = state
                .bluetooth
                .devices
                .as_mut()
                .and_then(|rows| rows.iter_mut().find(|r| r.key == key))
            {
                row.key = NetworkKey(key.0 + 10000);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_ssid_changes_only_explicit_synthetic_active_label() {
        let ordinary = initial(Some(true), Some(true));
        assert_eq!(ordinary.wifi.networks.as_ref().unwrap()[0].label, "QA Home");
        let mut long = ordinary.clone();
        use_long_ssid(&mut long);
        let active = long.wifi.current.unwrap();
        let row = long
            .wifi
            .networks
            .as_ref()
            .unwrap()
            .iter()
            .find(|r| r.key == active)
            .unwrap();
        assert_eq!(row.label.len(), 32);
        assert!(row.active);
        let mut restored = long.clone();
        restored
            .wifi
            .networks
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r.key == active)
            .unwrap()
            .label = "QA Home".into();
        assert_eq!(restored, ordinary);
        let mut absent = initial(None, Some(true));
        let unchanged = absent.clone();
        use_long_ssid(&mut absent);
        assert_eq!(absent, unchanged);
    }
}
