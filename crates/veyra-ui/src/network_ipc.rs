//! Typed, redacted network controls carried only on the owned Settings channel.
//! Opaque keys are catalog tokens; the backend binds them to a private service
//! identity. No address, profile path, executable argument or command crosses IPC.
pub const MAX_NETWORKS: usize = 16;
pub const MAX_SECRET: usize = 128;
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NetworkKey(pub u64);
impl std::fmt::Debug for NetworkKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NetworkKey(<redacted>)")
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum RadioState {
    #[default]
    Unknown,
    ServiceUnavailable,
    NoAdapter,
    HardwareBlocked,
    Disabled,
    Disconnected,
    Connecting,
    Connected,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum WifiSecurity {
    Open,
    Personal,
    #[default]
    Unsupported,
}
#[derive(Clone, Eq, PartialEq)]
pub struct WifiNetwork {
    pub key: NetworkKey,
    pub label: String,
    pub signal: Option<u8>,
    pub security: WifiSecurity,
    pub saved: bool,
    pub active: bool,
    pub joinable: bool,
}
impl std::fmt::Debug for WifiNetwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WifiNetwork")
            .field("security", &self.security)
            .field("saved", &self.saved)
            .field("active", &self.active)
            .field("joinable", &self.joinable)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WifiCapabilities {
    pub power: bool,
    pub scan: bool,
    pub join: bool,
    /// New user-scoped persistent profile permitted by installed-native authority.
    pub remember: bool,
    pub disconnect: bool,
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WifiSnapshot {
    pub enabled: Option<bool>,
    pub state: RadioState,
    pub current: Option<NetworkKey>,
    pub networks: Option<Vec<WifiNetwork>>,
    pub capabilities: WifiCapabilities,
}
#[derive(Clone, Eq, PartialEq)]
pub struct BluetoothDevice {
    pub key: NetworkKey,
    pub label: String,
    pub paired: bool,
    pub connected: bool,
    pub pairable: bool,
    pub connectable: bool,
}
impl std::fmt::Debug for BluetoothDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BluetoothDevice")
            .field("paired", &self.paired)
            .field("connected", &self.connected)
            .field("pairable", &self.pairable)
            .field("connectable", &self.connectable)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BluetoothCapabilities {
    pub power: bool,
    pub scan: bool,
    pub pair: bool,
    pub connect: bool,
    pub disconnect: bool,
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BluetoothSnapshot {
    pub enabled: Option<bool>,
    pub state: RadioState,
    pub devices: Option<Vec<BluetoothDevice>>,
    pub capabilities: BluetoothCapabilities,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WifiAction {
    Power(bool),
    Scan,
    Join(NetworkKey),
    RememberJoin(NetworkKey),
    Disconnect,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BluetoothAction {
    Power(bool),
    Scan,
    Pair(NetworkKey),
    Connect(NetworkKey),
    Disconnect(NetworkKey),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RadioAction {
    Wifi(WifiAction),
    Bluetooth(BluetoothAction),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum RadioKind {
    WifiPower = 1,
    WifiScan,
    WifiJoin,
    WifiDisconnect,
    BluetoothPower,
    BluetoothScan,
    BluetoothPair,
    BluetoothConnect,
    BluetoothDisconnect,
    WifiRememberJoin,
}
impl RadioKind {
    pub const ALL: [Self; 10] = [
        Self::WifiPower,
        Self::WifiScan,
        Self::WifiJoin,
        Self::WifiDisconnect,
        Self::BluetoothPower,
        Self::BluetoothScan,
        Self::BluetoothPair,
        Self::BluetoothConnect,
        Self::BluetoothDisconnect,
        Self::WifiRememberJoin,
    ];
    pub const fn name(self) -> &'static str {
        match self {
            Self::WifiPower => "wifi-power",
            Self::WifiScan => "wifi-scan",
            Self::WifiJoin => "wifi-join",
            Self::WifiRememberJoin => "wifi-remember-join",
            Self::WifiDisconnect => "wifi-disconnect",
            Self::BluetoothPower => "bluetooth-power",
            Self::BluetoothScan => "bluetooth-scan",
            Self::BluetoothPair => "bluetooth-pair",
            Self::BluetoothConnect => "bluetooth-connect",
            Self::BluetoothDisconnect => "bluetooth-disconnect",
        }
    }
    pub(crate) fn decode(v: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|k| *k as u8 == v)
    }
}
impl RadioAction {
    pub const fn kind(self) -> RadioKind {
        match self {
            Self::Wifi(WifiAction::Power(_)) => RadioKind::WifiPower,
            Self::Wifi(WifiAction::Scan) => RadioKind::WifiScan,
            Self::Wifi(WifiAction::Join(_)) => RadioKind::WifiJoin,
            Self::Wifi(WifiAction::RememberJoin(_)) => RadioKind::WifiRememberJoin,
            Self::Wifi(WifiAction::Disconnect) => RadioKind::WifiDisconnect,
            Self::Bluetooth(BluetoothAction::Power(_)) => RadioKind::BluetoothPower,
            Self::Bluetooth(BluetoothAction::Scan) => RadioKind::BluetoothScan,
            Self::Bluetooth(BluetoothAction::Pair(_)) => RadioKind::BluetoothPair,
            Self::Bluetooth(BluetoothAction::Connect(_)) => RadioKind::BluetoothConnect,
            Self::Bluetooth(BluetoothAction::Disconnect(_)) => RadioKind::BluetoothDisconnect,
        }
    }
    pub const fn name(self) -> &'static str {
        self.kind().name()
    }
    pub fn available(self, radio: &RadioSnapshot) -> bool {
        let wifi = &radio.wifi;
        let bt = &radio.bluetooth;
        match self {
            Self::Wifi(WifiAction::Power(v)) => {
                wifi.capabilities.power && wifi.enabled.is_some_and(|actual| actual != v)
            }
            Self::Wifi(WifiAction::Scan) => wifi.capabilities.scan && wifi.enabled == Some(true),
            Self::Wifi(WifiAction::Join(k) | WifiAction::RememberJoin(k)) => {
                let remember = matches!(self, Self::Wifi(WifiAction::RememberJoin(_)));
                wifi.capabilities.join
                    && (!remember || wifi.capabilities.remember)
                    && wifi.enabled == Some(true)
                    && wifi.networks.as_ref().is_some_and(|rows| {
                        rows.iter().any(|d| d.key == k && d.joinable && !d.active && (!remember || !d.saved))
                    })
            }
            Self::Wifi(WifiAction::Disconnect) => {
                wifi.capabilities.disconnect && wifi.current.is_some()
            }
            Self::Bluetooth(BluetoothAction::Power(v)) => {
                bt.capabilities.power && bt.enabled.is_some_and(|actual| actual != v)
            }
            Self::Bluetooth(BluetoothAction::Scan) => {
                bt.capabilities.scan && bt.enabled == Some(true)
            }
            Self::Bluetooth(BluetoothAction::Pair(k)) => {
                bt.capabilities.pair
                    && bt.enabled == Some(true)
                    && bt.devices.as_ref().is_some_and(|rows| {
                        rows.iter().any(|d| d.key == k && d.pairable && !d.paired)
                    })
            }
            Self::Bluetooth(BluetoothAction::Connect(k)) => {
                bt.capabilities.connect
                    && bt.enabled == Some(true)
                    && bt.devices.as_ref().is_some_and(|rows| {
                        rows.iter()
                            .any(|d| d.key == k && d.paired && !d.connected && d.connectable)
                    })
            }
            Self::Bluetooth(BluetoothAction::Disconnect(k)) => {
                bt.capabilities.disconnect
                    && bt
                        .devices
                        .as_ref()
                        .is_some_and(|rows| rows.iter().any(|d| d.key == k && d.connected))
            }
        }
    }
    // Turning off, disconnecting, and joining while a link exists always
    // require a separate explicit gesture. Unknown current state is conservative.
    pub fn requires_confirmation(self, radio: &RadioSnapshot) -> bool {
        match self {
            Self::Wifi(WifiAction::Power(false) | WifiAction::Disconnect) => true,
            Self::Wifi(WifiAction::RememberJoin(_)) => true,
            Self::Wifi(WifiAction::Join(_)) => {
                radio.wifi.current.is_some()
                    || matches!(
                        radio.wifi.state,
                        RadioState::Connected | RadioState::Connecting | RadioState::Unknown
                    )
            }
            Self::Bluetooth(
                BluetoothAction::Power(false)
                | BluetoothAction::Pair(_)
                | BluetoothAction::Disconnect(_),
            ) => true,
            _ => false,
        }
    }
    pub fn requires_secret(self, radio: &RadioSnapshot) -> bool {
        matches!(self,Self::Wifi(WifiAction::Join(k) | WifiAction::RememberJoin(k)) if radio.wifi.networks.as_ref().is_some_and(|rows|rows.iter().any(|d|d.key==k&&d.security==WifiSecurity::Personal&&!d.saved)))
    }
    pub fn confirmed(self, radio: &RadioSnapshot) -> bool {
        match self {
            Self::Wifi(WifiAction::Power(v)) => radio.wifi.enabled == Some(v),
            Self::Wifi(WifiAction::Scan) => radio.wifi.networks.is_some(), // backend must confirm scan freshness
            Self::Wifi(WifiAction::Join(k) | WifiAction::RememberJoin(k)) => {
                radio.wifi.current == Some(k) && radio.wifi.state == RadioState::Connected
                    && (!matches!(self, Self::Wifi(WifiAction::RememberJoin(_))) || radio.wifi.networks.as_ref().is_some_and(|rows| rows.iter().any(|row| row.key == k && row.saved)))
            }
            Self::Wifi(WifiAction::Disconnect) => {
                radio.wifi.current.is_none() && radio.wifi.state == RadioState::Disconnected
            }
            Self::Bluetooth(BluetoothAction::Power(v)) => radio.bluetooth.enabled == Some(v),
            Self::Bluetooth(BluetoothAction::Scan) => radio.bluetooth.devices.is_some(), // backend must complete bounded discovery
            Self::Bluetooth(BluetoothAction::Pair(k)) => radio
                .bluetooth
                .devices
                .as_ref()
                .is_some_and(|rows| rows.iter().any(|d| d.key == k && d.paired)),
            Self::Bluetooth(BluetoothAction::Connect(k)) => radio
                .bluetooth
                .devices
                .as_ref()
                .is_some_and(|rows| rows.iter().any(|d| d.key == k && d.connected)),
            Self::Bluetooth(BluetoothAction::Disconnect(k)) => radio
                .bluetooth
                .devices
                .as_ref()
                .is_some_and(|rows| rows.iter().any(|d| d.key == k && !d.connected)),
        }
    }
}
#[derive(Clone, Eq, PartialEq)]
pub enum PairPromptKind {
    EnterPin,
    EnterPasskey,
    ConfirmPasskey(u32),
    ConfirmDevice,
    DisplayPasskey(u32),
    DisplayPin(String),
}
impl std::fmt::Debug for PairPromptKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::EnterPin => "EnterPin",
            Self::EnterPasskey => "EnterPasskey",
            Self::ConfirmPasskey(_) => "ConfirmPasskey(<redacted>)",
            Self::ConfirmDevice => "ConfirmDevice",
            Self::DisplayPasskey(_) => "DisplayPasskey(<redacted>)",
            Self::DisplayPin(_) => "DisplayPin(<redacted>)",
        })
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairPrompt {
    pub token: u64,
    pub device: NetworkKey,
    pub kind: PairPromptKind,
}
#[derive(Debug, Eq, PartialEq)]
pub struct PairResponse {
    pub token: u64,
    pub accepted: bool,
    pub secret: Option<Secret>,
}
impl PairResponse {
    pub fn valid_for(&self, prompt: &PairPrompt) -> bool {
        if self.token != prompt.token {
            return false;
        }
        if !self.accepted {
            return self.secret.is_none();
        }
        match &prompt.kind {
            PairPromptKind::EnterPin => self.secret.as_ref().is_some_and(|s| {
                !s.is_empty() && s.len() <= 16 && s.expose().iter().all(u8::is_ascii_alphanumeric)
            }),
            PairPromptKind::EnterPasskey => self
                .secret
                .as_ref()
                .is_some_and(|s| s.len() == 6 && s.expose().iter().all(u8::is_ascii_digit)),
            _ => self.secret.is_none(),
        }
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RadioSnapshot {
    pub wifi: WifiSnapshot,
    pub bluetooth: BluetoothSnapshot,
    pub pending: Option<RadioKind>,
    pub failed: Option<RadioKind>,
    pub prompt: Option<PairPrompt>,
}
#[derive(Debug, Eq, PartialEq)]
pub struct RadioRequest {
    pub action: RadioAction,
    pub confirmed: bool,
    pub secret: Option<Secret>,
}
impl RadioRequest {
    pub fn valid_for(&self, state: &RadioSnapshot) -> bool {
        self.action.available(state)
            && (!self.action.requires_confirmation(state) || self.confirmed)
            && (self.action.requires_secret(state)
                == self.secret.as_ref().is_some_and(|s| !s.is_empty()))
            && (self.action.requires_secret(state) || self.secret.is_none())
    }
}
// No Clone, no plaintext formatting, no reallocations as input grows.
pub struct Secret {
    data: Box<[u8; MAX_SECRET]>,
    len: usize,
}
impl Default for Secret {
    fn default() -> Self {
        Self {
            data: Box::new([0; MAX_SECRET]),
            len: 0,
        }
    }
}
impl Secret {
    pub fn new(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty()
            || bytes.len() > MAX_SECRET
            || std::str::from_utf8(bytes)
                .ok()?
                .chars()
                .any(char::is_control)
        {
            return None;
        }
        let mut result = Self::default();
        result.data[..bytes.len()].copy_from_slice(bytes);
        result.len = bytes.len();
        Some(result)
    }
    pub fn expose(&self) -> &[u8] {
        &self.data[..self.len]
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn masked_len(&self) -> usize {
        std::str::from_utf8(self.expose()).map_or(0, |s| s.chars().count())
    }
    pub fn push(&mut self, ch: char) -> bool {
        if ch.is_control() || self.len + ch.len_utf8() > MAX_SECRET {
            return false;
        }
        let mut buf = [0; 4];
        let value = ch.encode_utf8(&mut buf);
        self.data[self.len..self.len + value.len()].copy_from_slice(value.as_bytes());
        self.len += value.len();
        wipe(&mut buf);
        true
    }
    pub fn pop(&mut self) -> bool {
        let Some(ch) = std::str::from_utf8(self.expose())
            .ok()
            .and_then(|s| s.chars().next_back())
        else {
            return false;
        };
        let end = self.len - ch.len_utf8();
        wipe(&mut self.data[end..self.len]);
        self.len = end;
        true
    }
    pub fn clear(&mut self) {
        wipe(self.data.as_mut_slice());
        self.len = 0;
    }
}
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}
impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len
            && self
                .data
                .iter()
                .zip(other.data.iter())
                .fold(0u8, |a, (l, r)| a | (l ^ r))
                == 0
    }
}
impl Eq for Secret {}
impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}
// Volatile erase protects our owned memory from dead-store elision. Cannot
// promise erasure of kernel/socket/service copies or OS crash dumps.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: each uniquely borrowed live byte belongs to this slice.
        unsafe {
            std::ptr::write_volatile(byte, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secret_is_bounded_masked_and_redacted() {
        let mut s = Secret::default();
        assert!(s.push('я'));
        assert_eq!(s.masked_len(), 1);
        assert!(s.pop());
        assert!(s.is_empty());
        assert!(!s.push('\n'));
        assert!(Secret::new(&[b'a'; 129]).is_none());
        let s = Secret::new(b"private").unwrap();
        assert!(!format!("{s:?}").contains("private"));
    }
    #[test]
    fn disruptive_and_credential_actions_are_distinct() {
        let mut r = RadioSnapshot::default();
        r.wifi.enabled = Some(true);
        r.wifi.state = RadioState::Connected;
        r.wifi.current = Some(NetworkKey(1));
        r.wifi.capabilities.join = true;
        r.wifi.networks = Some(vec![WifiNetwork {
            key: NetworkKey(2),
            label: "QA".into(),
            signal: None,
            security: WifiSecurity::Personal,
            saved: false,
            active: false,
            joinable: true,
        }]);
        let action = RadioAction::Wifi(WifiAction::Join(NetworkKey(2)));
        assert!(action.available(&r));
        assert!(action.requires_confirmation(&r));
        assert!(action.requires_secret(&r));
        assert!(
            !RadioRequest {
                action,
                confirmed: false,
                secret: Secret::new(b"password")
            }
            .valid_for(&r)
        );
        assert!(
            RadioRequest {
                action,
                confirmed: true,
                secret: Secret::new(b"password")
            }
            .valid_for(&r)
        );
    }
}
