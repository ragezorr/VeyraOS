//! Single bounded off-loop worker for Control Center and owned Settings.
//! Published data comes only from service getters/readback; the caller's
//! exact presented revision is required before any native setter runs.
use crate::{
    audio_brightness, audio_devices::Reading, bluetooth_devices, network_fixture, radio_controls,
    wifi_control,
};
use std::{
    io::{self, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};
use veyra_shell::{ControlKind, ControlPopupData};
use veyra_ui::network_ipc::*;
use veyra_ui::system_control_ipc::{
    Action, AudioState, Capabilities, Device, DeviceKey, Endpoint, Kind, LevelKind,
};

#[path = "slider_worker.rs"]
mod slider_worker;
use slider_worker::{Mailbox, Slot as SliderSlot};
pub(crate) const SOUND: u8 = 1;
pub(crate) const BRIGHTNESS: u8 = 2;
pub(crate) const RADIOS: u8 = 4;
pub(crate) const WIFI: u8 = 8;
pub(crate) const BLUETOOTH: u8 = 16;
pub(crate) const CONTROL_CENTER: u8 = SOUND | BRIGHTNESS | RADIOS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Intent {
    Wifi(bool),
    Bluetooth(bool),
    Audio(Action),
    Radio(RadioAction),
}
impl Intent {
    pub fn action(self) -> Option<Action> {
        match self {
            Self::Audio(a) => Some(a),
            _ => None,
        }
    }
    pub fn kind(self) -> Option<ControlKind> {
        match self {
            Self::Wifi(_) => Some(ControlKind::Wifi),
            Self::Bluetooth(_) => Some(ControlKind::Bluetooth),
            Self::Audio(Action::Brightness(_)) => Some(ControlKind::Brightness),
            Self::Audio(Action::OutputVolume(_)) => Some(ControlKind::Volume),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Wifi(_) => "wifi",
            Self::Bluetooth(_) => "bluetooth",
            Self::Radio(action) => action.name(),
            _ => self.action().map_or("unknown", |a| a.kind().name()),
        }
    }
    fn domain(self) -> u8 {
        match self {
            Self::Wifi(_) | Self::Bluetooth(_) => RADIOS,
            Self::Radio(RadioAction::Wifi(_)) => WIFI,
            Self::Radio(RadioAction::Bluetooth(_)) => BLUETOOTH,
            Self::Audio(Action::Brightness(_)) => BRIGHTNESS,
            _ => SOUND,
        }
    }
    fn available(self, snapshot: &Snapshot) -> bool {
        match self {
            Self::Wifi(_) => snapshot.data.wifi.is_some(),
            Self::Bluetooth(_) => snapshot.data.bluetooth.is_some(),
            Self::Radio(action) => action.available(&snapshot.radio),
            _ => self.action().is_some_and(|action| {
                snapshot.capabilities.allows(action.kind()) && action.available(&snapshot.audio)
            }),
        }
    }
    fn confirmed(self, before: &AudioState, next: &Snapshot) -> bool {
        match self {
            Self::Wifi(v) => next.data.wifi == Some(v),
            Self::Bluetooth(v) => next.data.bluetooth == Some(v),
            Self::Radio(action) => action.confirmed(&next.radio),
            _ => self.action().is_some_and(|action| {
                let same_target = match action.kind() {
                    Kind::OutputVolume | Kind::OutputMute => before
                        .output
                        .as_ref()
                        .and_then(|e| e.key)
                        .is_some_and(|key| {
                            next.audio.output.as_ref().and_then(|e| e.key) == Some(key)
                        }),
                    Kind::InputVolume | Kind::InputMute => before
                        .input
                        .as_ref()
                        .and_then(|e| e.key)
                        .is_some_and(|key| {
                            next.audio.input.as_ref().and_then(|e| e.key) == Some(key)
                        }),
                    _ => true,
                };
                same_target && action.confirmed(&next.audio)
            }),
        }
    }
    fn trace(self) {
        match self {
            Self::Wifi(_) | Self::Bluetooth(_) => {
                eprintln!("control intent {self:?}")
            }
            Self::Audio(action) => eprintln!("control intent kind={}", action.kind().name()),
            Self::Radio(action) => eprintln!("control intent kind={}", action.name()),
        }
    }
}

#[derive(Clone, Default, Eq, PartialEq)]
pub(crate) struct Snapshot {
    pub data: ControlPopupData,
    pub audio: AudioState,
    pub radio: RadioSnapshot,
    pub capabilities: Capabilities,
    pub revision: u64,
    pub read_mask: u8,
    pub refresh_ticket: u64,
    pub completed: u64,
    pub completed_ok: bool,
}

struct Request {
    sequence: u64,
    revision: u64,
    intent: Intent,
    radio: Option<RadioRequest>,
}
pub(crate) struct Monitor {
    state: Arc<Mutex<Snapshot>>,
    interest: Arc<AtomicU8>,
    refresh: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    worker: Thread,
    reader: UnixStream,
    requests: SyncSender<Request>,
    radio_owner: Arc<AtomicU64>,
    pair_replies: SyncSender<PairResponse>,
    sliders: SliderSlot,
}

enum Mode {
    ReadOnly,
    AudioLive,
    NetworkLive,
    AllLive,
    Live,
    Fixture(Box<Fixture>),
}
struct Fixture {
    data: ControlPopupData,
    audio: AudioState,
    output_levels: [(u16, bool); 2],
    input_levels: [(u16, bool); 2],
    failure: u32,
    delay_ms: u64,
    writable: bool,
    audio_only: bool,
    network: bool,
    stale: u32,
    slider_stale: u32,
    radio: RadioSnapshot,
}
fn mask(value: &str) -> u32 {
    value.split(',').fold(0, |bits, word| {
        bits | match word {
            "wifi" => 1,
            "bluetooth" => 2,
            "brightness" => 4,
            "volume" | "output-volume" => 8,
            "input-volume" => 16,
            "output-mute" => 32,
            "input-mute" => 64,
            "output-device" => 128,
            "input-device" => 256,
            "wifi-power" => 1 << 9,
            "wifi-scan" => 1 << 10,
            "wifi-join" => 1 << 11,
            "wifi-disconnect" => 1 << 12,
            "bluetooth-power" => 1 << 13,
            "bluetooth-scan" => 1 << 14,
            "bluetooth-pair" => 1 << 15,
            "bluetooth-connect" => 1 << 16,
            "bluetooth-disconnect" => 1 << 17,
            _ => 0,
        }
    })
}
fn fixture_flag(intent: Intent) -> u32 {
    mask(intent.name())
}
fn device(id: u32, serial: u64, label: &str) -> Device {
    Device {
        key: DeviceKey { id, serial },
        label: label.into(),
    }
}
fn endpoint(device: &Device, levels: (u16, bool), volume: bool, mute: bool) -> Endpoint {
    Endpoint {
        key: Some(device.key),
        name: Some(device.label.clone()),
        volume_percent: volume.then_some(levels.0),
        muted: mute.then_some(levels.1),
    }
}
impl Fixture {
    fn new(
        unavailable: u32,
        failure: u32,
        delay_ms: u64,
        writable: bool,
        audio_only: bool,
    ) -> Self {
        let outputs = vec![
            device(101, 1001, "QA Speakers"),
            device(102, 1002, "QA Headphones"),
        ];
        let inputs = vec![
            device(201, 2001, "QA Microphone"),
            device(202, 2002, "QA USB Mic"),
        ];
        let output_levels = [(55, false), (42, false)];
        let input_levels = [(35, false), (28, true)];
        Self {
            data: ControlPopupData {
                wifi: (unavailable & 1 == 0).then_some(true),
                bluetooth: (unavailable & 2 == 0).then_some(false),
                ..Default::default()
            },
            audio: AudioState {
                output: Some(endpoint(
                    &outputs[0],
                    output_levels[0],
                    unavailable & 8 == 0,
                    unavailable & 32 == 0,
                )),
                input: Some(endpoint(
                    &inputs[0],
                    input_levels[0],
                    unavailable & 16 == 0,
                    unavailable & 64 == 0,
                )),
                outputs: (unavailable & 128 == 0).then_some(outputs),
                inputs: (unavailable & 256 == 0).then_some(inputs),
                brightness: (unavailable & 4 == 0).then_some(72),
            },
            output_levels,
            input_levels,
            failure,
            delay_ms,
            writable,
            audio_only,
            network: false,
            stale: 0,
            slider_stale: 0,
            radio: Default::default(),
        }
    }
    fn set(&mut self, intent: Intent) -> bool {
        if self.delay_ms != 0 {
            thread::sleep(Duration::from_millis(self.delay_ms));
        }
        if self.failure & fixture_flag(intent) != 0 {
            return false;
        }
        match intent {
            Intent::Wifi(v) => {
                if self.data.wifi.is_none() {
                    return false;
                }
                self.data.wifi = Some(v);
            }
            Intent::Bluetooth(v) => {
                if self.data.bluetooth.is_none() {
                    return false;
                }
                self.data.bluetooth = Some(v);
            }
            _ => {
                let Some(action) = intent.action() else {
                    return false;
                };
                if !action.available(&self.audio) {
                    return false;
                }
                match action {
                    Action::Brightness(v) => self.audio.brightness = Some(v.clamp(5, 100)),
                    Action::OutputVolume(v) => {
                        let Some(e) = self.audio.output.as_mut() else {
                            return false;
                        };
                        e.volume_percent = Some(u16::from(v.min(100)));
                        let idx = usize::from(e.key.is_some_and(|k| k.id == 102));
                        self.output_levels[idx].0 = u16::from(v.min(100));
                    }
                    Action::InputVolume(v) => {
                        let Some(e) = self.audio.input.as_mut() else {
                            return false;
                        };
                        e.volume_percent = Some(u16::from(v.min(100)));
                        let idx = usize::from(e.key.is_some_and(|k| k.id == 202));
                        self.input_levels[idx].0 = u16::from(v.min(100));
                    }
                    Action::OutputMute(v) => {
                        let Some(e) = self.audio.output.as_mut() else {
                            return false;
                        };
                        e.muted = Some(v);
                        self.output_levels[usize::from(e.key.is_some_and(|k| k.id == 102))].1 = v;
                    }
                    Action::InputMute(v) => {
                        let Some(e) = self.audio.input.as_mut() else {
                            return false;
                        };
                        e.muted = Some(v);
                        self.input_levels[usize::from(e.key.is_some_and(|k| k.id == 202))].1 = v;
                    }
                    Action::OutputDevice(key) => {
                        let Some((idx, d)) =
                            self.audio.outputs.as_ref().and_then(|list| {
                                list.iter().enumerate().find(|(_, d)| d.key == key)
                            })
                        else {
                            return false;
                        };
                        let volume = self
                            .audio
                            .output
                            .as_ref()
                            .is_some_and(|e| e.volume_percent.is_some());
                        let mute = self
                            .audio
                            .output
                            .as_ref()
                            .is_some_and(|e| e.muted.is_some());
                        self.audio.output =
                            Some(endpoint(d, self.output_levels[idx], volume, mute));
                    }
                    Action::InputDevice(key) => {
                        let Some((idx, d)) =
                            self.audio.inputs.as_ref().and_then(|list| {
                                list.iter().enumerate().find(|(_, d)| d.key == key)
                            })
                        else {
                            return false;
                        };
                        let volume = self
                            .audio
                            .input
                            .as_ref()
                            .is_some_and(|e| e.volume_percent.is_some());
                        let mute = self.audio.input.as_ref().is_some_and(|e| e.muted.is_some());
                        self.audio.input = Some(endpoint(d, self.input_levels[idx], volume, mute));
                    }
                }
            }
        }
        true
    }
}

impl Mode {
    fn from_env() -> Option<Self> {
        let kind = std::env::var("VEYRA_SYSTEM_CONTROLS");
        let test = std::env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1");
        if test || kind.as_deref() == Ok("fixture") {
            // Existing isolated fixture gate: absolutely no native setters
            // or getters can run in nested Xvfb tests.
            if cfg!(debug_assertions)
                && test
                && kind.as_deref() == Ok("fixture")
                && std::env::var_os("DISPLAY").is_some()
                && std::env::var_os("WAYLAND_DISPLAY").is_none()
                && std::env::var_os("WAYLAND_SOCKET").is_none()
            {
                let mut fixture = Fixture::new(
                    mask(
                        &std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_UNAVAILABLE")
                            .unwrap_or_default(),
                    ),
                    mask(&std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_FAIL").unwrap_or_default()),
                    std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_DELAY_MS")
                        .ok()
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(0)
                        .min(1000),
                    std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_READONLY").as_deref() != Ok("1"),
                    std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_AUDIO_ONLY").as_deref() == Ok("1"),
                );
                fixture.network =
                    std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_NETWORK").as_deref() == Ok("1");
                fixture.slider_stale = mask(
                    &std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_SLIDER_STALE")
                        .unwrap_or_default(),
                );
                if fixture.network {
                    fixture.radio =
                        network_fixture::initial(fixture.data.wifi, fixture.data.bluetooth);
                    fixture.radio.wifi.capabilities.remember=std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_REMEMBER").as_deref()==Ok("1") && fixture.radio.wifi.enabled==Some(true);
                    if std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_LONG_SSID").as_deref()
                        == Ok("1")
                    {
                        // Only reached within the existing debug + isolated
                        // Xvfb + explicit synthetic network fixture gate.
                        network_fixture::use_long_ssid(&mut fixture.radio);
                    }
                    fixture.stale = mask(
                        &std::env::var("VEYRA_SYSTEM_CONTROLS_FIXTURE_STALE").unwrap_or_default(),
                    );
                }
                return Some(Self::Fixture(Box::new(fixture)));
            }
            return None;
        }
        Some(match kind.as_deref() {
            Ok("live") => Self::Live,
            Ok("audio-live") => Self::AudioLive,
            Ok("network-live") => Self::NetworkLive,
            Ok("all-live") => Self::AllLive,
            _ => Self::ReadOnly,
        })
    }
    fn audio_writable(&self) -> bool {
        match self {
            Self::Live | Self::AudioLive | Self::AllLive => true,
            Self::ReadOnly | Self::NetworkLive => false,
            Self::Fixture(f) => f.writable && !f.network,
        }
    }
    fn radio_writable(&self) -> bool {
        match self {
            Self::Live => true,
            Self::Fixture(f) => f.writable && !f.audio_only && !f.network,
            _ => false,
        }
    }
    fn network_writable(&self) -> bool {
        match self {
            Self::NetworkLive | Self::AllLive => true,
            Self::Fixture(f) => f.writable && f.network,
            _ => false,
        }
    }
    fn detailed_radio(&self) -> bool {
        match self {
            Self::Fixture(f) => f.network,
            Self::Live => false,
            _ => true,
        }
    }
    fn permits(&self, action: Intent) -> bool {
        match action {
            Intent::Wifi(_) | Intent::Bluetooth(_) => self.radio_writable(),
            Intent::Radio(_) => self.network_writable(),
            _ => self.audio_writable(),
        }
    }
    fn read_audio(&self) -> Reading {
        if let Self::Fixture(f) = self {
            let mut reading = Reading::default();
            reading.state = f.audio.clone();
            reading.state.brightness = None;
            reading
        } else {
            audio_brightness::read_audio()
        }
    }
    fn read_brightness_authority(&self) -> audio_brightness::BrightnessReading {
        if let Self::Fixture(f) = self {
            let mut value = audio_brightness::BrightnessReading::default();
            value.percent = f.audio.brightness;
            value
        } else {
            audio_brightness::read_brightness_authority()
        }
    }
    fn restrict_brightness(
        &self,
        snapshot: &mut Snapshot,
        b: &audio_brightness::BrightnessReading,
    ) {
        if !matches!(self, Self::Fixture(_)) && !b.can_adjust() {
            snapshot.capabilities.remove(Kind::Brightness);
            snapshot.data.write_mask &= !ControlKind::Brightness.bit();
        }
    }
    fn apply_slider(
        &mut self,
        kind: LevelKind,
        value: u8,
        audio: &mut Reading,
        brightness: &mut audio_brightness::BrightnessReading,
        alive: &dyn Fn() -> bool,
    ) -> bool {
        if !self.audio_writable() || !alive() {
            return false;
        }
        if let Self::Fixture(f) = self {
            // Cancellation before synthetic dispatch cannot mutate even fixture
            // state; this also makes delayed/coalescing QA deterministic.
            let until = Instant::now() + Duration::from_millis(f.delay_ms);
            while Instant::now() < until {
                if !alive() {
                    return false;
                }
                thread::sleep(Duration::from_millis(5));
            }
            if !alive() {
                return false;
            }
            let same = match kind {
                LevelKind::OutputVolume => {
                    f.audio
                        .output
                        .as_ref()
                        .and_then(|e| e.key)
                        .is_some_and(|key| {
                            audio.state.output.as_ref().and_then(|e| e.key) == Some(key)
                        })
                }
                LevelKind::InputVolume => f
                    .audio
                    .input
                    .as_ref()
                    .and_then(|e| e.key)
                    .is_some_and(|key| audio.state.input.as_ref().and_then(|e| e.key) == Some(key)),
                LevelKind::Brightness => f.audio.brightness.is_some(),
            };
            if !same {
                return false;
            }
            let old_speaker = f.audio.output.as_ref().and_then(|e| e.volume_percent);
            if kind == LevelKind::OutputVolume
                && (value == 0 || old_speaker == Some(0))
                && f.audio.output.as_ref().and_then(|e| e.muted).is_none()
            {
                return false;
            }
            let delay = f.delay_ms;
            f.delay_ms = 0;
            let ok = f.set(Intent::Audio(kind.action(value)));
            f.delay_ms = delay;
            if !ok {
                return false;
            }
            // Verified macOS 27.3 speaker slider semantics only: zero mutes,
            // and explicitly moving away from zero unmutes. A positive
            // manually muted speaker, microphone, or old one-shot API keeps
            // its existing mute value.
            if kind == LevelKind::OutputVolume
                && let Some(e) = f.audio.output.as_mut()
                && let Some(muted) = if value == 0 {
                    Some(true)
                } else if old_speaker == Some(0) {
                    Some(false)
                } else {
                    None
                }
            {
                e.muted = Some(muted);
                let idx = usize::from(e.key.is_some_and(|k| k.id == 102));
                f.output_levels[idx].1 = muted;
            }
            audio.state = f.audio.clone();
            audio.state.brightness = None;
            brightness.percent = f.audio.brightness;
            let flag = mask(kind.name());
            if f.slider_stale & flag != 0 {
                f.slider_stale &= !flag;
                match kind {
                    LevelKind::OutputVolume => {
                        if let Some(current) = f.audio.output.as_ref()
                            && let Some(devices) = f.audio.outputs.as_ref()
                            && let Some((i, other)) = devices
                                .iter()
                                .enumerate()
                                .find(|(_, d)| Some(d.key) != current.key)
                        {
                            f.audio.output = Some(endpoint(
                                other,
                                f.output_levels[i],
                                current.volume_percent.is_some(),
                                current.muted.is_some(),
                            ));
                        }
                    }
                    LevelKind::InputVolume => {
                        if let Some(current) = f.audio.input.as_ref()
                            && let Some(devices) = f.audio.inputs.as_ref()
                            && let Some((i, other)) = devices
                                .iter()
                                .enumerate()
                                .find(|(_, d)| Some(d.key) != current.key)
                        {
                            f.audio.input = Some(endpoint(
                                other,
                                f.input_levels[i],
                                current.volume_percent.is_some(),
                                current.muted.is_some(),
                            ));
                        }
                    }
                    _ => {}
                }
            }
            return true;
        }
        match kind {
            LevelKind::Brightness => {
                let Some(reading) =
                    audio_brightness::apply_drag_brightness(value, brightness, alive)
                else {
                    return false;
                };
                *brightness = reading;
                true
            }
            _ => {
                let Some(reading) =
                    audio_brightness::apply_drag_audio(kind.action(value), audio, alive)
                else {
                    return false;
                };
                *audio = reading;
                true
            }
        }
    }
    fn read_radios(&self) -> (Option<bool>, Option<bool>) {
        if let Self::Fixture(f) = self {
            (f.data.wifi, f.data.bluetooth)
        } else {
            radio_controls::read()
        }
    }
    fn set(&mut self, intent: Intent, presented: &Reading) -> bool {
        if !self.permits(intent) {
            return false;
        }
        if let Self::Fixture(f) = self {
            return f.set(intent);
        }
        match intent {
            Intent::Wifi(v) => radio_controls::set_wifi(v).is_ok(),
            Intent::Bluetooth(v) => radio_controls::set_bluetooth(v).is_ok(),
            _ => intent
                .action()
                .is_some_and(|action| audio_brightness::apply(action, presented)),
        }
    }
    fn read_wifi(&self,policy:Option<&crate::native_session::Policy>) -> wifi_control::Reading {
        if let Self::Fixture(f) = self {
            let mut reading = wifi_control::Reading::default();
            reading.state = if f.network {
                f.radio.wifi.clone()
            } else {
                WifiSnapshot {
                    enabled: f.data.wifi,
                    ..Default::default()
                }
            };
            reading
        } else {
            wifi_control::read(policy)
        }
    }
    fn read_bluetooth(&self) -> bluetooth_devices::Reading {
        if let Self::Fixture(f) = self {
            let mut reading = bluetooth_devices::Reading::default();
            reading.state = if f.network {
                f.radio.bluetooth.clone()
            } else {
                BluetoothSnapshot {
                    enabled: f.data.bluetooth,
                    ..Default::default()
                }
            };
            reading
        } else {
            bluetooth_devices::read()
        }
    }
    #[allow(clippy::too_many_arguments)] // exact private authority, cancellable owner and bounded prompt channel
    fn set_radio(
        &mut self,
        request: RadioRequest,
        wifi: &wifi_control::Reading,
        bluetooth: &bluetooth_devices::Reading,
        alive: &dyn Fn() -> bool,
        prompt: &mut dyn FnMut(PairPrompt) -> Option<PairResponse>,
        token: u64,
        policy:Option<&crate::native_session::Policy>,
    ) -> bool {
        if !self.network_writable() || !alive() {
            return false;
        }
        if let Self::Fixture(f) = self {
            if f.delay_ms > 0 {
                let deadline = Instant::now() + Duration::from_millis(f.delay_ms);
                while Instant::now() < deadline {
                    if !alive() {
                        return false;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
            let flag = fixture_flag(Intent::Radio(request.action));
            if f.failure & flag != 0 {
                return false;
            }
            if f.stale & flag != 0 {
                f.stale &= !flag;
                network_fixture::replace_target(&mut f.radio, request.action);
                return false;
            }
            return network_fixture::apply(&mut f.radio, &request, alive, prompt, token);
        }
        match request.action {
            RadioAction::Wifi(action) => wifi_control::apply(
                action,
                request.confirmed,
                request.secret.as_ref(),
                wifi,
                alive,
                policy,
            ),
            RadioAction::Bluetooth(action) => bluetooth_devices::apply(
                action,
                request.confirmed,
                request.secret.as_ref(),
                bluetooth,
                alive,
                prompt,
            ),
        }
    }
    fn capabilities(&self, audio: &AudioState) -> Capabilities {
        let mut caps = Capabilities::default();
        if !self.audio_writable() {
            return caps;
        }
        let output = audio.output.as_ref().filter(|e| e.key.is_some());
        let input = audio.input.as_ref().filter(|e| e.key.is_some());
        for (kind, available) in [
            (
                Kind::OutputVolume,
                output.is_some_and(|e| e.volume_percent.is_some()),
            ),
            (
                Kind::InputVolume,
                input.is_some_and(|e| e.volume_percent.is_some()),
            ),
            (Kind::OutputMute, output.is_some_and(|e| e.muted.is_some())),
            (Kind::InputMute, input.is_some_and(|e| e.muted.is_some())),
            (Kind::Brightness, audio.brightness.is_some()),
            (
                Kind::OutputDevice,
                audio.outputs.as_ref().is_some_and(|d| !d.is_empty()),
            ),
            (
                Kind::InputDevice,
                audio.inputs.as_ref().is_some_and(|d| !d.is_empty()),
            ),
        ] {
            if available {
                caps.insert(kind);
            }
        }
        caps
    }
    fn update_shell(&self, snapshot: &mut Snapshot) {
        if !self.network_writable() {
            snapshot.radio.wifi.capabilities = Default::default();
            snapshot.radio.bluetooth.capabilities = Default::default();
        }
        if self.detailed_radio() {
            snapshot.data.wifi = snapshot.radio.wifi.enabled;
            snapshot.data.bluetooth = snapshot.radio.bluetooth.enabled;
        }
        snapshot.capabilities = self.capabilities(&snapshot.audio);
        snapshot.data.brightness = snapshot.audio.brightness;
        snapshot.data.volume = snapshot
            .audio
            .output
            .as_ref()
            .and_then(|e| e.volume_percent)
            .map(|v| v.min(100) as u8);
        snapshot.data.muted = snapshot.audio.output.as_ref().and_then(|e| e.muted) == Some(true);
        snapshot.data.writable = false;
        snapshot.data.write_mask = 0;
        if self.radio_writable() {
            if snapshot.data.wifi.is_some() {
                snapshot.data.write_mask |= ControlKind::Wifi.bit();
            }
            if snapshot.data.bluetooth.is_some() {
                snapshot.data.write_mask |= ControlKind::Bluetooth.bit();
            }
        }
        if snapshot.capabilities.allows(Kind::OutputVolume) {
            snapshot.data.write_mask |= ControlKind::Volume.bit();
        }
        if snapshot.capabilities.allows(Kind::Brightness) {
            snapshot.data.write_mask |= ControlKind::Brightness.bit();
        }
    }
}

impl Monitor {
    pub fn start(policy:Option<crate::native_session::Policy>) -> io::Result<Option<Self>> {
        let Some(mode) = Mode::from_env() else {
            return Ok(None);
        };
        Self::start_native_mode(mode,policy).map(Some)
    }

    #[cfg(test)]
    fn start_mode(mode: Mode) -> io::Result<Self> {Self::start_native_mode(mode,None)}
    fn start_native_mode(mut mode: Mode,policy:Option<crate::native_session::Policy>) -> io::Result<Self> {
        let (reader, mut writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let (requests, incoming) = mpsc::sync_channel::<Request>(1);
        let (pair_replies, replies) = mpsc::sync_channel::<PairResponse>(1);
        let sliders: SliderSlot = Arc::new(Mutex::new(None));
        let slider_slot = sliders.clone();
        let radio_owner = Arc::new(AtomicU64::new(0));
        let owner = radio_owner.clone();
        let state = Arc::new(Mutex::new(Snapshot::default()));
        let shared = state.clone();
        let interest = Arc::new(AtomicU8::new(0));
        let polling = interest.clone();
        let refresh = Arc::new(AtomicU64::new(0));
        let forced = refresh.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let end = stop.clone();
        let trace = std::env::var("VEYRA_SYSTEM_CONTROLS_TRACE").as_deref() == Ok("1");
        let worker=thread::Builder::new().name("veyra-system-controls".into()).spawn(move||{
            let mut snapshot=Snapshot::default();
            let mut audio_reading=Reading::default();
            let mut brightness_reading=audio_brightness::BrightnessReading::default();
            let mut wifi_reading=wifi_control::Reading::default();
            let mut bluetooth_reading=bluetooth_devices::Reading::default();
            while !end.load(Ordering::Acquire){
                let start=slider_slot.lock().ok().and_then(|cell|*cell);
                if let Some(start)=start{
                    slider_worker::run(&mut mode,&slider_slot,start,&mut snapshot,&mut audio_reading,&mut brightness_reading,&shared,&mut writer,&end,trace);
                    continue;
                }
                let request=incoming.try_recv().ok();
                // Ticket loaded before interest; a matching ticket proves a
                // refresh requested after the preceding presented snapshot.
                let ticket=forced.load(Ordering::Acquire);
                let interest=polling.load(Ordering::Acquire);
                if request.is_none()&&interest==0{thread::park();continue;}
                let explicit=ticket!=snapshot.refresh_ticket;
                let mut domains=interest;
                let before=snapshot.clone();
                let action=request.map(|request|{
                    domains|=request.intent.domain();
                    let accepted=request.revision==before.revision&&mode.permits(request.intent)&&request.intent.available(&before);
                    if trace && accepted{request.intent.trace();}
                    let applied=if let Some(radio)=request.radio{
                        let seq=request.sequence;
                        let alive=||!end.load(Ordering::Acquire)&&owner.load(Ordering::Acquire)==seq;
                        // Prompt publication uses the same worker snapshot and
                        // channel. The event loop validates exact owner+token
                        // and sends replies only to this bounded callback.
                        let mut prompt=|challenge:PairPrompt|{
                            if !alive(){return None}
                            while replies.try_recv().is_ok(){}
                            snapshot.radio.prompt=Some(challenge.clone());
                            snapshot.radio.pending=Some(RadioKind::BluetoothPair);
                            snapshot.revision=snapshot.revision.saturating_add(1);
                            if let Ok(mut result)=shared.lock(){*result=snapshot.clone();}
                            let _=writer.write(&[1]);
                            if trace{eprintln!("control pairing prompt ready");}
                            let deadline=Instant::now()+Duration::from_secs(30);
                            let mut answer=None;
                            while alive()&&Instant::now()<deadline{
                                if let Ok(reply)=replies.try_recv(){
                                    if reply.valid_for(&challenge){answer=Some(reply);break}
                                }
                                thread::park_timeout(Duration::from_millis(100));
                            }
                            snapshot.radio.prompt=None;
                            snapshot.revision=snapshot.revision.saturating_add(1);
                            if let Ok(mut result)=shared.lock(){*result=snapshot.clone();}
                            let _=writer.write(&[1]);
                            answer
                        };
                        let result=accepted&&radio.valid_for(&before.radio)&&alive()&&mode.set_radio(radio,&wifi_reading,&bluetooth_reading,&alive,&mut prompt,seq,policy.as_ref());
                        let _=owner.compare_exchange(seq,0,Ordering::AcqRel,Ordering::Acquire);
                        snapshot.radio.pending=None;
                        snapshot.radio.prompt=None;
                        result
                    }else if let Intent::Audio(Action::Brightness(value))=request.intent{
                        accepted&&mode.apply_slider(LevelKind::Brightness,value,&mut audio_reading,&mut brightness_reading,&||!end.load(Ordering::Acquire))
                    }else{accepted&&mode.set(request.intent,&audio_reading)};
                    (request.sequence,request.intent,applied)
                });
                if trace&&matches!(&mode,Mode::Fixture(_)){eprintln!("control probe domains={domains}");}
                let mut authority_changed=false;
                if domains&SOUND!=0{
                    let fresh=mode.read_audio();
                    authority_changed=audio_reading!=fresh;
                    let brightness=snapshot.audio.brightness;
                    snapshot.audio=fresh.state.clone();
                    snapshot.audio.brightness=brightness;
                    audio_reading=fresh;
                }
                if domains&BRIGHTNESS!=0{let fresh=mode.read_brightness_authority();authority_changed|=brightness_reading!=fresh;brightness_reading=fresh;snapshot.audio.brightness=brightness_reading.percent;}
                if domains&RADIOS!=0&&!mode.detailed_radio(){let (wifi,bluetooth)=mode.read_radios();snapshot.data.wifi=wifi;snapshot.data.bluetooth=bluetooth;}
                if domains&WIFI!=0 || (domains&RADIOS!=0&&mode.detailed_radio()){
                    let fresh=mode.read_wifi(policy.as_ref());authority_changed|=wifi_reading!=fresh;snapshot.radio.wifi=fresh.state.clone();wifi_reading=fresh;
                }
                if domains&BLUETOOTH!=0 || (domains&RADIOS!=0&&mode.detailed_radio()){
                    let fresh=mode.read_bluetooth();authority_changed|=bluetooth_reading!=fresh;snapshot.radio.bluetooth=fresh.state.clone();bluetooth_reading=fresh;
                }
                mode.update_shell(&mut snapshot);
                mode.restrict_brightness(&mut snapshot,&brightness_reading);
                snapshot.read_mask=domains;
                snapshot.refresh_ticket=ticket;
                if let Some((id,intent,applied))=action{
                    snapshot.completed=id;
                    snapshot.completed_ok=applied&&intent.confirmed(&before.audio,&snapshot);
                    snapshot.data.failed=(!snapshot.completed_ok).then(||intent.kind()).flatten();
                    snapshot.radio.failed=match intent {Intent::Radio(action) if !snapshot.completed_ok=>Some(action.kind()),_=>None};
                    if trace{eprintln!("control result kind={} confirmed={}",intent.name(),snapshot.completed_ok);}
                }
                // A changed private catalog authority invalidates old device
                // choices even when every displayed number/name is unchanged.
                if snapshot!=before||authority_changed||explicit||before.revision==0{
                    snapshot.revision=snapshot.revision.wrapping_add(1).max(1);
                    if trace&&matches!(mode,Mode::Fixture(_)){
                        let output=snapshot.audio.output.as_ref();let input=snapshot.audio.input.as_ref();
                        if matches!(&mode,Mode::Fixture(f) if f.network){
                            let wifi=&snapshot.radio.wifi;let bt=&snapshot.radio.bluetooth;
                            let current=wifi.current.and_then(|key|wifi.networks.as_ref()?.iter().position(|row|row.key==key));
                            let paired=bt.devices.as_ref().map_or(0,|rows|rows.iter().filter(|row|row.paired).count());
                            let connected=bt.devices.as_ref().map_or(0,|rows|rows.iter().filter(|row|row.connected).count());
                            eprintln!("control radio fixture readback wifi={:?} current={:?} bt={:?} paired={} connected={}",wifi.enabled,current,bt.enabled,paired,connected);
                        }
                        eprintln!("control fixture readback output={:?} input={:?} volume={:?} input_volume={:?} muted={:?} input_muted={:?} brightness={:?}",output.and_then(|e|e.key.map(|k|k.id)),input.and_then(|e|e.key.map(|k|k.id)),output.and_then(|e|e.volume_percent),input.and_then(|e|e.volume_percent),output.and_then(|e|e.muted),input.and_then(|e|e.muted),snapshot.audio.brightness);
                    }
                    if let Ok(mut result)=shared.lock(){*result=snapshot.clone();}
                    let _=writer.write(&[1]);
                }
                if polling.load(Ordering::Acquire)!=0{thread::park_timeout(Duration::from_secs(4));}
            }
        })?;
        Ok(Self {
            state,
            interest,
            refresh,
            stop,
            worker: worker.thread().clone(),
            reader,
            requests,
            radio_owner,
            pair_replies,
            sliders,
        })
    }
    pub fn set_interest(&self, interest: u8) -> u64 {
        if self.interest.swap(interest, Ordering::AcqRel) != interest {
            self.refresh()
        } else {
            self.refresh.load(Ordering::Acquire)
        }
    }
    pub fn refresh(&self) -> u64 {
        let ticket = self.refresh.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        self.worker.unpark();
        ticket
    }
    pub fn submit(&self, sequence: u64, revision: u64, intent: Intent) -> bool {
        if self
            .requests
            .try_send(Request {
                sequence,
                revision,
                intent,
                radio: None,
            })
            .is_err()
        {
            return false;
        }
        self.worker.unpark();
        true
    }
    pub fn submit_radio(&self, sequence: u64, revision: u64, request: RadioRequest) -> bool {
        if self
            .radio_owner
            .compare_exchange(0, sequence, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        if self
            .requests
            .try_send(Request {
                sequence,
                revision,
                intent: Intent::Radio(request.action),
                radio: Some(request),
            })
            .is_err()
        {
            self.cancel_radio();
            return false;
        }
        self.worker.unpark();
        true
    }
    pub fn reply_pair(&self, reply: PairResponse) -> bool {
        if self.radio_owner.load(Ordering::Acquire) == 0
            || self.pair_replies.try_send(reply).is_err()
        {
            return false;
        }
        self.worker.unpark();
        true
    }
    pub fn cancel_radio(&self) {
        self.radio_owner.store(0, Ordering::Release);
        self.worker.unpark();
    }
    pub fn begin_slider(&self, sequence: u64, revision: u64, kind: LevelKind, value: u8) -> bool {
        if sequence == 0 || revision == 0 || self.radio_owner.load(Ordering::Acquire) != 0 {
            return false;
        }
        let Ok(mut slot) = self.sliders.lock() else {
            return false;
        };
        if slot.is_some() {
            return false;
        }
        *slot = Some(Mailbox {
            sequence,
            revision,
            kind,
            value: kind.normalize(value),
            ending: false,
            cancelled: false,
            updated: Instant::now(),
        });
        drop(slot);
        self.worker.unpark();
        true
    }
    pub fn update_slider(&self, sequence: u64, value: u8, ending: bool) -> bool {
        let Ok(mut slot) = self.sliders.lock() else {
            return false;
        };
        let Some(m) = slot
            .as_mut()
            .filter(|m| m.sequence == sequence && !m.ending && !m.cancelled)
        else {
            return false;
        };
        m.value = m.kind.normalize(value);
        m.ending = ending;
        m.updated = Instant::now();
        drop(slot);
        self.worker.unpark();
        true
    }
    pub fn cancel_slider(&self, sequence: u64) {
        if let Ok(mut slot) = self.sliders.lock()
            && let Some(m) = slot.as_mut().filter(|m| m.sequence == sequence)
        {
            m.cancelled = true;
        }
        self.worker.unpark();
    }
    pub fn snapshot(&self) -> Option<Snapshot> {
        self.state.lock().ok().map(|snapshot| snapshot.clone())
    }
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }
    pub fn drain(&self) -> bool {
        let mut reader = &self.reader;
        let mut bytes = [0; 64];
        loop {
            match reader.read(&mut bytes) {
                Ok(0) => return false,
                Ok(_) => (),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => (),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
        }
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.cancel_radio();
        self.worker.unpark();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn network_mode(stale: u32) -> Mode {
        let mut f = Fixture::new(0, 0, 0, true, false);
        f.network = true;
        f.stale = stale;
        f.radio = network_fixture::initial(f.data.wifi, f.data.bluetooth);
        Mode::Fixture(Box::new(f))
    }
    fn wait_network(m: &Monitor, pred: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(s) = m.snapshot()
                && pred(&s)
            {
                return s;
            }
            assert!(
                Instant::now() < until,
                "fixture radio worker never published"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn network_same_worker_requires_confirmation_and_actual_readback() {
        let m = Monitor::start_mode(network_mode(0)).unwrap();
        let t = m.set_interest(WIFI);
        let first = wait_network(&m, |s| s.refresh_ticket >= t && s.revision > 0);
        assert_eq!(first.radio.wifi.current, Some(NetworkKey(1001)));
        assert_eq!(first.data.write_mask, 0); // CC cannot disconnect user's link.
        assert!(!first.capabilities.allows(Kind::OutputVolume)); // network-only mode
        let action = RadioAction::Wifi(WifiAction::Join(NetworkKey(1002)));
        assert!(m.submit_radio(
            1,
            first.revision,
            RadioRequest {
                action,
                confirmed: false,
                secret: None
            }
        ));
        let failed = wait_network(&m, |s| s.completed == 1);
        assert!(!failed.completed_ok);
        assert_eq!(failed.radio.wifi.current, Some(NetworkKey(1001)));
        assert!(m.submit_radio(
            2,
            failed.revision,
            RadioRequest {
                action,
                confirmed: true,
                secret: None
            }
        ));
        let joined = wait_network(&m, |s| s.completed == 2);
        assert!(joined.completed_ok);
        assert_eq!(joined.radio.wifi.current, Some(NetworkKey(1002)));
        assert!(m.submit_radio(
            3,
            joined.revision,
            RadioRequest {
                action: RadioAction::Wifi(WifiAction::Join(NetworkKey(1003))),
                confirmed: true,
                secret: Secret::new(b"wrong")
            }
        ));
        let wrong = wait_network(&m, |s| s.completed == 3);
        assert!(!wrong.completed_ok);
        assert_eq!(wrong.radio.wifi.current, Some(NetworkKey(1002)));
        m.set_interest(0);
    }
    #[test]
    fn network_replaced_target_is_never_applied_or_retried() {
        let m = Monitor::start_mode(network_mode(mask("wifi-join"))).unwrap();
        let t = m.set_interest(WIFI);
        let first = wait_network(&m, |s| s.refresh_ticket >= t && s.revision > 0);
        let action = RadioAction::Wifi(WifiAction::Join(NetworkKey(1002)));
        assert!(m.submit_radio(
            1,
            first.revision,
            RadioRequest {
                action,
                confirmed: true,
                secret: None
            }
        ));
        let replaced = wait_network(&m, |s| s.completed == 1);
        assert!(!replaced.completed_ok);
        assert_eq!(replaced.radio.wifi.current, Some(NetworkKey(1001)));
        assert!(!action.available(&replaced.radio));
        assert!(m.submit_radio(
            2,
            replaced.revision,
            RadioRequest {
                action,
                confirmed: true,
                secret: None
            }
        ));
        assert!(!wait_network(&m, |s| s.completed == 2).completed_ok);
        m.set_interest(0);
    }
    #[test]
    fn pair_prompt_is_exact_token_and_owner_cancelled() {
        let m = Monitor::start_mode(network_mode(0)).unwrap();
        let t = m.set_interest(BLUETOOTH);
        let first = wait_network(&m, |s| s.refresh_ticket >= t && s.revision > 0);
        let action = RadioAction::Bluetooth(BluetoothAction::Pair(NetworkKey(2003)));
        assert!(m.submit_radio(
            1,
            first.revision,
            RadioRequest {
                action,
                confirmed: true,
                secret: None
            }
        ));
        let prompt = wait_network(&m, |s| s.radio.prompt.is_some());
        assert!(m.reply_pair(PairResponse {
            token: 9999,
            accepted: true,
            secret: None
        }));
        // Wrong token must not complete the transaction.
        thread::sleep(Duration::from_millis(80));
        assert_eq!(m.snapshot().unwrap().completed, 0);
        let token = prompt.radio.prompt.as_ref().unwrap().token;
        assert!(m.reply_pair(PairResponse {
            token,
            accepted: true,
            secret: None
        }));
        let paired = wait_network(&m, |s| s.completed == 1);
        assert!(paired.completed_ok && action.confirmed(&paired.radio));
        assert!(paired.radio.prompt.is_none());
        let next = RadioAction::Bluetooth(BluetoothAction::Pair(NetworkKey(2004)));
        assert!(m.submit_radio(
            2,
            paired.revision,
            RadioRequest {
                action: next,
                confirmed: true,
                secret: None
            }
        ));
        wait_network(&m, |s| s.radio.prompt.is_some());
        m.cancel_radio();
        let cancelled = wait_network(&m, |s| s.completed == 2);
        assert!(!cancelled.completed_ok && !next.confirmed(&cancelled.radio));
        assert!(cancelled.radio.prompt.is_none());
        m.set_interest(0);
    }
    fn slider_mode(delay: u64, stale: u32) -> Mode {
        let mut f = Fixture::new(0, 0, delay, true, true);
        f.slider_stale = stale;
        Mode::Fixture(Box::new(f))
    }
    #[test]
    fn live_slider_publishes_before_release_coalesces_and_commits_latest_once() {
        let m = Monitor::start_mode(slider_mode(95, 0)).unwrap();
        let t = m.set_interest(SOUND);
        let first = wait_network(&m, |s| s.refresh_ticket >= t && s.revision > 0);
        assert!(m.begin_slider(1, first.revision, LevelKind::OutputVolume, 34));
        let intermediate = wait_network(&m, |s| {
            s.audio.output.as_ref().and_then(|e| e.volume_percent) == Some(34)
        });
        assert_eq!(intermediate.completed, 0);
        // Hundreds of motions collapse to latest request, not a FIFO.
        for value in 0..=100 {
            assert!(m.update_slider(1, value, false));
        }
        assert!(m.update_slider(1, 87, true));
        assert!(!m.update_slider(1, 12, false));
        let final_read = wait_network(&m, |s| s.completed == 1);
        assert!(final_read.completed_ok);
        assert_eq!(
            final_read.audio.output.as_ref().unwrap().volume_percent,
            Some(87)
        );
        assert!(
            final_read.revision.saturating_sub(first.revision) <= 5,
            "unbounded per-motion read/write"
        );
        assert!(!m.update_slider(1, 90, true));
        m.set_interest(0);
    }
    #[test]
    fn stationary_drag_no_rewrite_and_speaker_zero_mute_away_unmute_only() {
        let m = Monitor::start_mode(slider_mode(0, 0)).unwrap();
        let t = m.set_interest(SOUND);
        let first = wait_network(&m, |s| s.refresh_ticket >= t && s.revision > 0);
        assert!(m.begin_slider(1, first.revision, LevelKind::OutputVolume, 0));
        let zero = wait_network(&m, |s| {
            s.audio.output.as_ref().and_then(|e| e.volume_percent) == Some(0)
        });
        assert_eq!(zero.audio.output.as_ref().unwrap().muted, Some(true));
        thread::sleep(Duration::from_millis(120));
        assert_eq!(m.snapshot().unwrap().revision, zero.revision);
        assert!(m.update_slider(1, 23, false));
        let positive = wait_network(&m, |s| {
            s.audio.output.as_ref().and_then(|e| e.volume_percent) == Some(23)
        });
        assert_eq!(positive.audio.output.as_ref().unwrap().muted, Some(false));
        assert!(m.update_slider(1, 23, true));
        let final_read = wait_network(&m, |s| s.completed == 1);
        assert!(final_read.completed_ok);
        assert_eq!(
            final_read.revision,
            positive.revision + 1,
            "duplicate setter on End when already confirmed"
        );
        assert!(m.submit(
            2,
            final_read.revision,
            Intent::Audio(Action::OutputMute(true))
        ));
        let muted = wait_network(&m, |s| s.completed == 2);
        assert!(m.begin_slider(3, muted.revision, LevelKind::OutputVolume, 39));
        assert!(m.update_slider(3, 39, true));
        let manual = wait_network(&m, |s| s.completed == 3);
        assert!(manual.completed_ok);
        assert_eq!(manual.audio.output.as_ref().unwrap().muted, Some(true));
        m.set_interest(0);
    }
    #[test]
    fn input_mute_untouched_and_brightness_floor_and_cancel_pending() {
        let m = Monitor::start_mode(slider_mode(80, 0)).unwrap();
        let t = m.set_interest(SOUND | BRIGHTNESS);
        let first = wait_network(&m, |s| s.refresh_ticket >= t && s.revision > 0);
        assert!(m.submit(1, first.revision, Intent::Audio(Action::InputMute(true))));
        let muted = wait_network(&m, |s| s.completed == 1);
        assert!(m.begin_slider(2, muted.revision, LevelKind::InputVolume, 0));
        assert!(m.update_slider(2, 65, true));
        let mic = wait_network(&m, |s| s.completed == 2);
        assert!(mic.completed_ok);
        assert_eq!(mic.audio.input.as_ref().unwrap().muted, Some(true));
        assert_eq!(mic.audio.input.as_ref().unwrap().volume_percent, Some(65));
        assert!(m.begin_slider(3, mic.revision, LevelKind::Brightness, 0));
        assert!(m.update_slider(3, 0, true));
        let floor = wait_network(&m, |s| s.completed == 3);
        assert!(floor.completed_ok);
        assert_eq!(floor.audio.brightness, Some(5));
        assert!(m.begin_slider(4, floor.revision, LevelKind::Brightness, 91));
        m.cancel_slider(4);
        let cancelled = wait_network(&m, |s| s.completed == 4);
        assert!(!cancelled.completed_ok);
        assert_eq!(cancelled.audio.brightness, Some(5));
        m.set_interest(0);
    }
    #[test]
    fn endpoint_replacement_mid_slider_cancels_wrong_target_without_rollback() {
        let m = Monitor::start_mode(slider_mode(0, mask("volume"))).unwrap();
        let t = m.set_interest(SOUND);
        let first = wait_network(&m, |s| s.refresh_ticket >= t && s.revision > 0);
        assert!(m.begin_slider(1, first.revision, LevelKind::OutputVolume, 19));
        let old = wait_network(&m, |s| {
            s.audio.output.as_ref().and_then(|e| e.volume_percent) == Some(19)
        });
        assert_eq!(old.audio.output.as_ref().unwrap().key.unwrap().id, 101);
        assert!(m.update_slider(1, 99, true));
        let failed = wait_network(&m, |s| s.completed == 1);
        assert!(!failed.completed_ok);
        assert_eq!(failed.audio.output.as_ref().unwrap().key.unwrap().id, 102);
        assert_eq!(
            failed.audio.output.as_ref().unwrap().volume_percent,
            Some(42)
        );
        // Old endpoint actually retains its accepted 19; no rollback or
        // application of final 99 to a different selected endpoint.
        assert!(m.submit(
            2,
            failed.revision,
            Intent::Audio(Action::OutputDevice(DeviceKey {
                id: 101,
                serial: 1001
            }))
        ));
        let restored = wait_network(&m, |s| s.completed == 2);
        assert!(restored.completed_ok);
        assert_eq!(
            restored.audio.output.as_ref().unwrap().volume_percent,
            Some(19)
        );
        m.set_interest(0);
    }
    #[test]
    fn fixtures_never_leave_backend_and_confirm_roundtrip() {
        let mut mode = Mode::Fixture(Box::new(Fixture::new(
            2,
            mask("wifi,volume"),
            0,
            true,
            false,
        )));
        let reading = mode.read_audio();
        assert!(!mode.set(Intent::Wifi(false), &reading));
        assert!(!mode.set(Intent::Bluetooth(true), &reading));
        assert_eq!(mode.read_radios().0, Some(true));
        assert!(mode.set(Intent::Audio(Action::Brightness(0)), &reading));
        assert_eq!(mode.read_brightness_authority().percent, Some(5));
        assert!(!mode.set(Intent::Audio(Action::OutputVolume(33)), &reading));
        assert_eq!(
            mode.read_audio().state.output.unwrap().volume_percent,
            Some(55)
        );
        assert!(!Mode::ReadOnly.set(Intent::Wifi(false), &reading));
    }
    #[test]
    fn one_worker_rejects_stale_revision_then_confirms_actual_readback() {
        let monitor =
            Monitor::start_mode(Mode::Fixture(Box::new(Fixture::new(0, 0, 0, true, true))))
                .unwrap();
        let ticket = monitor.set_interest(SOUND);
        let wait = |pred: &dyn Fn(&Snapshot) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                assert!(
                    std::time::Instant::now() < deadline,
                    "fixture worker did not publish"
                );
                if let Some(snapshot) = monitor.snapshot()
                    && pred(&snapshot)
                {
                    return snapshot;
                }
                thread::sleep(Duration::from_millis(5));
            }
        };
        let initial = wait(&|s| s.refresh_ticket >= ticket && s.revision > 0);
        assert!(monitor.submit(
            1,
            initial.revision.saturating_sub(1),
            Intent::Audio(Action::OutputVolume(33))
        ));
        let stale = wait(&|s| s.completed == 1);
        assert!(!stale.completed_ok);
        assert_eq!(stale.audio.output.unwrap().volume_percent, Some(55));
        assert!(monitor.submit(2, stale.revision, Intent::Audio(Action::OutputVolume(33))));
        let confirmed = wait(&|s| s.completed == 2);
        assert!(confirmed.completed_ok);
        assert_eq!(confirmed.audio.output.unwrap().volume_percent, Some(33));
        monitor.set_interest(0);
    }

    #[test]
    fn audio_only_denies_radios_but_verifies_mic_and_device() {
        let mut mode = Mode::Fixture(Box::new(Fixture::new(0, 0, 0, true, true)));
        let old = mode.read_audio();
        assert!(!mode.set(Intent::Wifi(false), &old));
        assert!(mode.set(Intent::Audio(Action::InputVolume(67)), &old));
        assert_eq!(
            mode.read_audio().state.input.unwrap().volume_percent,
            Some(67)
        );
        let key = DeviceKey {
            id: 202,
            serial: 2002,
        };
        assert!(mode.set(Intent::Audio(Action::InputDevice(key)), &old));
        assert_eq!(mode.read_audio().state.input.unwrap().key, Some(key));
        assert!(!mode.set(
            Intent::Audio(Action::InputDevice(DeviceKey {
                id: 202,
                serial: 2003
            })),
            &old
        ));
        let mut snap = Snapshot {
            audio: mode.read_audio().state,
            ..Default::default()
        };
        mode.update_shell(&mut snap);
        assert!(!snap.data.supports_write(ControlKind::Wifi));
        assert!(snap.data.supports_write(ControlKind::Volume));
    }
}
