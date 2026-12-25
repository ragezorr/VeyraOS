//! Private Settings/control-service messages. Connected local datagram only;
//! no ambient address, arbitrary commands, paths or process arguments. The
//! compositor authenticates the inherited socket's owned Settings process
//! and checks generation/sequence/capability before any real mutation.
pub const FD_ENV: &str = "VEYRA_SYSTEM_CONTROL_FD";
use crate::network_ipc::*;
use crate::display_ipc::{DisplayRequest,DisplayState};
pub const MAX_PACKET: usize = 32768;
pub const MAX_DEVICES: usize = 16;
const MAX_LABEL_BYTES: usize = 128;
const REQUEST: [u8; 4] = [b'V', b'S', 6, 1];
const SNAPSHOT: [u8; 4] = [b'V', b'S', 6, 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceKey {
    pub id: u32,
    pub serial: u64,
}
impl DeviceKey {
    fn valid(self) -> bool {
        self.id > 0 && self.serial > 0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    pub key: DeviceKey,
    pub label: String,
}
impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device").finish_non_exhaustive()
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Endpoint {
    pub key: Option<DeviceKey>,
    pub name: Option<String>,
    pub volume_percent: Option<u16>,
    pub muted: Option<bool>,
}
impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("has_key", &self.key.is_some())
            .field("has_name", &self.name.is_some())
            .field("volume_percent", &self.volume_percent)
            .field("muted", &self.muted)
            .finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioState {
    pub output: Option<Endpoint>,
    pub input: Option<Endpoint>,
    pub outputs: Option<Vec<Device>>,
    pub inputs: Option<Vec<Device>>,
    pub brightness: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    OutputVolume = 1,
    InputVolume = 2,
    OutputMute = 3,
    InputMute = 4,
    Brightness = 5,
    OutputDevice = 6,
    InputDevice = 7,
}
impl Kind {
    pub const ALL: [Self; 7] = [
        Self::OutputVolume,
        Self::InputVolume,
        Self::OutputMute,
        Self::InputMute,
        Self::Brightness,
        Self::OutputDevice,
        Self::InputDevice,
    ];
    const fn bit(self) -> u8 {
        1 << (self as u8 - 1)
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::OutputVolume => "volume",
            Self::InputVolume => "input-volume",
            Self::OutputMute => "output-mute",
            Self::InputMute => "input-mute",
            Self::Brightness => "brightness",
            Self::OutputDevice => "output-device",
            Self::InputDevice => "input-device",
        }
    }
    fn decode(value: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| *kind as u8 == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OutputVolume(u8),
    InputVolume(u8),
    OutputMute(bool),
    InputMute(bool),
    Brightness(u8),
    OutputDevice(DeviceKey),
    InputDevice(DeviceKey),
}
impl Action {
    pub const fn kind(self) -> Kind {
        match self {
            Self::OutputVolume(_) => Kind::OutputVolume,
            Self::InputVolume(_) => Kind::InputVolume,
            Self::OutputMute(_) => Kind::OutputMute,
            Self::InputMute(_) => Kind::InputMute,
            Self::Brightness(_) => Kind::Brightness,
            Self::OutputDevice(_) => Kind::OutputDevice,
            Self::InputDevice(_) => Kind::InputDevice,
        }
    }
    pub fn confirmed(self, state: &AudioState) -> bool {
        match self {
            Self::OutputVolume(v) => state
                .output
                .as_ref()
                .and_then(|e| e.volume_percent)
                .is_some_and(|actual| actual.abs_diff(u16::from(v)) <= 1),
            Self::InputVolume(v) => state
                .input
                .as_ref()
                .and_then(|e| e.volume_percent)
                .is_some_and(|actual| actual.abs_diff(u16::from(v)) <= 1),
            Self::OutputMute(v) => state.output.as_ref().and_then(|e| e.muted) == Some(v),
            Self::InputMute(v) => state.input.as_ref().and_then(|e| e.muted) == Some(v),
            // The native backlight adapter separately confirms exact quantized hardware level.
            Self::Brightness(_) => state.brightness.is_some(),
            Self::OutputDevice(key) => state.output.as_ref().and_then(|e| e.key) == Some(key),
            Self::InputDevice(key) => state.input.as_ref().and_then(|e| e.key) == Some(key),
        }
    }
    pub fn available(self, state: &AudioState) -> bool {
        match self {
            Self::OutputVolume(_) => state
                .output
                .as_ref()
                .is_some_and(|e| e.volume_percent.is_some()),
            Self::InputVolume(_) => state
                .input
                .as_ref()
                .is_some_and(|e| e.volume_percent.is_some()),
            Self::OutputMute(_) => state.output.as_ref().is_some_and(|e| e.muted.is_some()),
            Self::InputMute(_) => state.input.as_ref().is_some_and(|e| e.muted.is_some()),
            Self::Brightness(_) => state.brightness.is_some(),
            Self::OutputDevice(key) => state
                .outputs
                .as_ref()
                .is_some_and(|list| list.iter().any(|d| d.key == key)),
            Self::InputDevice(key) => state
                .inputs
                .as_ref()
                .is_some_and(|list| list.iter().any(|d| d.key == key)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities(u8);
impl Capabilities {
    pub const fn all() -> Self {
        Self(0x7f)
    }
    pub const fn allows(self, kind: Kind) -> bool {
        self.0 & kind.bit() != 0
    }
    pub fn insert(&mut self, kind: Kind) {
        self.0 |= kind.bit();
    }
    pub fn remove(&mut self, kind: Kind) {
        self.0 &= !kind.bit();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Interest {
    #[default]
    None = 0,
    Sound = 1,
    Display = 2,
    Wifi = 3,
    Bluetooth = 4,
}
impl Interest {
    fn decode(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::None),
            1 => Some(Self::Sound),
            2 => Some(Self::Display),
            3 => Some(Self::Wifi),
            4 => Some(Self::Bluetooth),
            _ => None,
        }
    }
}

/// The only continuous mutable targets. Device selection, mute and all
/// network actions remain one-shot and can never enter a slider lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LevelKind {
    OutputVolume = 1,
    InputVolume = 2,
    Brightness = 3,
}
impl LevelKind {
    pub const fn kind(self) -> Kind {
        match self {
            Self::OutputVolume => Kind::OutputVolume,
            Self::InputVolume => Kind::InputVolume,
            Self::Brightness => Kind::Brightness,
        }
    }
    pub const fn name(self) -> &'static str {
        self.kind().name()
    }
    pub fn normalize(self, value: u8) -> u8 {
        match self {
            Self::Brightness => value.clamp(5, 100),
            _ => value.min(100),
        }
    }
    pub fn action(self, value: u8) -> Action {
        let value = self.normalize(value);
        match self {
            Self::OutputVolume => Action::OutputVolume(value),
            Self::InputVolume => Action::InputVolume(value),
            Self::Brightness => Action::Brightness(value),
        }
    }
    pub fn value(self, state: &AudioState) -> Option<u8> {
        match self {
            Self::OutputVolume => state
                .output
                .as_ref()?
                .volume_percent
                .map(|v| v.min(100) as u8),
            Self::InputVolume => state
                .input
                .as_ref()?
                .volume_percent
                .map(|v| v.min(100) as u8),
            Self::Brightness => state.brightness,
        }
    }
    fn decode(n: u8) -> Option<Self> {
        match n {
            1 => Some(Self::OutputVolume),
            2 => Some(Self::InputVolume),
            3 => Some(Self::Brightness),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SliderLease {
    pub id: u64,
    pub kind: LevelKind,
    pub ending: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Interest(Interest),
    Refresh,
    Set(Action),
    Radio(RadioRequest),
    PairReply(PairResponse),
    SliderBegin { kind: LevelKind, value: u8 },
    SliderUpdate { lease: u64, value: u8 },
    SliderEnd { lease: u64, value: u8 },
    SliderCancel { lease: u64 },
    Display(DisplayRequest),
}
#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub sequence: u64,
    pub generation: u64,
    pub command: Command,
}
// Request packets may contain credentials. Allocate before appending, never
// reallocate after secret bytes, and wipe automatically after the send.
pub struct RequestPacket(Vec<u8>);
impl std::ops::Deref for RequestPacket {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl Drop for RequestPacket {
    fn drop(&mut self) {
        wipe(&mut self.0)
    }
}
impl Request {
    pub fn encode(&self) -> RequestPacket {
        let mut bytes = Vec::with_capacity(256);
        bytes.extend_from_slice(&REQUEST);
        bytes.extend_from_slice(&self.sequence.to_le_bytes());
        bytes.extend_from_slice(&self.generation.to_le_bytes());
        match &self.command {
            Command::Interest(v) => bytes.extend_from_slice(&[1, *v as u8]),
            Command::Refresh => bytes.push(2),
            Command::Set(action) => {
                bytes.extend_from_slice(&[3, action.kind() as u8]);
                match *action {
                    Action::OutputVolume(v) | Action::InputVolume(v) | Action::Brightness(v) => {
                        bytes.push(v)
                    }
                    Action::OutputMute(v) | Action::InputMute(v) => bytes.push(u8::from(v)),
                    Action::OutputDevice(key) | Action::InputDevice(key) => {
                        write_key(&mut bytes, key)
                    }
                }
            }
            Command::Radio(request) => {
                bytes.push(4);
                write_radio_action(&mut bytes, request.action);
                bytes.push(u8::from(request.confirmed));
                write_secret(&mut bytes, request.secret.as_ref());
            }
            Command::PairReply(reply) => {
                bytes.push(5);
                bytes.extend_from_slice(&reply.token.to_le_bytes());
                bytes.push(u8::from(reply.accepted));
                write_secret(&mut bytes, reply.secret.as_ref());
            }
            Command::SliderBegin { kind, value } => {
                bytes.extend_from_slice(&[6, *kind as u8, *value])
            }
            Command::SliderUpdate { lease, value } => {
                bytes.push(7);
                bytes.extend_from_slice(&lease.to_le_bytes());
                bytes.push(*value);
            }
            Command::SliderEnd { lease, value } => {
                bytes.push(8);
                bytes.extend_from_slice(&lease.to_le_bytes());
                bytes.push(*value);
            }
            Command::SliderCancel { lease } => {
                bytes.push(9);
                bytes.extend_from_slice(&lease.to_le_bytes());
            }
            Command::Display(action) => {
                bytes.push(10);
                bytes.extend_from_slice(&action.encode());
            }
        }
        RequestPacket(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader::new(bytes, &REQUEST)?;
        let sequence = r.u64()?;
        if sequence == 0 {
            return None;
        }
        let generation = r.u64()?;
        let command = match r.u8()? {
            1 => Command::Interest(Interest::decode(r.u8()?)?),
            2 => Command::Refresh,
            3 => {
                if generation == 0 {
                    return None;
                }
                Command::Set(match Kind::decode(r.u8()?)? {
                    Kind::OutputVolume => Action::OutputVolume(r.level()?),
                    Kind::InputVolume => Action::InputVolume(r.level()?),
                    Kind::Brightness => Action::Brightness(r.level()?),
                    Kind::OutputMute => Action::OutputMute(r.boolean()?),
                    Kind::InputMute => Action::InputMute(r.boolean()?),
                    Kind::OutputDevice => Action::OutputDevice(r.key()?),
                    Kind::InputDevice => Action::InputDevice(r.key()?),
                })
            }
            4 if generation > 0 => Command::Radio(RadioRequest {
                action: r.radio_action()?,
                confirmed: r.boolean()?,
                secret: r.secret()?,
            }),
            5 if generation > 0 => {
                let token = r.u64()?;
                if token == 0 {
                    return None;
                }
                let accepted = r.boolean()?;
                let secret = r.secret()?;
                if !accepted && secret.is_some() {
                    return None;
                }
                Command::PairReply(PairResponse {
                    token,
                    accepted,
                    secret,
                })
            }
            6 if generation > 0 => Command::SliderBegin {
                kind: LevelKind::decode(r.u8()?)?,
                value: r.level()?,
            },
            opcode @ (7 | 8) => {
                let lease = r.u64()?;
                if lease == 0 || lease >= sequence {
                    return None;
                }
                let value = r.level()?;
                if opcode == 7 {
                    Command::SliderUpdate { lease, value }
                } else {
                    Command::SliderEnd { lease, value }
                }
            }
            9 => {
                let lease = r.u64()?;
                if lease == 0 || lease >= sequence {
                    return None;
                }
                Command::SliderCancel { lease }
            }
            10 if generation>0=>{
                let remaining=r.bytes.len().checked_sub(r.at)?;
                Command::Display(DisplayRequest::decode(r.take(remaining)?)?)
            }
            _ => return None,
        };
        r.done().then_some(Self {
            sequence,
            generation,
            command,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AckStatus {
    Confirmed = 1,
    Failed = 2,
    Rejected = 3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ack {
    pub sequence: u64,
    pub status: AckStatus,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub generation: u64,
    pub audio: AudioState,
    pub radio: RadioSnapshot,
    pub display: DisplayState,
    pub slider: Option<SliderLease>,
    pub capabilities: Capabilities,
    pub pending: Option<Kind>,
    pub busy: bool,
    pub failed: Option<Kind>,
    pub ack: Option<Ack>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            generation: 1,
            audio: Default::default(),
            radio: Default::default(),
            display: Default::default(),
            slider: None,
            capabilities: Default::default(),
            pending: None,
            busy: false,
            failed: None,
            ack: None,
        }
    }
}
impl Snapshot {
    pub fn encode(&self) -> Option<Vec<u8>> {
        if self.generation == 0 {
            return None;
        }
        let mut b = SNAPSHOT.to_vec();
        b.extend_from_slice(&self.generation.to_le_bytes());
        b.extend_from_slice(&[
            self.capabilities.0,
            self.pending.map_or(0, |v| v as u8),
            u8::from(self.busy),
            self.failed.map_or(0, |v| v as u8),
        ]);
        if let Some(ack) = self.ack {
            if ack.sequence == 0 {
                return None;
            }
            b.push(ack.status as u8);
            b.extend_from_slice(&ack.sequence.to_le_bytes());
        } else {
            b.push(0);
        }
        write_optional(&mut b, self.audio.output.as_ref(), write_endpoint)?;
        write_optional(&mut b, self.audio.input.as_ref(), write_endpoint)?;
        write_optional(&mut b, self.audio.outputs.as_ref(), |b, list| {
            write_devices(b, list)
        })?;
        write_optional(&mut b, self.audio.inputs.as_ref(), |b, list| {
            write_devices(b, list)
        })?;
        write_optional(&mut b, self.audio.brightness.as_ref(), |b, v| {
            if *v > 100 {
                return None;
            }
            b.push(*v);
            Some(())
        })?;
        write_radio(&mut b, &self.radio)?;
        write_optional(&mut b, self.slider.as_ref(), |b, lease| {
            if lease.id == 0 || !self.busy || self.pending != Some(lease.kind.kind()) {
                return None;
            }
            b.extend_from_slice(&lease.id.to_le_bytes());
            b.extend_from_slice(&[lease.kind as u8, u8::from(lease.ending)]);
            Some(())
        })?;
        let display=self.display.encode()?;
        b.extend_from_slice(&u16::try_from(display.len()).ok()?.to_le_bytes());
        b.extend_from_slice(&display);
        (b.len() <= MAX_PACKET).then_some(b)
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader::new(bytes, &SNAPSHOT)?;
        let generation = r.u64()?;
        if generation == 0 {
            return None;
        }
        let bits = r.u8()?;
        if bits & !0x7f != 0 {
            return None;
        }
        let pending = r.kind_optional()?;
        let busy = r.boolean()?;
        if pending.is_some() && !busy {
            return None;
        }
        let failed = r.kind_optional()?;
        let ack = match r.u8()? {
            0 => None,
            value => {
                let status = match value {
                    1 => AckStatus::Confirmed,
                    2 => AckStatus::Failed,
                    3 => AckStatus::Rejected,
                    _ => return None,
                };
                let sequence = r.u64()?;
                if sequence == 0 {
                    return None;
                }
                Some(Ack { sequence, status })
            }
        };
        let audio = AudioState {
            output: r.optional(Reader::endpoint)?,
            input: r.optional(Reader::endpoint)?,
            outputs: r.optional(Reader::devices)?,
            inputs: r.optional(Reader::devices)?,
            brightness: r.optional(Reader::level)?,
        };
        let radio = r.radio()?;
        if radio.pending.is_some() && !busy {
            return None;
        }
        if radio.prompt.is_some() && radio.pending != Some(RadioKind::BluetoothPair) {
            return None;
        }
        let slider = r.optional(|r| {
            let id = r.u64()?;
            let kind = LevelKind::decode(r.u8()?)?;
            let ending = r.boolean()?;
            (id != 0 && busy && pending == Some(kind.kind())).then_some(SliderLease {
                id,
                kind,
                ending,
            })
        })?;
        let size=usize::from(r.u16()?);
        let display=DisplayState::decode(r.take(size)?)?;
        r.done().then_some(Self {
            generation,
            audio,
            radio,
            display,
            slider,
            capabilities: Capabilities(bits),
            pending,
            busy,
            failed,
            ack,
        })
    }
}

fn write_secret(b: &mut Vec<u8>, secret: Option<&Secret>) {
    let data = secret.map_or(&[][..], Secret::expose);
    b.push(data.len() as u8);
    b.extend_from_slice(data);
}
fn write_radio_action(b: &mut Vec<u8>, action: RadioAction) {
    b.push(action.kind() as u8);
    match action {
        RadioAction::Wifi(WifiAction::Power(v))
        | RadioAction::Bluetooth(BluetoothAction::Power(v)) => b.push(u8::from(v)),
        RadioAction::Wifi(WifiAction::Join(key) | WifiAction::RememberJoin(key))
        | RadioAction::Bluetooth(
            BluetoothAction::Pair(key)
            | BluetoothAction::Connect(key)
            | BluetoothAction::Disconnect(key),
        ) => b.extend_from_slice(&key.0.to_le_bytes()),
        _ => {}
    }
}
fn write_net_key(b: &mut Vec<u8>, key: NetworkKey) -> Option<()> {
    if key.0 == 0 {
        return None;
    }
    b.extend_from_slice(&key.0.to_le_bytes());
    Some(())
}
fn write_radio(b: &mut Vec<u8>, r: &RadioSnapshot) -> Option<()> {
    let w = &r.wifi;
    let bt = &r.bluetooth;
    write_optional(b, w.enabled.as_ref(), |b, v| {
        b.push(u8::from(*v));
        Some(())
    })?;
    b.push(w.state as u8);
    write_optional(b, w.current.as_ref(), |b, k| write_net_key(b, *k))?;
    b.push(
        u8::from(w.capabilities.power)
            | u8::from(w.capabilities.scan) << 1
            | u8::from(w.capabilities.join) << 2
            | u8::from(w.capabilities.disconnect) << 3
            | u8::from(w.capabilities.remember) << 4,
    );
    write_optional(b, w.networks.as_ref(), |b, rows| {
        if rows.len() > MAX_NETWORKS {
            return None;
        }
        b.push(rows.len() as u8);
        for (i, row) in rows.iter().enumerate() {
            if rows[..i].iter().any(|other| other.key == row.key) {
                return None;
            }
            write_net_key(b, row.key)?;
            write_label(b, &row.label)?;
            write_optional(b, row.signal.as_ref(), |b, v| {
                if *v > 100 {
                    return None;
                }
                b.push(*v);
                Some(())
            })?;
            b.extend_from_slice(&[
                row.security as u8,
                u8::from(row.saved),
                u8::from(row.active),
                u8::from(row.joinable),
            ]);
        }
        Some(())
    })?;
    write_optional(b, bt.enabled.as_ref(), |b, v| {
        b.push(u8::from(*v));
        Some(())
    })?;
    b.push(bt.state as u8);
    b.push(
        u8::from(bt.capabilities.power)
            | u8::from(bt.capabilities.scan) << 1
            | u8::from(bt.capabilities.pair) << 2
            | u8::from(bt.capabilities.connect) << 3
            | u8::from(bt.capabilities.disconnect) << 4,
    );
    write_optional(b, bt.devices.as_ref(), |b, rows| {
        if rows.len() > MAX_NETWORKS {
            return None;
        }
        b.push(rows.len() as u8);
        for (i, row) in rows.iter().enumerate() {
            if rows[..i].iter().any(|other| other.key == row.key) {
                return None;
            }
            write_net_key(b, row.key)?;
            write_label(b, &row.label)?;
            b.extend_from_slice(&[
                u8::from(row.paired),
                u8::from(row.connected),
                u8::from(row.pairable),
                u8::from(row.connectable),
            ]);
        }
        Some(())
    })?;
    b.extend_from_slice(&[
        r.pending.map_or(0, |k| k as u8),
        r.failed.map_or(0, |k| k as u8),
    ]);
    write_optional(b, r.prompt.as_ref(), |b, p| {
        if p.token == 0 {
            return None;
        }
        b.extend_from_slice(&p.token.to_le_bytes());
        write_net_key(b, p.device)?;
        match &p.kind {
            PairPromptKind::EnterPin => b.push(1),
            PairPromptKind::EnterPasskey => b.push(2),
            PairPromptKind::ConfirmPasskey(code) | PairPromptKind::DisplayPasskey(code) => {
                if *code > 999999 {
                    return None;
                }
                b.push(if matches!(&p.kind, PairPromptKind::ConfirmPasskey(_)) {
                    3
                } else {
                    5
                });
                b.extend_from_slice(&code.to_le_bytes());
            }
            PairPromptKind::ConfirmDevice => b.push(4),
            PairPromptKind::DisplayPin(pin) => {
                if pin.is_empty()
                    || pin.len() > 16
                    || !pin.bytes().all(|c| c.is_ascii_alphanumeric())
                {
                    return None;
                }
                b.push(6);
                write_label(b, pin)?;
            }
        }
        Some(())
    })?;
    Some(())
}
fn write_key(b: &mut Vec<u8>, key: DeviceKey) {
    b.extend_from_slice(&key.id.to_le_bytes());
    b.extend_from_slice(&key.serial.to_le_bytes());
}
fn write_optional<T>(
    b: &mut Vec<u8>,
    value: Option<&T>,
    write: impl FnOnce(&mut Vec<u8>, &T) -> Option<()>,
) -> Option<()> {
    b.push(u8::from(value.is_some()));
    if let Some(value) = value {
        write(b, value)?;
    }
    Some(())
}
fn allowed_label_char(c: char) -> bool {
    !c.is_control()
        && !matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}
fn write_label(b: &mut Vec<u8>, value: &str) -> Option<()> {
    let mut label = String::new();
    for c in value.chars().filter(|c| allowed_label_char(*c)) {
        if label.len() + c.len_utf8() > MAX_LABEL_BYTES {
            break;
        }
        label.push(c);
    }
    if label.is_empty() {
        return None;
    }
    b.push(label.len() as u8);
    b.extend_from_slice(label.as_bytes());
    Some(())
}
fn write_endpoint(b: &mut Vec<u8>, e: &Endpoint) -> Option<()> {
    write_optional(b, e.key.as_ref(), |b, k| {
        if !k.valid() {
            return None;
        }
        write_key(b, *k);
        Some(())
    })?;
    write_optional(b, e.name.as_ref(), |b, name| write_label(b, name))?;
    write_optional(b, e.volume_percent.as_ref(), |b, v| {
        if *v > 1000 {
            return None;
        }
        b.extend_from_slice(&v.to_le_bytes());
        Some(())
    })?;
    write_optional(b, e.muted.as_ref(), |b, v| {
        b.push(u8::from(*v));
        Some(())
    })
}
fn write_devices(b: &mut Vec<u8>, devices: &[Device]) -> Option<()> {
    if devices.len() > MAX_DEVICES {
        return None;
    }
    b.push(devices.len() as u8);
    for (index, d) in devices.iter().enumerate() {
        if !d.key.valid() || devices[..index].iter().any(|prior| prior.key == d.key) {
            return None;
        }
        write_key(b, d.key);
        write_label(b, &d.label)?;
    }
    Some(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], magic: &[u8; 4]) -> Option<Self> {
        (bytes.len() <= MAX_PACKET && bytes.starts_with(magic)).then_some(Self {
            bytes,
            at: magic.len(),
        })
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let data = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(data)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn done(&self) -> bool {
        self.at == self.bytes.len()
    }
    fn boolean(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    fn level(&mut self) -> Option<u8> {
        let n = self.u8()?;
        (n <= 100).then_some(n)
    }
    fn kind_optional(&mut self) -> Option<Option<Kind>> {
        let v = self.u8()?;
        if v == 0 {
            Some(None)
        } else {
            Kind::decode(v).map(Some)
        }
    }
    fn key(&mut self) -> Option<DeviceKey> {
        let key = DeviceKey {
            id: self.u32()?,
            serial: self.u64()?,
        };
        key.valid().then_some(key)
    }
    fn optional<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        if self.boolean()? {
            read(self).map(Some)
        } else {
            Some(None)
        }
    }
    fn label(&mut self) -> Option<String> {
        let n = usize::from(self.u8()?);
        if n == 0 || n > MAX_LABEL_BYTES {
            return None;
        }
        let s = std::str::from_utf8(self.take(n)?).ok()?;
        s.chars().all(allowed_label_char).then(|| s.to_owned())
    }
    fn secret(&mut self) -> Option<Option<Secret>> {
        let len = usize::from(self.u8()?);
        if len == 0 {
            return Some(None);
        }
        Secret::new(self.take(len)?).map(Some)
    }
    fn net_key(&mut self) -> Option<NetworkKey> {
        let v = self.u64()?;
        (v != 0).then_some(NetworkKey(v))
    }
    fn radio_kind(&mut self) -> Option<Option<RadioKind>> {
        let n = self.u8()?;
        if n == 0 {
            Some(None)
        } else {
            RadioKind::decode(n).map(Some)
        }
    }
    fn radio_action(&mut self) -> Option<RadioAction> {
        Some(match RadioKind::decode(self.u8()?)? {
            RadioKind::WifiPower => RadioAction::Wifi(WifiAction::Power(self.boolean()?)),
            RadioKind::WifiScan => RadioAction::Wifi(WifiAction::Scan),
            RadioKind::WifiJoin => RadioAction::Wifi(WifiAction::Join(self.net_key()?)),
            RadioKind::WifiRememberJoin => RadioAction::Wifi(WifiAction::RememberJoin(self.net_key()?)),
            RadioKind::WifiDisconnect => RadioAction::Wifi(WifiAction::Disconnect),
            RadioKind::BluetoothPower => {
                RadioAction::Bluetooth(BluetoothAction::Power(self.boolean()?))
            }
            RadioKind::BluetoothScan => RadioAction::Bluetooth(BluetoothAction::Scan),
            RadioKind::BluetoothPair => {
                RadioAction::Bluetooth(BluetoothAction::Pair(self.net_key()?))
            }
            RadioKind::BluetoothConnect => {
                RadioAction::Bluetooth(BluetoothAction::Connect(self.net_key()?))
            }
            RadioKind::BluetoothDisconnect => {
                RadioAction::Bluetooth(BluetoothAction::Disconnect(self.net_key()?))
            }
        })
    }
    fn radio_state(&mut self) -> Option<RadioState> {
        Some(match self.u8()? {
            0 => RadioState::Unknown,
            1 => RadioState::ServiceUnavailable,
            2 => RadioState::NoAdapter,
            3 => RadioState::HardwareBlocked,
            4 => RadioState::Disabled,
            5 => RadioState::Disconnected,
            6 => RadioState::Connecting,
            7 => RadioState::Connected,
            _ => return None,
        })
    }
    fn wifi_list(&mut self) -> Option<Vec<WifiNetwork>> {
        let n = usize::from(self.u8()?);
        if n > MAX_NETWORKS {
            return None;
        }
        let mut list = Vec::<WifiNetwork>::with_capacity(n);
        for _ in 0..n {
            let key = self.net_key()?;
            if list.iter().any(|row| row.key == key) {
                return None;
            }
            let label = self.label()?;
            let signal = self.optional(Self::level)?;
            let security = match self.u8()? {
                0 => WifiSecurity::Open,
                1 => WifiSecurity::Personal,
                2 => WifiSecurity::Unsupported,
                _ => return None,
            };
            list.push(WifiNetwork {
                key,
                label,
                signal,
                security,
                saved: self.boolean()?,
                active: self.boolean()?,
                joinable: self.boolean()?,
            });
        }
        Some(list)
    }
    fn bt_list(&mut self) -> Option<Vec<BluetoothDevice>> {
        let n = usize::from(self.u8()?);
        if n > MAX_NETWORKS {
            return None;
        }
        let mut list = Vec::<BluetoothDevice>::with_capacity(n);
        for _ in 0..n {
            let key = self.net_key()?;
            if list.iter().any(|row| row.key == key) {
                return None;
            }
            list.push(BluetoothDevice {
                key,
                label: self.label()?,
                paired: self.boolean()?,
                connected: self.boolean()?,
                pairable: self.boolean()?,
                connectable: self.boolean()?,
            });
        }
        Some(list)
    }
    fn pair_prompt(&mut self) -> Option<PairPrompt> {
        let token = self.u64()?;
        if token == 0 {
            return None;
        }
        let device = self.net_key()?;
        let kind = match self.u8()? {
            1 => PairPromptKind::EnterPin,
            2 => PairPromptKind::EnterPasskey,
            3 => {
                let v = self.u32()?;
                if v > 999999 {
                    return None;
                }
                PairPromptKind::ConfirmPasskey(v)
            }
            4 => PairPromptKind::ConfirmDevice,
            5 => {
                let v = self.u32()?;
                if v > 999999 {
                    return None;
                }
                PairPromptKind::DisplayPasskey(v)
            }
            6 => {
                let pin = self.label()?;
                if pin.len() > 16 || !pin.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    return None;
                }
                PairPromptKind::DisplayPin(pin)
            }
            _ => return None,
        };
        Some(PairPrompt {
            token,
            device,
            kind,
        })
    }
    fn radio(&mut self) -> Option<RadioSnapshot> {
        let enabled = self.optional(Self::boolean)?;
        let state = self.radio_state()?;
        let current = self.optional(Self::net_key)?;
        let caps = self.u8()?;
        if caps & !31 != 0 {
            return None;
        }
        let networks = self.optional(Self::wifi_list)?;
        let wifi = WifiSnapshot {
            enabled,
            state,
            current,
            networks,
            capabilities: WifiCapabilities {
                power: caps & 1 != 0,
                scan: caps & 2 != 0,
                join: caps & 4 != 0,
                disconnect: caps & 8 != 0,
                remember: caps & 16 != 0,
            },
        };
        let enabled = self.optional(Self::boolean)?;
        let state = self.radio_state()?;
        let caps = self.u8()?;
        if caps & !31 != 0 {
            return None;
        }
        let devices = self.optional(Self::bt_list)?;
        let bluetooth = BluetoothSnapshot {
            enabled,
            state,
            devices,
            capabilities: BluetoothCapabilities {
                power: caps & 1 != 0,
                scan: caps & 2 != 0,
                pair: caps & 4 != 0,
                connect: caps & 8 != 0,
                disconnect: caps & 16 != 0,
            },
        };
        Some(RadioSnapshot {
            wifi,
            bluetooth,
            pending: self.radio_kind()?,
            failed: self.radio_kind()?,
            prompt: self.optional(Self::pair_prompt)?,
        })
    }
    fn endpoint(&mut self) -> Option<Endpoint> {
        Some(Endpoint {
            key: self.optional(Self::key)?,
            name: self.optional(Self::label)?,
            volume_percent: self.optional(|r| {
                let n = r.u16()?;
                (n <= 1000).then_some(n)
            })?,
            muted: self.optional(Self::boolean)?,
        })
    }
    fn devices(&mut self) -> Option<Vec<Device>> {
        let n = usize::from(self.u8()?);
        if n > MAX_DEVICES {
            return None;
        }
        let mut list = Vec::<Device>::with_capacity(n);
        for _ in 0..n {
            let key = self.key()?;
            let label = self.label()?;
            if list.iter().any(|prior| prior.key == key) {
                return None;
            }
            list.push(Device { key, label });
        }
        Some(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slider_lease_wire_roundtrips_only_levels_and_ordered_nonzero_ids() {
        for command in [
            Command::SliderBegin {
                kind: LevelKind::OutputVolume,
                value: 70,
            },
            Command::SliderUpdate {
                lease: 1,
                value: 43,
            },
            Command::SliderEnd {
                lease: 1,
                value: 100,
            },
            Command::SliderCancel { lease: 1 },
        ] {
            let request = Request {
                sequence: 2,
                generation: 5,
                command,
            };
            let packet = request.encode();
            assert_eq!(Request::decode(&packet).as_ref(), Some(&request));
            assert!(Snapshot::decode(&packet).is_none());
            assert!(Request::decode(&packet[..packet.len() - 1]).is_none());
        }
        for command in [
            Command::SliderUpdate {
                lease: 0,
                value: 25,
            },
            Command::SliderEnd {
                lease: 2,
                value: 30,
            },
            Command::SliderCancel { lease: 9 },
            Command::SliderBegin {
                kind: LevelKind::InputVolume,
                value: 101,
            },
        ] {
            assert!(
                Request::decode(
                    &Request {
                        sequence: 2,
                        generation: 5,
                        command
                    }
                    .encode()
                )
                .is_none()
            );
        }
        assert!(
            Request::decode(
                &Request {
                    sequence: 2,
                    generation: 0,
                    command: Command::SliderBegin {
                        kind: LevelKind::Brightness,
                        value: 0
                    }
                }
                .encode()
            )
            .is_none()
        );
        let mut snap = Snapshot {
            busy: true,
            pending: Some(Kind::Brightness),
            slider: Some(SliderLease {
                id: 7,
                kind: LevelKind::Brightness,
                ending: false,
            }),
            ..Default::default()
        };
        assert_eq!(
            Snapshot::decode(&snap.encode().unwrap()),
            Some(snap.clone())
        );
        snap.pending = Some(Kind::OutputMute);
        assert!(snap.encode().is_none());
        assert_eq!(LevelKind::Brightness.normalize(0), 5);
    }
    #[test]
    fn private_radio_wire_is_directional_bounded_and_redacted() {
        let request = Request {
            sequence: 2,
            generation: 7,
            command: Command::Radio(RadioRequest {
                action: RadioAction::Wifi(WifiAction::Join(NetworkKey(44))),
                confirmed: true,
                secret: Secret::new(b"private-pass"),
            }),
        };
        let packet = request.encode();
        assert_eq!(Request::decode(&packet).as_ref(), Some(&request));
        assert!(!format!("{request:?}").contains("private-pass"));
        assert!(Snapshot::decode(&packet).is_none());
        assert!(Request::decode(&packet[..packet.len() - 1]).is_none());
        let persistent=Request{sequence:9,generation:7,command:Command::Radio(RadioRequest{
            action:RadioAction::Wifi(WifiAction::RememberJoin(NetworkKey(44))),confirmed:true,
            secret:Secret::new(b"private-pass"),
        })};
        let packet=persistent.encode();
        assert_eq!(Request::decode(&packet).as_ref(),Some(&persistent));
        assert!(!format!("{persistent:?}").contains("private-pass"));
        let malformed = Request {
            sequence: 3,
            generation: 0,
            command: Command::PairReply(PairResponse {
                token: 1,
                accepted: true,
                secret: None,
            }),
        };
        assert!(Request::decode(&malformed.encode()).is_none());
        let invalid = Request {
            sequence: 4,
            generation: 8,
            command: Command::PairReply(PairResponse {
                token: 1,
                accepted: false,
                secret: Secret::new(b"135790"),
            }),
        };
        assert!(Request::decode(&invalid.encode()).is_none());
        let mut bytes = [7u8; 32];
        wipe(&mut bytes);
        assert_eq!(bytes, [0; 32]);
    }
    #[test]
    fn radio_wire_roundtrip_preserves_exact_snapshot_and_prompt() {
        let mut snap = Snapshot {
            busy: true,
            ..Default::default()
        };
        snap.radio.wifi = WifiSnapshot {
            enabled: Some(true),
            state: RadioState::Connected,
            current: Some(NetworkKey(1)),
            networks: Some(vec![WifiNetwork {
                key: NetworkKey(1),
                label: "QA home".into(),
                signal: Some(82),
                security: WifiSecurity::Personal,
                saved: true,
                active: true,
                joinable: true,
            }]),
            capabilities: WifiCapabilities {
                power: true,
                scan: true,
                join: true,
                disconnect: true,
                remember: true,
            },
        };
        snap.radio.bluetooth = BluetoothSnapshot {
            enabled: Some(true),
            state: RadioState::Disconnected,
            devices: Some(vec![BluetoothDevice {
                key: NetworkKey(2),
                label: "QA Device".into(),
                paired: false,
                connected: false,
                pairable: true,
                connectable: false,
            }]),
            capabilities: BluetoothCapabilities {
                power: true,
                scan: true,
                pair: true,
                connect: false,
                disconnect: false,
            },
        };
        snap.radio.pending = Some(RadioKind::BluetoothPair);
        snap.radio.prompt = Some(PairPrompt {
            token: 19,
            device: NetworkKey(2),
            kind: PairPromptKind::ConfirmPasskey(123456),
        });
        let bytes = snap.encode().unwrap();
        assert_eq!(Snapshot::decode(&bytes), Some(snap.clone()));
        assert!(!format!("{snap:?}").contains("123456"));
        assert!(!format!("{snap:?}").contains("QA home"));
        snap.radio.pending = None;
        assert!(Snapshot::decode(&snap.encode().unwrap()).is_none());
    }
    #[test]
    fn requests_are_typed_bounded_and_directional() {
        let key = DeviceKey { id: 12, serial: 55 };
        for action in [
            Action::OutputVolume(80),
            Action::InputVolume(20),
            Action::OutputMute(true),
            Action::InputMute(false),
            Action::Brightness(7),
            Action::OutputDevice(key),
            Action::InputDevice(key),
        ] {
            let request = Request {
                sequence: 1,
                generation: 2,
                command: Command::Set(action),
            };
            assert_eq!(Request::decode(&request.encode()).as_ref(), Some(&request));
            assert!(Snapshot::decode(&request.encode()).is_none());
            assert!(Request::decode(&request.encode()[..request.encode().len() - 1]).is_none());
        }
        let request = Request {
            sequence: 1,
            generation: 0,
            command: Command::Set(Action::OutputVolume(50)),
        };
        assert!(Request::decode(&request.encode()).is_none());
        let request = Request {
            sequence: 1,
            generation: 1,
            command: Command::Set(Action::OutputVolume(101)),
        };
        assert!(Request::decode(&request.encode()).is_none());
    }

    #[test]
    fn display_commands_roundtrip_and_protocol_rejects_stale_shapes(){
        use crate::display_ipc::{DisplayConfig,DisplayRequest,DisplayLayout,DisplayPlacement,MAX_HEADS};
        let config=DisplayConfig{output:1,mode:2,scale_percent:125};
        let mut placements=[None;MAX_HEADS];
        placements[0]=Some(DisplayPlacement{config,x:0,y:0});
        let layout=DisplayLayout{primary:1,extended:false,placements};
        for action in [DisplayRequest::Apply{topology:7,config},DisplayRequest::Keep{token:8},DisplayRequest::Revert{token:9},DisplayRequest::ApplyLayout{topology:7,layout}]{
            let request=Request{sequence:10,generation:4,command:Command::Display(action)};
            let bytes=request.encode();
            assert_eq!(Request::decode(&bytes),Some(request));
            let mut old=bytes.to_vec();old[2]=5;assert!(Request::decode(&old).is_none());
            assert!(Request::decode(&bytes[..bytes.len()-1]).is_none());
        }
        let stale=Request{sequence:1,generation:0,command:Command::Display(DisplayRequest::Apply{topology:7,config})};
        assert!(Request::decode(&stale.encode()).is_none());
    }

    #[test]
    fn snapshot_roundtrip_and_names_are_bounded() {
        let key = DeviceKey { id: 3, serial: 33 };
        let snap = Snapshot {
            generation: 42,
            capabilities: Capabilities::all(),
            pending: Some(Kind::InputDevice),
            busy: true,
            failed: None,
            ack: Some(Ack {
                sequence: 5,
                status: AckStatus::Confirmed,
            }),
            radio: Default::default(),
            display: Default::default(),
            slider: None,
            audio: AudioState {
                output: Some(Endpoint {
                    key: Some(key),
                    name: Some("Динамики".into()),
                    volume_percent: Some(123),
                    muted: Some(false),
                }),
                outputs: Some(vec![Device {
                    key,
                    label: "Динамики".into(),
                }]),
                brightness: Some(72),
                ..Default::default()
            },
        };
        let bytes = snap.encode().unwrap();
        assert_eq!(Snapshot::decode(&bytes), Some(snap));
        assert!(Request::decode(&bytes).is_none());
        let mut bad = bytes.clone();
        bad.push(0);
        assert!(Snapshot::decode(&bad).is_none());
    }

    #[test]
    fn available_and_confirmed_are_separate_authoritative_checks() {
        let key = DeviceKey { id: 3, serial: 33 };
        let state = AudioState {
            output: Some(Endpoint {
                key: Some(key),
                volume_percent: Some(45),
                ..Default::default()
            }),
            outputs: Some(vec![Device {
                key,
                label: "Output".into(),
            }]),
            ..Default::default()
        };
        assert!(Action::OutputVolume(50).available(&state));
        assert!(!Action::OutputVolume(50).confirmed(&state));
        assert!(Action::OutputDevice(key).confirmed(&state));
        assert!(!Action::OutputDevice(DeviceKey { id: 3, serial: 34 }).available(&state));
        assert!(!Action::InputMute(false).available(&state));
    }
}
