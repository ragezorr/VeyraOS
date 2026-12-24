//! Bounded, coalesced read-only system snapshots for the native Settings UI.
//! One worker owns probe execution; page changes replace the pending request,
//! and eventfd wakes the Wayland event loop only when a result is ready.
use crate::{
    battery_history::{self, BatteryHistory, HistoryStatus},
    hardware_data::{
        self, AboutData, AudioData, AudioEndpoint, Availability, BatteryData, BatteryState,
        BrightnessData, HardwareData,
    },
    network_data::{
        self, BluetoothData, BluetoothState, CachedNetwork, NetworkData, WifiData, WifiState,
    },
    view::Page,
};
use std::{
    env, fs, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct OutputData {
    pub logical_size: Option<(u32, u32)>,
    pub pixel_size: Option<(u32, u32)>,
    pub scale: Option<u32>,
    pub refresh_millihz: Option<u32>,
    pub logical_derived: bool,
}

#[derive(Default)]
pub(crate) struct SystemSnapshot {
    pub network: NetworkData,
    pub hardware: HardwareData,
    pub battery_history: BatteryHistory,
    pub output: OutputData,
    pub loading: bool,
    pub refreshed: bool,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) enum Domain {
    Wifi,
    Bluetooth,
    About,
    Display,
    Sound,
    Battery,
}
impl Domain {
    pub fn for_page(page: Page) -> Option<Self> {
        Some(match page {
            Page::Wifi => Self::Wifi,
            Page::Bluetooth => Self::Bluetooth,
            Page::General => Self::About,
            Page::Display => Self::Display,
            Page::Sound => Self::Sound,
            Page::Battery => Self::Battery,
            Page::Appearance
            | Page::Notifications
            | Page::Dock
            | Page::Keyboard
            | Page::InputSources => return None,
        })
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Bluetooth => "bluetooth",
            Self::About => "about",
            Self::Display => "display",
            Self::Sound => "sound",
            Self::Battery => "battery",
        }
    }
    pub const fn index(self) -> usize {
        match self {
            Self::Wifi => 0,
            Self::Bluetooth => 1,
            Self::About => 2,
            Self::Display => 3,
            Self::Sound => 4,
            Self::Battery => 5,
        }
    }
    pub const fn dynamic(self) -> bool {
        !matches!(self, Self::About)
    }
}

enum Payload {
    Wifi(WifiData),
    Bluetooth(BluetoothData),
    About(AboutData),
    Display(Option<BrightnessData>, Availability),
    Sound(AudioData),
    Battery(Option<BatteryData>, Availability, BatteryHistory),
}

pub(crate) struct ResultData {
    pub generation: u64,
    pub domain: Domain,
    payload: Payload,
}
impl ResultData {
    pub fn apply(self, snapshot: &mut SystemSnapshot) {
        match self.payload {
            Payload::Wifi(v) => snapshot.network.wifi = v,
            Payload::Bluetooth(v) => snapshot.network.bluetooth = v,
            Payload::About(v) => snapshot.hardware.about = v,
            Payload::Display(v, availability) => {
                snapshot.hardware.brightness = v;
                snapshot.hardware.brightness_availability = availability;
            }
            Payload::Sound(v) => snapshot.hardware.audio = v,
            Payload::Battery(v, availability, history) => {
                snapshot.hardware.battery = v;
                snapshot.hardware.battery_availability = availability;
                snapshot.battery_history = history;
            }
        }
    }
}

#[derive(Copy, Clone)]
enum Source {
    Live,
    Full,
    Long,
    Empty,
    Absent,
    Unavailable,
}
impl Source {
    fn label(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Full => "full",
            Self::Long => "long",
            Self::Empty => "empty",
            Self::Absent => "absent",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Fixtures require an isolated debug nested Wayland socket under a private
/// temporary runtime directory. A host socket, production build or malformed
/// fixture request can never cause a synthetic status to appear as live.
fn fixture_gate() -> bool {
    if !cfg!(debug_assertions)
        || env::var("VEYRA_TEST_XVFB").as_deref() != Ok("1")
        || env::var_os("WAYLAND_SOCKET").is_some()
    {
        return false;
    }
    let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
        return false;
    };
    let Some(socket) = env::var_os("WAYLAND_DISPLAY").map(PathBuf::from) else {
        return false;
    };
    if !socket.is_absolute() {
        return false;
    }
    let Ok(runtime) = runtime.canonicalize() else {
        return false;
    };
    let Ok(socket) = socket.canonicalize() else {
        return false;
    };
    // SAFETY: geteuid is read-only and has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let private = |path: &std::path::Path| {
        fs::metadata(path).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
    };
    runtime.starts_with("/tmp")
        && private(&runtime)
        && socket.starts_with(&runtime)
        && socket.parent().is_some_and(private)
        && fs::metadata(&socket).is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid)
}

fn source() -> (Source, Duration) {
    let fixture = env::var("VEYRA_SETTINGS_DATA_FIXTURE").ok();
    let test = env::var("VEYRA_TEST_XVFB").as_deref() == Ok("1");
    let gated = fixture_gate();
    let chosen = match fixture.as_deref() {
        Some("full") if gated => Source::Full,
        Some("long") if gated => Source::Long,
        Some("empty") if gated => Source::Empty,
        Some("absent") if gated => Source::Absent,
        Some("unavailable") if gated => Source::Unavailable,
        Some("real") if gated => Source::Live,
        Some(_) => Source::Unavailable,
        None if test => Source::Unavailable,
        None => Source::Live,
    };
    let delay = if gated && !matches!(chosen, Source::Live) {
        env::var("VEYRA_SETTINGS_DATA_FIXTURE_DELAY_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            .min(500)
    } else {
        0
    };
    (chosen, Duration::from_millis(delay))
}

fn fixture_network(source: Source) -> NetworkData {
    match source {
        Source::Full | Source::Long => {
            let mut networks = vec![
                CachedNetwork {
                    ssid: "Veyra QA Wi-Fi".into(),
                    active: true,
                    signal: Some(78),
                },
                CachedNetwork {
                    ssid: "QA Guest Network".into(),
                    active: false,
                    signal: Some(55),
                },
            ];
            let mut connected = vec!["QA Headset".into()];
            if matches!(source, Source::Long) {
                for n in 1..=14 {
                    networks.push(CachedNetwork {
                        ssid: format!(
                            "QA {n:02} Длинное имя тестовой сети Wi-Fi — проверка обрезки названия"
                        ),
                        active: false,
                        signal: Some((80 - n * 3) as u8),
                    });
                }
                for n in 1..=7 {
                    connected.push(format!(
                        "QA {n:02} Очень длинное имя подключённого Bluetooth устройства"
                    ));
                }
            }
            NetworkData {
                wifi: WifiData {
                    state: WifiState::Connected,
                    enabled: Some(true),
                    connected_ssid: Some("Veyra QA Wi-Fi".into()),
                    cached_networks: Some(networks),
                    cached_truncated: false,
                },
                bluetooth: BluetoothData {
                    state: BluetoothState::On,
                    enabled: Some(true),
                    connected_count: Some(connected.len()),
                    connected_devices: Some(connected),
                },
            }
        }
        Source::Empty => NetworkData {
            wifi: WifiData {
                state: WifiState::Disconnected,
                enabled: Some(true),
                cached_networks: Some(Vec::new()),
                ..Default::default()
            },
            bluetooth: BluetoothData {
                state: BluetoothState::On,
                enabled: Some(true),
                connected_count: Some(0),
                connected_devices: Some(Vec::new()),
            },
        },
        Source::Absent => NetworkData {
            wifi: WifiData {
                state: WifiState::NoAdapter,
                ..Default::default()
            },
            bluetooth: BluetoothData {
                state: BluetoothState::NoAdapter,
                ..Default::default()
            },
        },
        _ => NetworkData {
            wifi: WifiData {
                state: WifiState::ServiceUnavailable,
                ..Default::default()
            },
            bluetooth: BluetoothData {
                state: BluetoothState::ServiceUnavailable,
                ..Default::default()
            },
        },
    }
}

fn probe(domain: Domain, source: Source) -> Payload {
    if matches!(source, Source::Live) {
        return match domain {
            Domain::Wifi => Payload::Wifi(network_data::read_wifi()),
            Domain::Bluetooth => Payload::Bluetooth(network_data::read_bluetooth()),
            Domain::About => Payload::About(hardware_data::read_about()),
            Domain::Display => {
                let (v, a) = hardware_data::read_brightness();
                Payload::Display(v, a)
            }
            Domain::Sound => Payload::Sound(hardware_data::read_audio()),
            Domain::Battery => {
                let (v, a) = hardware_data::read_battery();
                Payload::Battery(v, a, battery_history::read_battery_history(a))
            }
        };
    }
    let full = matches!(source, Source::Full | Source::Long);
    let availability = if full {
        Availability::Present
    } else if matches!(source, Source::Absent) {
        Availability::Absent
    } else {
        Availability::Unavailable
    };
    match domain {
        Domain::Wifi => Payload::Wifi(fixture_network(source).wifi),
        Domain::Bluetooth => Payload::Bluetooth(fixture_network(source).bluetooth),
        Domain::About => Payload::About(if full {
            AboutData {
                os_name: Some("Veyra QA Arch Linux".into()),
                kernel: Some("6.12.34-qa".into()),
                architecture: Some("x86_64".into()),
                device_model: Some("Veyra QA Workstation".into()),
            }
        } else {
            AboutData::default()
        }),
        Domain::Display => {
            Payload::Display(full.then_some(BrightnessData { percent: 63 }), availability)
        }
        Domain::Sound => Payload::Sound(AudioData {
            output: full.then_some(AudioEndpoint {
                name: Some("QA Speakers".into()),
                volume_percent: Some(46),
                muted: Some(false),
            }),
            input: full.then_some(AudioEndpoint {
                name: Some("QA Microphone".into()),
                volume_percent: Some(28),
                muted: Some(false),
            }),
            output_availability: availability,
            input_availability: availability,
        }),
        Domain::Battery => {
            let present = full || matches!(source, Source::Empty);
            let status = if full {
                HistoryStatus::Present
            } else if matches!(source, Source::Empty) {
                HistoryStatus::Empty
            } else if matches!(source, Source::Absent) {
                HistoryStatus::Absent
            } else {
                HistoryStatus::Unavailable
            };
            Payload::Battery(
                present.then_some(BatteryData {
                    percent: Some(74),
                    state: Some(BatteryState::Charging),
                    plugged: Some(true),
                }),
                if present {
                    Availability::Present
                } else {
                    availability
                },
                battery_history::fixture_history(
                    veyra_ui::battery_history::unix_now().unwrap_or(1_800_000_000),
                    status,
                ),
            )
        }
    }
}

#[derive(Default)]
struct Mailbox {
    pending: Option<(u64, Domain)>,
    result: Option<ResultData>,
    closed: bool,
}
struct Shared {
    state: Mutex<Mailbox>,
    wake: Condvar,
    event: OwnedFd,
}

pub(crate) struct Worker {
    shared: Arc<Shared>,
    generation: u64,
    thread: Option<thread::JoinHandle<()>>,
    live: bool,
}
impl Worker {
    pub fn start(trace: bool) -> io::Result<Self> {
        let (source, delay) = source();
        Self::start_with_source(source, delay, trace)
    }
    fn start_with_source(source: Source, delay: Duration, trace: bool) -> io::Result<Self> {
        // SAFETY: eventfd yields a new owned fd on success.
        let raw = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let event = unsafe { OwnedFd::from_raw_fd(raw) };
        let shared = Arc::new(Shared {
            state: Mutex::new(Mailbox::default()),
            wake: Condvar::new(),
            event,
        });
        let child = shared.clone();
        if trace {
            println!("settings data source={}", source.label());
        }
        let handle = thread::Builder::new()
            .name("veyra-settings-probe".into())
            .spawn(move || {
                loop {
                    let (generation, domain) = {
                        let mut state = child.state.lock().unwrap_or_else(|e| e.into_inner());
                        while state.pending.is_none() && !state.closed {
                            state = child.wake.wait(state).unwrap_or_else(|e| e.into_inner());
                        }
                        if state.closed {
                            break;
                        }
                        state.pending.take().expect("pending request")
                    };
                    if trace {
                        println!(
                            "settings probe worker domain={} generation={generation} worker=true",
                            domain.name()
                        );
                    }
                    if !delay.is_zero() {
                        let state = child.state.lock().unwrap_or_else(|e| e.into_inner());
                        let (state, _) = child
                            .wake
                            .wait_timeout_while(state, delay, |state| !state.closed)
                            .unwrap_or_else(|e| e.into_inner());
                        if state.closed {
                            break;
                        }
                    }
                    let payload = probe(domain, source);
                    let mut state = child.state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.closed {
                        break;
                    }
                    state.result = Some(ResultData {
                        generation,
                        domain,
                        payload,
                    });
                    drop(state);
                    let one = 1u64.to_ne_bytes();
                    // SAFETY: eventfd is owned by child and buffer has exactly 8 bytes.
                    // WouldBlock implies an existing notification is already pending.
                    unsafe {
                        libc::write(child.event.as_raw_fd(), one.as_ptr().cast(), one.len());
                    }
                }
            })?;
        Ok(Self {
            shared,
            generation: 0,
            thread: Some(handle),
            live: matches!(source, Source::Live),
        })
    }

    pub fn fd(&self) -> i32 {
        self.shared.event.as_raw_fd()
    }

    pub fn request(&mut self, domain: Domain) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pending = Some((self.generation, domain));
        self.shared.wake.notify_one();
        self.generation
    }

    pub fn cancel_pending(&self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pending = None;
    }

    pub fn take_result(&self) -> Option<ResultData> {
        let mut bytes = [0u8; 8];
        // SAFETY: owned eventfd, 8-byte writable buffer. Nonblocking.
        unsafe {
            libc::read(self.fd(), bytes.as_mut_ptr().cast(), bytes.len());
        }
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .result
            .take()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        state.pending = None;
        self.shared.wake.notify_one();
        drop(state);
        if self.live {
            hardware_data::cancel_commands();
        }
        // Commands are read-only, bounded and cancellable. Reap the worker
        // before exiting so no getter subprocess survives this Settings app.
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn fixture_empty_and_absent_are_different_observations() {
        let empty = fixture_network(Source::Empty);
        assert_eq!(empty.wifi.state, WifiState::Disconnected);
        assert_eq!(empty.wifi.cached_networks, Some(vec![]));
        assert_eq!(empty.bluetooth.connected_count, Some(0));
        let absent = fixture_network(Source::Absent);
        assert_eq!(absent.wifi.state, WifiState::NoAdapter);
        assert!(absent.wifi.cached_networks.is_none());
        assert!(absent.bluetooth.connected_count.is_none());
        let long = fixture_network(Source::Long);
        assert_eq!(long.wifi.cached_networks.unwrap().len(), 16);
        assert_eq!(long.bluetooth.connected_count, Some(8));
    }

    #[test]
    fn eventfd_latest_coalesced_request_has_own_generation() {
        let mut worker =
            Worker::start_with_source(Source::Full, Duration::from_millis(35), false).unwrap();
        let first = worker.request(Domain::Wifi);
        let middle = worker.request(Domain::Sound);
        let latest = worker.request(Domain::Battery);
        assert!(first < middle && middle < latest);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut snapshot = SystemSnapshot::default();
        loop {
            let mut fd = libc::pollfd {
                fd: worker.fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one initialized descriptor, bounded timeout.
            let ready = unsafe { libc::poll(&mut fd, 1, 100) };
            assert!(Instant::now() < deadline, "worker failed to wake");
            if ready > 0
                && let Some(result) = worker.take_result()
                && result.generation == latest
            {
                assert_eq!(result.domain, Domain::Battery);
                result.apply(&mut snapshot);
                break;
            }
        }
        assert_eq!(snapshot.hardware.battery.unwrap().percent, Some(74));
        assert_eq!(snapshot.network.wifi.state, WifiState::Unknown);
        assert!(snapshot.hardware.audio.output.is_none());
    }

    #[test]
    fn close_interrupts_private_fixture_wait() {
        let mut worker =
            Worker::start_with_source(Source::Full, Duration::from_millis(500), false).unwrap();
        worker.request(Domain::Wifi);
        thread::sleep(Duration::from_millis(10));
        let start = Instant::now();
        drop(worker);
        assert!(
            start.elapsed() < Duration::from_millis(300),
            "worker failed to exit promptly"
        );
    }

    #[test]
    fn result_updates_only_its_own_domain() {
        let mut snapshot = SystemSnapshot::default();
        ResultData {
            generation: 1,
            domain: Domain::Wifi,
            payload: probe(Domain::Wifi, Source::Full),
        }
        .apply(&mut snapshot);
        ResultData {
            generation: 2,
            domain: Domain::Sound,
            payload: probe(Domain::Sound, Source::Full),
        }
        .apply(&mut snapshot);
        assert_eq!(snapshot.network.wifi.state, WifiState::Connected);
        assert_eq!(snapshot.network.bluetooth.state, BluetoothState::Unknown);
        assert_eq!(
            snapshot.hardware.audio.output.unwrap().volume_percent,
            Some(46)
        );
    }
}
