//! Native Settings client for the compositor-owned control monitor.
//!
//! The only writable path is the authenticated inherited local datagram. The
//! client never invokes a host setter, accepts a stale click, retries a write,
//! or publishes a proposed slider position as actual hardware state.

use crate::hardware_data::{AudioData, AudioEndpoint, Availability, BrightnessData, HardwareData};
use std::{
    fs, io,
    mem::{MaybeUninit, size_of},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{fs::MetadataExt, net::UnixDatagram},
    },
    time::{Duration, Instant},
};
use veyra_ui::network_ipc::{
    PairPrompt, PairResponse, RadioAction, RadioRequest, RadioSnapshot, Secret, wipe,
};
pub(crate) use veyra_ui::system_control_ipc::DeviceKey;
use veyra_ui::display_ipc::{DisplayRequest, DisplayState, DisplayStatus};
use veyra_ui::system_control_ipc::{
    AckStatus, Action, AudioState, Command, Device, Endpoint, FD_ENV, Interest, Kind, LevelKind,
    MAX_PACKET, Request, Snapshot,
};

const READ_LIMIT: usize = 32;
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);
const ACK_TIMEOUT: Duration = Duration::from_secs(12);
const RADIO_TIMEOUT: Duration = Duration::from_secs(80);
// Latest-wins pressure: one optional update every 40ms, a separate
// explicit final absolute value, and no idle polling while stationary.
const SLIDER_INTERVAL: Duration = Duration::from_millis(40);
const SLIDER_IDLE: Duration = Duration::from_secs(29);
const SLIDER_FINAL_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DeviceDirection {
    #[default]
    Output,
    Input,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlTarget {
    OutputVolume,
    InputVolume,
    Brightness,
}
impl ControlTarget {
    pub const fn level(self) -> LevelKind {
        match self {
            Self::OutputVolume => LevelKind::OutputVolume,
            Self::InputVolume => LevelKind::InputVolume,
            Self::Brightness => LevelKind::Brightness,
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::OutputVolume => "output-volume",
            Self::InputVolume => "input-volume",
            Self::Brightness => "brightness",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlHit {
    Slider(ControlTarget, u8),
    Mute(DeviceDirection, bool),
    Device(DeviceDirection, DeviceKey),
}
impl ControlHit {
    fn normalized(self) -> Self {
        match self {
            Self::Slider(ControlTarget::Brightness, value) => {
                Self::Slider(ControlTarget::Brightness, value.clamp(5, 100))
            }
            Self::Slider(target, value) => Self::Slider(target, value.min(100)),
            _ => self,
        }
    }

    fn action(self) -> Action {
        match self.normalized() {
            Self::Slider(ControlTarget::OutputVolume, v) => Action::OutputVolume(v),
            Self::Slider(ControlTarget::InputVolume, v) => Action::InputVolume(v),
            Self::Slider(ControlTarget::Brightness, v) => Action::Brightness(v),
            Self::Mute(DeviceDirection::Output, v) => Action::OutputMute(v),
            Self::Mute(DeviceDirection::Input, v) => Action::InputMute(v),
            Self::Device(DeviceDirection::Output, key) => Action::OutputDevice(key),
            Self::Device(DeviceDirection::Input, key) => Action::InputDevice(key),
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Slider(ControlTarget::OutputVolume, _) => "output-volume",
            Self::Slider(ControlTarget::InputVolume, _) => "input-volume",
            Self::Slider(ControlTarget::Brightness, _) => "brightness",
            Self::Mute(DeviceDirection::Output, _) => "output-mute",
            Self::Mute(DeviceDirection::Input, _) => "input-mute",
            Self::Device(DeviceDirection::Output, _) => "output-device",
            Self::Device(DeviceDirection::Input, _) => "input-device",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeviceChoice {
    pub token: DeviceKey,
    pub name: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EndpointControl {
    pub volume_writable: bool,
    pub mute_writable: bool,
    pub device_writable: bool,
    pub selected: Option<DeviceKey>,
    pub devices: Vec<DeviceChoice>,
    pub devices_available: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ControlState {
    /// True only after a valid snapshot for the current active subscription.
    pub connected: bool,
    pub output: EndpointControl,
    pub input: EndpointControl,
    pub brightness_writable: bool,
    /// Server-wide pending operation blocks all writes, including operations
    /// from Control Center that have no local proposed value.
    pub busy: bool,
    pub pending: Option<ControlHit>,
    /// Provisional pointer position, never the authoritative value.
    pub drag: Option<(ControlTarget, u8)>,
    // Only this precise slider may stay interactive while its own lease is
    // busy. Ending retains preview but does not permit another gesture.
    pub tracking: Option<ControlTarget>,
    pub failed: bool,
    pub radio: RadioSnapshot,
    pub radio_authoritative: bool,
    pub display: DisplayState,
}
impl ControlState {
    fn writable(&self) -> bool {
        self.connected && !self.busy && self.pending.is_none() && self.display.trial.is_none()
    }
    pub fn can_display(&self, request: DisplayRequest) -> bool {
        if !self.connected { return false; }
        match request {
            DisplayRequest::Apply { topology, config } => {
                if !self.writable() { return false; }
                let Some(catalog) = self.display.catalog.as_ref() else { return false; };
                topology == catalog.topology && catalog.layout.is_none() && catalog.accepts(config)
                    && catalog.current.is_some_and(|current| current.output == config.output && current != config)
            }
            DisplayRequest::ApplyLayout {topology,layout} => {
                self.writable() && self.display.catalog.as_ref().is_some_and(|c|
                    topology==c.topology && c.layout.is_some_and(|current|!crate::display_arrangement::same_layout(current,layout)) && c.accepts_layout(layout))
            }
            DisplayRequest::Keep { token } | DisplayRequest::Revert { token } => {
                !self.busy && self.display.trial.as_ref().is_some_and(|trial|trial.token==token && trial.seconds>0)
            }
        }
    }
    pub fn can_radio(&self, action: RadioAction) -> bool {
        self.writable() && self.radio.pending.is_none() && action.available(&self.radio)
    }
    pub fn endpoint(&self, direction: DeviceDirection) -> &EndpointControl {
        match direction {
            DeviceDirection::Output => &self.output,
            DeviceDirection::Input => &self.input,
        }
    }
    pub fn can_set(&self, target: ControlTarget) -> bool {
        (self.writable() || (self.connected && self.tracking == Some(target)))
            && match target {
                ControlTarget::OutputVolume => self.output.volume_writable,
                ControlTarget::InputVolume => self.input.volume_writable,
                ControlTarget::Brightness => self.brightness_writable,
            }
    }
    pub fn can_mute(&self, direction: DeviceDirection) -> bool {
        self.writable() && self.endpoint(direction).mute_writable
    }
    pub fn can_select(&self, direction: DeviceDirection, key: DeviceKey) -> bool {
        let endpoint = self.endpoint(direction);
        self.writable()
            && endpoint.device_writable
            && endpoint.selected != Some(key)
            && endpoint.devices.iter().any(|d| d.token == key)
    }
    fn permits(&self, hit: ControlHit) -> bool {
        match hit {
            ControlHit::Slider(target, _) => self.can_set(target),
            ControlHit::Mute(direction, _) => self.can_mute(direction),
            ControlHit::Device(direction, key) => self.can_select(direction, key),
        }
    }
}

#[derive(Clone, Copy)]
enum FlightAction {
    Audio(ControlHit),
    Radio(RadioAction),
    Display(DisplayRequest),
}
impl FlightAction {
    fn name(self) -> &'static str {
        match self {
            Self::Audio(hit) => hit.name(),
            Self::Radio(action) => action.name(),
            Self::Display(request) => display_action_name(request),
        }
    }
    fn confirmed(self, snapshot: &Snapshot) -> bool {
        match self {
            Self::Audio(hit) => hit.action().confirmed(&snapshot.audio),
            Self::Radio(action) => action.confirmed(&snapshot.radio),
            Self::Display(DisplayRequest::Apply { config, .. }) => {
                snapshot.display.status == DisplayStatus::Applied
                    && snapshot.display.trial.is_some()
                    && snapshot.display.catalog.as_ref().and_then(|c|c.current)==Some(config)
            }
            Self::Display(DisplayRequest::ApplyLayout {layout,..}) => snapshot.display.status==DisplayStatus::Applied
                && snapshot.display.trial.is_some()
                && snapshot.display.catalog.as_ref().and_then(|c|c.layout).is_some_and(|actual|crate::display_arrangement::same_layout(actual,layout)),
            Self::Display(DisplayRequest::Keep { .. }) => snapshot.display.trial.is_none()
                && snapshot.display.status==DisplayStatus::Confirmed,
            Self::Display(DisplayRequest::Revert { .. }) => snapshot.display.trial.is_none()
                && snapshot.display.status==DisplayStatus::Reverted,
        }
    }
}
pub(crate) fn display_action_name(action: DisplayRequest) -> &'static str {
    match action {
        DisplayRequest::Apply { .. } => "display-apply",
        DisplayRequest::ApplyLayout { .. } => "display-layout",
        DisplayRequest::Keep { .. } => "display-keep",
        DisplayRequest::Revert { .. } => "display-revert",
    }
}
struct Flight {
    sequence: u64,
    action: FlightAction,
    deadline: Instant,
    cancelled: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SliderPhase {
    Tracking,
    Ending,
    Canceling,
}
struct SliderSession {
    id: u64,
    target: ControlTarget,
    pinned_device: Option<DeviceKey>,
    value: u8,
    sent_value: u8,
    phase: SliderPhase,
    final_sent: bool,
    seen: bool,
    next_send: Instant,
    deadline: Instant,
}
impl SliderSession {
    fn unsent(&self) -> bool {
        match self.phase {
            SliderPhase::Tracking => self.value != self.sent_value,
            SliderPhase::Ending | SliderPhase::Canceling => !self.final_sent,
        }
    }
}
pub(crate) struct ControlClient {
    socket: Option<UnixDatagram>,
    sequence: u64,
    desired: Interest,
    sent: Interest,
    refresh_requested: bool,
    snapshot: Option<Snapshot>,
    presented: Option<u64>,
    awaiting: Option<Instant>,
    flight: Option<Flight>,
    slider: Option<SliderSession>,
    state: ControlState,
    replied_prompt: Option<u64>,
    trace: bool,
}

impl ControlClient {
    pub fn inherited(trace: bool) -> io::Result<Option<Self>> {
        let Some(raw) = std::env::var_os(FD_ENV) else {
            return Ok(None);
        };
        let bad = || io::Error::other("invalid inherited Settings control socket");
        let fd = raw
            .to_str()
            .and_then(|s| s.parse::<RawFd>().ok())
            .filter(|fd| *fd >= 3)
            .ok_or_else(bad)?;
        let mut socket_type = 0i32;
        let mut len = size_of::<i32>() as libc::socklen_t;
        let mut peer = MaybeUninit::<libc::sockaddr_storage>::zeroed();
        let mut peer_len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        let mut local = MaybeUninit::<libc::sockaddr_storage>::zeroed();
        let mut local_len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        let mut credentials = MaybeUninit::<libc::ucred>::zeroed();
        let mut cred_len = size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: all output storage is initialized/bounded; ownership is
        // transferred only after the actual unnamed connected socketpair and
        // its creator credentials are verified.
        let ok = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut socket_type as *mut i32).cast(),
                &mut len,
            ) == 0
                && socket_type == libc::SOCK_DGRAM
                && libc::getpeername(fd, peer.as_mut_ptr().cast(), &mut peer_len) == 0
                && libc::getsockname(fd, local.as_mut_ptr().cast(), &mut local_len) == 0
                && peer.assume_init().ss_family as i32 == libc::AF_UNIX
                && local.assume_init().ss_family as i32 == libc::AF_UNIX
                && peer_len as usize == size_of::<libc::sa_family_t>()
                && local_len as usize == size_of::<libc::sa_family_t>()
                && libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    credentials.as_mut_ptr().cast(),
                    &mut cred_len,
                ) == 0
                && cred_len as usize == size_of::<libc::ucred>()
        };
        if !ok {
            return Err(bad());
        }
        // SAFETY: successful, full-size getsockopt above initialized ucred.
        let credentials = unsafe { credentials.assume_init() };
        // Reject indirectly forwarded or ambient sockets and other UIDs.
        if credentials.pid <= 0
            || credentials.pid != unsafe { libc::getppid() }
            || credentials.uid != unsafe { libc::geteuid() }
        {
            return Err(bad());
        }
        // Bind the socket's creator to the actual sibling compositor binary,
        // not merely an unrelated same-user process with a datagram pair.
        let sibling = std::env::current_exe()?
            .parent()
            .ok_or_else(bad)?
            .join("veyra-compositor");
        let expected = fs::metadata(sibling)?;
        let actual = fs::metadata(format!("/proc/{}/exe", credentials.pid))?;
        if expected.dev() != actual.dev() || expected.ino() != actual.ino() {
            return Err(bad());
        }
        // SAFETY: valid inherited owned socket; make CLOEXEC before any worker.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: unique inherited endpoint now validated and transferred.
        let socket = unsafe { UnixDatagram::from_raw_fd(fd) };
        socket.set_nonblocking(true)?;
        Ok(Some(Self::new(socket, trace)))
    }

    fn new(socket: UnixDatagram, trace: bool) -> Self {
        Self {
            socket: Some(socket),
            sequence: 0,
            desired: Interest::None,
            sent: Interest::None,
            refresh_requested: false,
            snapshot: None,
            presented: None,
            awaiting: None,
            flight: None,
            slider: None,
            state: ControlState::default(),
            replied_prompt: None,
            trace,
        }
    }
    pub fn fd(&self) -> RawFd {
        self.socket.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }
    pub fn events(&self) -> i16 {
        if self.socket.is_none() {
            return 0;
        }
        libc::POLLIN
            | if self.desired != self.sent || self.refresh_requested {
                libc::POLLOUT
            } else {
                0
            }
    }
    pub fn state(&self) -> &ControlState {
        &self.state
    }
    pub fn has_snapshot(&self) -> bool {
        self.snapshot.is_some()
    }
    pub fn loading(&self) -> bool {
        self.socket.is_some()
            && self.desired != Interest::None
            && (self.awaiting.is_some() || self.desired != self.sent || self.refresh_requested)
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.awaiting
            .into_iter()
            .chain(self.flight.as_ref().map(|f| f.deadline))
            .chain(self.slider.as_ref().map(|s| s.deadline))
            .chain(
                self.slider
                    .as_ref()
                    .filter(|s| s.unsent())
                    .map(|s| s.next_send),
            )
            .min()
    }
    pub fn ready_generation(&self) -> Option<u64> {
        if !self.state.writable()
            || self.slider.is_some()
            || self.desired == Interest::None
            || self.sent != self.desired
        {
            return None;
        }
        self.presented.filter(|generation| {
            self.snapshot
                .as_ref()
                .is_some_and(|s| s.generation == *generation)
        })
    }
    pub fn display_ready_generation(&self, request: DisplayRequest) -> Option<u64> {
        if self.desired != Interest::Display || self.sent != Interest::Display
            || self.flight.is_some() || self.slider.is_some() || !self.state.can_display(request) {
            return None;
        }
        self.presented.filter(|generation|self.snapshot.as_ref().is_some_and(|s|s.generation==*generation))
    }

    pub fn commit_display(&mut self, request: DisplayRequest, generation: u64) -> bool {
        if self.display_ready_generation(request)!=Some(generation) { return false; }
        self.state.failed=false;
        match self.send(Command::Display(request),generation) {
            Ok(Some(sequence)) => {
                self.flight=Some(Flight {sequence,action:FlightAction::Display(request),
                    deadline:Instant::now()+ACK_TIMEOUT,cancelled:false});
                self.state.busy=true;
                self.presented=None;
                if self.trace {println!("settings display request kind={} sequence={sequence} generation={generation}",display_action_name(request));}
                true
            }
            Ok(None) => {
                self.state.failed=true;
                self.presented=None;
                self.refresh_requested=true;
                self.state.connected=false;
                self.flush();
                true
            }
            Err(_) => {self.disconnect();true}
        }
    }
    pub fn mark_presented(&mut self) {
        self.presented = self
            .state
            .connected
            .then(|| self.snapshot.as_ref().map(|s| s.generation))
            .flatten();
    }
    fn active_target(&self, target: ControlTarget) -> bool {
        self.desired
            == match target {
                ControlTarget::Brightness => Interest::Display,
                _ => Interest::Sound,
            }
            && self.desired == self.sent
            && self.state.connected
    }
    pub fn slider_tracking(&self, target: ControlTarget) -> bool {
        self.slider
            .as_ref()
            .is_some_and(|s| s.target == target && s.phase == SliderPhase::Tracking)
            && self.state.can_set(target)
            && self.active_target(target)
    }
    pub fn slider_value(&self, target: ControlTarget) -> Option<u8> {
        self.slider
            .as_ref()
            .filter(|s| s.target == target && s.phase == SliderPhase::Tracking)
            .map(|s| s.value)
            .or_else(|| target.level().value(&self.snapshot.as_ref()?.audio))
    }
    fn selected_device(snapshot: &Snapshot, target: ControlTarget) -> Option<DeviceKey> {
        match target {
            ControlTarget::OutputVolume => snapshot.audio.output.as_ref()?.key,
            ControlTarget::InputVolume => snapshot.audio.input.as_ref()?.key,
            ControlTarget::Brightness => None,
        }
    }
    pub fn begin_slider(&mut self, target: ControlTarget, value: u8, generation: u64) -> bool {
        if self.ready_generation() != Some(generation)
            || self.flight.is_some()
            || !self.state.can_set(target)
            || !self.active_target(target)
        {
            return false;
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            return false;
        };
        let level = target.level();
        let value = level.normalize(value);
        if !snapshot.capabilities.allows(level.kind())
            || !level.action(value).available(&snapshot.audio)
        {
            return false;
        }
        let pinned_device = Self::selected_device(snapshot, target);
        let now = Instant::now();
        match self.send(Command::SliderBegin { kind: level, value }, generation) {
            Ok(Some(id)) => {
                self.slider = Some(SliderSession {
                    id,
                    target,
                    pinned_device,
                    value,
                    sent_value: value,
                    phase: SliderPhase::Tracking,
                    final_sent: false,
                    seen: false,
                    next_send: now + SLIDER_INTERVAL,
                    deadline: now + SLIDER_IDLE,
                });
                self.state.drag = Some((target, value));
                self.state.tracking = Some(target);
                self.state.busy = true;
                self.state.failed = false;
                self.presented = None;
                if self.trace {
                    println!(
                        "settings slider begin kind={} lease={id} value={value} generation={generation}",
                        target.name()
                    );
                }
                true
            }
            Ok(None) => {
                self.state.failed = true;
                self.presented = None;
                self.state.connected = false;
                self.refresh_requested = true;
                self.flush();
                false
            }
            Err(_) => {
                self.disconnect();
                false
            }
        }
    }
    pub fn update_slider(&mut self, target: ControlTarget, value: u8) -> bool {
        if !self.slider_tracking(target) {
            return false;
        }
        let value = target.level().normalize(value);
        let s = self.slider.as_mut().expect("active slider");
        if value == s.value {
            return false;
        }
        s.value = value;
        self.state.drag = Some((target, value));
        // UI preview is immediate. The latest unsent value replaces the
        // previous one; transmission is pumped after queued UI input.
        if self.trace {
            println!(
                "settings slider preview kind={} lease={} value={value}",
                target.name(),
                s.id
            );
        }
        true
    }
    pub fn end_slider(&mut self, target: ControlTarget, value: u8) -> bool {
        if !self.slider_tracking(target) {
            return false;
        }
        let value = target.level().normalize(value);
        let s = self.slider.as_mut().expect("active slider");
        s.value = value;
        s.phase = SliderPhase::Ending;
        s.next_send = Instant::now();
        s.deadline = s.next_send + SLIDER_FINAL_TIMEOUT;
        self.state.tracking = None;
        self.state.drag = Some((target, value));
        if self.trace {
            println!(
                "settings slider release kind={} lease={} value={value}",
                target.name(),
                s.id
            );
        }
        // Transmit only after any queued focus/resize/page events have been
        // processed; cancellation supersedes an unsent final value.
        true
    }
    pub fn cancel_slider(&mut self, reason: &'static str) -> bool {
        let Some(s) = self.slider.as_mut() else {
            return false;
        };
        if s.phase == SliderPhase::Canceling {
            return false;
        }
        s.phase = SliderPhase::Canceling;
        s.final_sent = false;
        s.next_send = Instant::now();
        s.deadline = s.next_send + SLIDER_FINAL_TIMEOUT;
        self.state.drag = None;
        self.state.tracking = None;
        if self.trace {
            println!(
                "settings slider cancel kind={} lease={} reason={reason}",
                s.target.name(),
                s.id
            );
        }
        // Cancellation is safe to send immediately, unlike delayed updates.
        self.pump_slider(Instant::now());
        true
    }
    /// Called after all pending input dispatch, never before focus/resize
    /// events. Cancel bypasses this delay; updates/end never do.
    pub fn pump_slider(&mut self, now: Instant) -> bool {
        let Some(s) = self.slider.as_ref() else {
            return false;
        };
        if !s.unsent() || now < s.next_send {
            return false;
        }
        let (id, target, value, phase) = (s.id, s.target, s.value, s.phase);
        if phase != SliderPhase::Canceling && !self.active_target(target) {
            return self.cancel_slider("inactive");
        }
        if phase != SliderPhase::Canceling && now >= s.deadline {
            return self.cancel_slider("timeout");
        }
        let command = match phase {
            SliderPhase::Tracking => Command::SliderUpdate { lease: id, value },
            SliderPhase::Ending => Command::SliderEnd { lease: id, value },
            SliderPhase::Canceling => Command::SliderCancel { lease: id },
        };
        let generation = self.snapshot.as_ref().map_or(0, |snap| snap.generation);
        match self.send(command, generation) {
            Ok(Some(_)) => {
                let s = self.slider.as_mut().expect("slider still active");
                s.sent_value = value;
                s.next_send = now + SLIDER_INTERVAL;
                if phase == SliderPhase::Tracking {
                    s.deadline = now + SLIDER_IDLE;
                } else {
                    s.final_sent = true;
                }
                if self.trace {
                    println!(
                        "settings slider sent kind={} lease={id} phase={} value={value}",
                        target.name(),
                        match phase {
                            SliderPhase::Tracking => "update",
                            SliderPhase::Ending => "end",
                            SliderPhase::Canceling => "cancel",
                        }
                    );
                }
                true
            }
            Ok(None) => {
                // The datagram was not sent. Only the most recent pending
                // value remains, and cancel can replace it. No packet replay.
                self.slider.as_mut().expect("slider still active").next_send =
                    now + SLIDER_INTERVAL;
                false
            }
            Err(_) => {
                self.disconnect();
                true
            }
        }
    }
    fn clear_slider(&mut self) {
        self.slider = None;
        self.state.tracking = None;
        self.state.drag = None;
    }
    fn accept_slider(&mut self, snapshot: &Snapshot) {
        let Some(s) = self.slider.as_ref() else {
            return;
        };
        let (id, target, phase, value, pin, seen) =
            (s.id, s.target, s.phase, s.value, s.pinned_device, s.seen);
        if let Some(ack) = snapshot.ack.filter(|ack| ack.sequence == id) {
            let confirmed = phase == SliderPhase::Ending
                && ack.status == AckStatus::Confirmed
                && Self::selected_device(snapshot, target) == pin
                && snapshot.slider.is_none()
                && target.level().action(value).confirmed(&snapshot.audio);
            self.state.failed = phase != SliderPhase::Canceling && !confirmed;
            if self.trace {
                println!(
                    "settings slider result kind={} lease={id} status={} generation={}",
                    target.name(),
                    if confirmed {
                        "confirmed"
                    } else if phase == SliderPhase::Canceling {
                        "cancelled"
                    } else {
                        "failed"
                    },
                    snapshot.generation
                );
            }
            self.clear_slider();
            return;
        }
        if let Some(lease) = snapshot.slider {
            if lease.id != id || lease.kind != target.level() {
                self.state.failed = true;
                self.clear_slider();
                return;
            }
            self.slider.as_mut().expect("slider active").seen = true;
            if phase != SliderPhase::Canceling
                && (Self::selected_device(snapshot, target) != pin
                    || !snapshot.capabilities.allows(target.level().kind())
                    || target.level().value(&snapshot.audio).is_none()
                    || (lease.ending && phase == SliderPhase::Tracking))
            {
                self.cancel_slider("target-changed");
            }
        } else if seen {
            // Server revoked the observed lease without a matching final
            // acknowledgment. Stop sending rather than infer success.
            self.state.failed = phase != SliderPhase::Canceling;
            self.clear_slider();
        }
    }
    /// Called only for the currently focused Sound/Display page and None on
    /// blur/leave. Coalesce non-mutating subscriptions if backpressure occurs.
    pub fn set_interest(&mut self, interest: Interest) -> bool {
        if self.desired == interest {
            return false;
        }
        self.cancel_slider("interest");
        if let Some(flight) = self.flight.as_mut() {
            if matches!(flight.action, FlightAction::Radio(_) | FlightAction::Display(_)) {
                flight.cancelled = true;
            }
        }
        self.desired = interest;
        self.refresh_requested = false;
        self.awaiting = None;
        self.presented = None;
        self.state.connected = false;
        self.state.drag = None;
        self.state.failed = false;
        self.state.radio.failed = None;
        self.state.radio.prompt = None;
        self.replied_prompt = None;
        self.flush();
        true
    }
    pub fn refresh(&mut self) -> bool {
        if self.socket.is_none()
            || self.desired == Interest::None
            || self.flight.is_some()
            || self.slider.is_some()
        {
            return false;
        }
        self.refresh_requested = true;
        self.awaiting = None;
        self.presented = None;
        self.state.connected = false;
        self.state.failed = false;
        self.state.radio.failed = None;
        self.state.drag = None;
        self.flush();
        true
    }

    fn send(&mut self, command: Command, generation: u64) -> io::Result<Option<u64>> {
        let Some(socket) = &self.socket else {
            return Err(io::Error::other("control channel closed"));
        };
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("control sequence exhausted"))?;
        let packet = Request {
            sequence,
            generation,
            command,
        }
        .encode();
        match socket.send(&packet) {
            Ok(n) if n == packet.len() => {
                self.sequence = sequence;
                Ok(Some(sequence))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
            _ => Err(io::Error::other("incomplete control packet")),
        }
    }

    pub fn flush(&mut self) {
        if self.socket.is_none() {
            return;
        }
        let generation = self.snapshot.as_ref().map_or(0, |s| s.generation);
        if self.desired != self.sent {
            match self.send(Command::Interest(self.desired), generation) {
                Ok(Some(_)) => {
                    self.sent = self.desired;
                    self.refresh_requested = false;
                    self.awaiting =
                        (self.sent != Interest::None).then(|| Instant::now() + SNAPSHOT_TIMEOUT);
                }
                Ok(None) => return,
                Err(_) => {
                    self.disconnect();
                    return;
                }
            }
        }
        if self.refresh_requested && self.sent != Interest::None {
            match self.send(Command::Refresh, generation) {
                Ok(Some(_)) => {
                    self.refresh_requested = false;
                    self.awaiting = Some(Instant::now() + SNAPSHOT_TIMEOUT);
                }
                Ok(None) => {}
                Err(_) => self.disconnect(),
            }
        }
    }

    /// Execute an explicit, released user action exactly once. A transport
    /// WouldBlock is a failed action, not_permission to retry it later.
    pub fn commit(&mut self, hit: ControlHit, expected_generation: u64) -> bool {
        let hit = hit.normalized();
        if self.ready_generation() != Some(expected_generation)
            || !self.state.permits(hit)
            || self.flight.is_some()
        {
            return false;
        }
        let action = hit.action();
        let active = match action.kind() {
            Kind::Brightness => self.desired == Interest::Display,
            _ => self.desired == Interest::Sound,
        };
        let Some(snapshot) = self.snapshot.as_ref() else {
            return false;
        };
        if !active
            || !snapshot.capabilities.allows(action.kind())
            || !action.available(&snapshot.audio)
        {
            return false;
        }
        if already_current(action, &snapshot.audio) {
            return false;
        }
        self.state.drag = None;
        self.state.failed = false;
        match self.send(Command::Set(action), expected_generation) {
            Ok(Some(sequence)) => {
                self.flight = Some(Flight {
                    sequence,
                    action: FlightAction::Audio(hit),
                    deadline: Instant::now() + ACK_TIMEOUT,
                    cancelled: false,
                });
                self.state.pending = Some(hit);
                self.state.busy = true;
                self.presented = None;
                if self.trace {
                    println!(
                        "settings control request kind={} sequence={sequence} generation={expected_generation}",
                        hit.name()
                    );
                }
                true
            }
            Ok(None) => {
                self.state.failed = true;
                self.presented = None;
                // Refresh only, never re-send the write.
                self.refresh_requested = true;
                self.state.connected = false;
                self.flush();
                true
            }
            Err(_) => {
                self.disconnect();
                true
            }
        }
    }

    /// Only an exact released, presented network action or an explicit
    /// confirmation dialog may submit this request. Secrets move once and
    /// are wiped on all success and failure paths.
    pub fn commit_radio(
        &mut self,
        action: RadioAction,
        confirmed: bool,
        secret: Option<Secret>,
        generation: u64,
    ) -> bool {
        if self.ready_generation() != Some(generation)
            || !self.state.can_radio(action)
            || self.flight.is_some()
            || !self.active_radio(action)
        {
            return false;
        }
        let request = RadioRequest {
            action,
            confirmed,
            secret,
        };
        if !request.valid_for(&self.state.radio) {
            return false;
        }
        self.state.radio.failed = None;
        match self.send(Command::Radio(request), generation) {
            Ok(Some(sequence)) => {
                self.flight = Some(Flight {
                    sequence,
                    action: FlightAction::Radio(action),
                    deadline: Instant::now() + RADIO_TIMEOUT,
                    cancelled: false,
                });
                self.state.radio.pending = Some(action.kind());
                self.state.busy = true;
                self.presented = None;
                self.replied_prompt = None;
                if self.trace {
                    println!(
                        "settings radio request kind={} sequence={sequence} generation={generation}",
                        action.name()
                    );
                }
                true
            }
            Ok(None) => {
                self.state.radio.failed = Some(action.kind());
                self.presented = None;
                self.refresh_requested = true;
                self.state.connected = false;
                self.flush();
                true
            }
            Err(_) => {
                self.disconnect();
                true
            }
        }
    }
    fn active_radio(&self, action: RadioAction) -> bool {
        matches!(
            (self.desired, action),
            (Interest::Wifi, RadioAction::Wifi(_))
                | (Interest::Bluetooth, RadioAction::Bluetooth(_))
        )
    }
    pub fn pairing_prompt(&self) -> Option<(&PairPrompt, u64)> {
        use veyra_ui::network_ipc::BluetoothAction;
        if !self.state.connected
            || self.desired != Interest::Bluetooth
            || self.sent != Interest::Bluetooth
        {
            return None;
        }
        let flight = self.flight.as_ref()?;
        if flight.cancelled {
            return None;
        }
        let FlightAction::Radio(RadioAction::Bluetooth(BluetoothAction::Pair(device))) =
            flight.action
        else {
            return None;
        };
        let snapshot = self.snapshot.as_ref()?;
        let prompt = snapshot.radio.prompt.as_ref()?;
        if prompt.device != device || self.replied_prompt == Some(prompt.token) {
            return None;
        }
        Some((prompt, snapshot.generation))
    }
    pub fn reply_pair(&mut self, response: PairResponse, generation: u64) -> bool {
        let Some((prompt, current)) = self.pairing_prompt() else {
            return false;
        };
        if current != generation
            || self.presented != Some(generation)
            || !response.valid_for(prompt)
        {
            return false;
        }
        let token = response.token;
        let accepted = response.accepted;
        match self.send(Command::PairReply(response), generation) {
            Ok(Some(_)) => {
                self.replied_prompt = Some(token);
                self.state.radio.prompt = None;
                self.presented = None;
                if self.trace {
                    println!(
                        "settings radio pair-reply accepted={accepted} generation={generation}"
                    );
                }
                true
            }
            Ok(None) => {
                // A failed datagram is not consent to retry or keep the
                // challenge alive. Cancel through interest, never auto-answer.
                self.set_interest(Interest::None);
                true
            }
            Err(_) => {
                self.disconnect();
                true
            }
        }
    }

    pub fn transport_failed(&mut self) -> bool {
        if self.socket.is_none() {
            return false;
        }
        self.disconnect();
        true
    }

    fn disconnect(&mut self) {
        let failed = self.state.failed || self.flight.is_some() || self.slider.is_some();
        self.clear_slider();
        let radio_failed = self.flight.as_ref().and_then(|f| match f.action {
            FlightAction::Radio(a) => Some(a.kind()),
            _ => None,
        });
        self.replied_prompt = None;
        let mut radio = self.state.radio.clone();
        radio.pending = None;
        radio.prompt = None;
        radio.failed = radio_failed.or(radio.failed);
        radio.wifi.capabilities = Default::default();
        radio.bluetooth.capabilities = Default::default();
        let radio_authoritative = self.state.radio_authoritative;
        self.socket = None;
        self.snapshot = None;
        self.awaiting = None;
        self.refresh_requested = false;
        self.flight = None;
        self.presented = None;
        self.state = ControlState {
            failed,
            radio,
            radio_authoritative,
            ..Default::default()
        };
        if self.trace {
            println!("settings control disconnected");
        }
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        if let Some(s) = self.slider.as_ref().filter(|s| now >= s.deadline) {
            if s.phase != SliderPhase::Canceling {
                self.state.failed = true;
                self.cancel_slider("timeout");
            } else {
                // Broker lease is no longer usable locally. Keep the
                // authoritative readback path and prohibit stale controls.
                self.clear_slider();
                self.state.connected = false;
                self.state.failed = true;
                self.presented = None;
                self.refresh_requested = self.sent != Interest::None;
                self.flush();
            }
            return true;
        }
        if self.awaiting.is_some_and(|deadline| now >= deadline) {
            self.awaiting = None;
            self.state.connected = false;
            // No change was requested merely by subscribing/refreshing.
            // Preserve any real action error without inventing a new one.
            self.presented = None;
            return true;
        }
        if self
            .flight
            .as_ref()
            .is_some_and(|flight| now >= flight.deadline)
        {
            // The action outcome is unknown. Do not repeat or assume it
            // failed to change hardware. Ask only for a fresh readback.
            if let Some(FlightAction::Radio(action)) = self.flight.as_ref().map(|f| f.action) {
                self.state.radio.pending = None;
                self.state.radio.prompt = None;
                self.state.radio.failed = Some(action.kind());
                self.replied_prompt = None;
                // Timeout is cancellation, not a reattempt. Drop interest
                // before fresh observation to stop any scan/pair operation.
                self.set_interest(Interest::None);
                self.state.radio.failed = Some(action.kind());
            }
            self.flight = None;
            self.state.pending = None;
            self.state.busy = true;
            self.state.failed = true;
            self.state.connected = false;
            self.presented = None;
            self.refresh_requested = self.sent != Interest::None;
            self.flush();
            return true;
        }
        false
    }

    fn accept(&mut self, snapshot: Snapshot) -> bool {
        if let Some(old) = &self.snapshot {
            if snapshot.generation < old.generation {
                return false;
            }
            if snapshot.generation == old.generation && snapshot != *old {
                self.disconnect();
                return true;
            }
            if snapshot == *old && self.awaiting.is_none() {
                return false;
            }
        }
        self.awaiting = None;
        self.presented = None;
        self.accept_slider(&snapshot);
        // Confirm only the exact sequence we actually issued. Unrelated
        // acknowledgments, duplicates or another client's busy event never
        // complete this action or overwrite the observed hardware value.
        let mut radio_failure = None;
        let mut radio_finished = false;
        if let Some(ack) = snapshot.ack
            && self
                .flight
                .as_ref()
                .is_some_and(|f| f.sequence == ack.sequence)
        {
            let flight = self.flight.take().expect("matched flight");
            let confirmed =
                ack.status == AckStatus::Confirmed && flight.action.confirmed(&snapshot);
            self.state.failed = !confirmed;
            self.state.pending = None;
            if let FlightAction::Radio(action) = flight.action {
                radio_finished = true;
                radio_failure = (!confirmed).then_some(action.kind());
                self.replied_prompt = None;
            }
            if self.trace {
                println!(
                    "settings control result kind={} status={} sequence={} generation={}",
                    flight.action.name(),
                    match (ack.status, confirmed) {
                        (AckStatus::Confirmed, true) => "confirmed",
                        (AckStatus::Rejected, _) => "rejected",
                        _ => "failed",
                    },
                    ack.sequence,
                    snapshot.generation
                );
            }
        }
        self.state.connected =
            self.socket.is_some() && self.desired != Interest::None && self.sent == self.desired;
        self.state.busy = snapshot.busy
            || snapshot.pending.is_some()
            || self.flight.is_some()
            || self.slider.is_some();
        self.state.output = project_endpoint(&snapshot, DeviceDirection::Output);
        self.state.input = project_endpoint(&snapshot, DeviceDirection::Input);
        self.state.brightness_writable =
            snapshot.capabilities.allows(Kind::Brightness) && snapshot.audio.brightness.is_some();
        let old_failure = self.state.radio.failed;
        self.state.radio = snapshot.radio.clone();
        self.state.display = snapshot.display.clone();
        self.state.radio_authoritative |=
            matches!(self.desired, Interest::Wifi | Interest::Bluetooth);
        if radio_finished {
            self.state.radio.pending = None;
            self.state.radio.failed = radio_failure;
        } else if let Some(FlightAction::Radio(action)) = self.flight.as_ref().map(|f| f.action) {
            self.state.radio.pending = Some(action.kind());
        } else if self.state.radio.failed.is_none() {
            self.state.radio.failed = old_failure;
        }
        if self
            .state
            .radio
            .prompt
            .as_ref()
            .is_some_and(|p| self.replied_prompt == Some(p.token))
            || self.desired != Interest::Bluetooth
            || !self.state.connected
        {
            self.state.radio.prompt = None;
        }
        self.snapshot = Some(snapshot);
        self.trace_snapshot();
        true
    }

    /// Level-triggered poll drain; malformed packet has no effect. Equal
    /// conflicting generation disconnects rather than enabling stale actions.
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        let mut buffer = [0u8; MAX_PACKET + 1];
        for _ in 0..READ_LIMIT {
            let Some(socket) = &self.socket else {
                break;
            };
            match socket.recv(&mut buffer) {
                Ok(n) if n <= MAX_PACKET => {
                    if let Some(snapshot) = Snapshot::decode(&buffer[..n]) {
                        changed |= self.accept(snapshot);
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.disconnect();
                    changed = true;
                    break;
                }
            }
            wipe(&mut buffer);
        }
        wipe(&mut buffer);
        changed
    }

    pub fn write_hardware(&self, hardware: &mut HardwareData) {
        if let Some(snapshot) = &self.snapshot {
            hardware.audio = AudioData {
                output: project_audio(&snapshot.audio.output),
                input: project_audio(&snapshot.audio.input),
                output_availability: availability(&snapshot.audio.output, &snapshot.audio.outputs),
                input_availability: availability(&snapshot.audio.input, &snapshot.audio.inputs),
            };
            hardware.brightness = snapshot
                .audio
                .brightness
                .map(|percent| BrightnessData { percent });
            hardware.brightness_availability = if hardware.brightness.is_some() {
                Availability::Present
            } else {
                Availability::Unavailable
            };
        } else {
            hardware.audio = AudioData::default();
            hardware.brightness = None;
            hardware.brightness_availability = Availability::Unavailable;
        }
    }

    fn trace_snapshot(&self) {
        if !self.trace {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let audio = &snapshot.audio;
        let output = audio.output.as_ref();
        let input = audio.input.as_ref();
        let number = |v: Option<u16>| v.map_or_else(|| "-".into(), |v| v.to_string());
        let toggle = |v: Option<bool>| v.map_or_else(|| "-".into(), |v| v.to_string());
        let selected = |direction: DeviceDirection| {
            let endpoint = self.state.endpoint(direction);
            endpoint
                .selected
                .and_then(|key| endpoint.devices.iter().position(|d| d.token == key))
                .map_or_else(|| "-".into(), |i| i.to_string())
        };
        println!(
            "settings control snapshot generation={} brightness={} output-volume={} input-volume={} output-muted={} input-muted={} output-selected={} input-selected={} output-count={} input-count={} pending={} busy={}",
            snapshot.generation,
            number(audio.brightness.map(u16::from)),
            number(output.and_then(|e| e.volume_percent)),
            number(input.and_then(|e| e.volume_percent)),
            toggle(output.and_then(|e| e.muted)),
            toggle(input.and_then(|e| e.muted)),
            selected(DeviceDirection::Output),
            selected(DeviceDirection::Input),
            self.state.output.devices.len(),
            self.state.input.devices.len(),
            snapshot.pending.map_or("none", Kind::name),
            snapshot.busy
        );
        if self.desired == Interest::Display {
            let current = snapshot.display.catalog.as_ref().and_then(|c|c.current);
            println!("settings display snapshot generation={} status={:?} mode={} scale={} heads={} trial={} writable={} extended={}",
                snapshot.generation,snapshot.display.status,
                current.map_or(0,|c|c.mode),current.map_or(0,|c|c.scale_percent),
                snapshot.display.catalog.as_ref().map_or(0,|c|c.heads.len()),
                snapshot.display.trial.as_ref().map_or(0,|t|t.seconds),
                snapshot.display.catalog.as_ref().is_some_and(|c|c.writable),
                snapshot.display.catalog.as_ref().is_some_and(|c|c.extended));
            if let Some(layout)=snapshot.display.catalog.as_ref().and_then(|c|c.layout){
                let placements=layout.entries().map(|p| format!("{}:{}:{}:{}:{}",p.config.output,p.config.mode,p.config.scale_percent,p.x,p.y)).collect::<Vec<_>>().join(",");
                println!("settings layout snapshot primary={} extended={} placements={placements}",layout.primary,layout.extended);
            }

        }
        let radio = &self.state.radio;
        let wifi = &radio.wifi;
        let bt = &radio.bluetooth;
        let current = wifi
            .current
            .and_then(|key| wifi.networks.as_ref()?.iter().position(|n| n.key == key))
            .map_or_else(|| "-".into(), |i| i.to_string());
        let devices = bt.devices.as_deref().unwrap_or_default();
        let prompt = radio.prompt.as_ref().map_or("none", |p| match p.kind {
            veyra_ui::network_ipc::PairPromptKind::EnterPin => "enter-pin",
            veyra_ui::network_ipc::PairPromptKind::EnterPasskey => "enter-passkey",
            veyra_ui::network_ipc::PairPromptKind::ConfirmPasskey(_) => "confirm-passkey",
            veyra_ui::network_ipc::PairPromptKind::ConfirmDevice => "confirm-device",
            veyra_ui::network_ipc::PairPromptKind::DisplayPin(_) => "display-pin",
            veyra_ui::network_ipc::PairPromptKind::DisplayPasskey(_) => "display-passkey",
        });
        println!(
            "settings radio snapshot generation={} wifi-enabled={} wifi-state={:?} wifi-current={} wifi-count={} bluetooth-enabled={} bluetooth-state={:?} bluetooth-count={} bluetooth-paired={} bluetooth-connected={} pending={} failed={} prompt={} busy={}",
            snapshot.generation,
            toggle(wifi.enabled),
            wifi.state,
            current,
            wifi.networks.as_ref().map_or(0, Vec::len),
            toggle(bt.enabled),
            bt.state,
            devices.len(),
            devices.iter().filter(|d| d.paired).count(),
            devices.iter().filter(|d| d.connected).count(),
            radio.pending.map_or("none", |k| k.name()),
            radio.failed.map_or("none", |k| k.name()),
            prompt,
            snapshot.busy
        );
    }
}
impl Drop for ControlClient {
    fn drop(&mut self) {
        // Best effort only; the compositor also tears down its exact child
        // channel on child exit. Do not wait or send any hardware action.
        self.cancel_slider("drop");
        if self.socket.is_some() && self.sent != Interest::None {
            let _ = self.send(
                Command::Interest(Interest::None),
                self.snapshot.as_ref().map_or(0, |s| s.generation),
            );
        }
    }
}

fn project_endpoint(snapshot: &Snapshot, direction: DeviceDirection) -> EndpointControl {
    let (endpoint, list, volume, mute, device) = match direction {
        DeviceDirection::Output => (
            &snapshot.audio.output,
            &snapshot.audio.outputs,
            Kind::OutputVolume,
            Kind::OutputMute,
            Kind::OutputDevice,
        ),
        DeviceDirection::Input => (
            &snapshot.audio.input,
            &snapshot.audio.inputs,
            Kind::InputVolume,
            Kind::InputMute,
            Kind::InputDevice,
        ),
    };
    EndpointControl {
        volume_writable: snapshot.capabilities.allows(volume)
            && endpoint
                .as_ref()
                .is_some_and(|e| e.volume_percent.is_some()),
        mute_writable: snapshot.capabilities.allows(mute)
            && endpoint.as_ref().is_some_and(|e| e.muted.is_some()),
        device_writable: snapshot.capabilities.allows(device)
            && list.as_ref().is_some_and(|l| !l.is_empty()),
        selected: endpoint.as_ref().and_then(|e| e.key),
        devices: list
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|d| DeviceChoice {
                token: d.key,
                name: d.label.clone(),
            })
            .collect(),
        devices_available: list.is_some(),
    }
}
fn project_audio(endpoint: &Option<Endpoint>) -> Option<AudioEndpoint> {
    endpoint.as_ref().map(|e| AudioEndpoint {
        name: e.name.clone(),
        volume_percent: e.volume_percent,
        muted: e.muted,
    })
}
fn availability(endpoint: &Option<Endpoint>, list: &Option<Vec<Device>>) -> Availability {
    if endpoint.is_some() {
        Availability::Present
    } else if list.as_ref().is_some_and(Vec::is_empty) {
        Availability::Absent
    } else {
        Availability::Unavailable
    }
}
fn already_current(action: Action, audio: &AudioState) -> bool {
    match action {
        Action::Brightness(v) => audio.brightness == Some(v),
        Action::OutputVolume(v) => {
            audio.output.as_ref().and_then(|e| e.volume_percent) == Some(u16::from(v))
        }
        Action::InputVolume(v) => {
            audio.input.as_ref().and_then(|e| e.volume_percent) == Some(u16::from(v))
        }
        _ => action.confirmed(audio),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veyra_ui::system_control_ipc::{Ack, Capabilities};
    fn fixture() -> (ControlClient, UnixDatagram) {
        let (ours, broker) = UnixDatagram::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        broker
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        (ControlClient::new(ours, false), broker)
    }
    fn receive(broker: &UnixDatagram) -> Request {
        let mut bytes = [0u8; MAX_PACKET];
        let n = broker.recv(&mut bytes).unwrap();
        Request::decode(&bytes[..n]).unwrap()
    }
    fn publish(broker: &UnixDatagram, client: &mut ControlClient, snapshot: &Snapshot) -> bool {
        broker.send(&snapshot.encode().unwrap()).unwrap();
        client.drain()
    }
    fn key(id: u32) -> DeviceKey {
        DeviceKey {
            id,
            serial: 1000 + u64::from(id),
        }
    }
    fn snapshot(generation: u64) -> Snapshot {
        Snapshot {
            generation,
            audio: AudioState {
                output: Some(Endpoint {
                    key: Some(key(1)),
                    name: Some("QA speaker".into()),
                    volume_percent: Some(46),
                    muted: Some(false),
                }),
                input: Some(Endpoint {
                    key: Some(key(2)),
                    name: Some("QA mic".into()),
                    volume_percent: Some(28),
                    muted: Some(false),
                }),
                outputs: Some(vec![
                    Device {
                        key: key(1),
                        label: "QA speaker".into(),
                    },
                    Device {
                        key: key(3),
                        label: "QA headset".into(),
                    },
                ]),
                inputs: Some(vec![Device {
                    key: key(2),
                    label: "QA mic".into(),
                }]),
                brightness: Some(63),
            },
            capabilities: Capabilities::all(),
            ..Default::default()
        }
    }
    fn display_snapshot(generation:u64,mode:u32,scale:u16,writable:bool)->Snapshot {
        use veyra_ui::display_ipc::*;
        let mut snap=snapshot(generation);
        snap.display=DisplayState {
            catalog:Some(DisplayCatalog {
                topology:9,
                heads:vec![
                    DisplayHead{id:1,label:"Test panel".into(),primary:true,active:true,current:Some(mode),
                        modes:vec![DisplayMode{id:1,width:1920,height:1080,refresh_mhz:60000,preferred:true},
                            DisplayMode{id:2,width:1920,height:1080,refresh_mhz:75000,preferred:false}]},
                    DisplayHead{id:2,label:"Test mirror".into(),primary:false,active:true,current:Some(1),
                        modes:vec![DisplayMode{id:1,width:1280,height:720,refresh_mhz:60000,preferred:true}]}
                ],
                current:Some(DisplayConfig{output:1,mode,scale_percent:scale}),
                writable,extended:false,layout:None,
            }),
            trial:None,
            status:DisplayStatus::Idle,
        };
        snap
    }
    #[test]
    fn display_write_requires_presented_exact_topology_and_never_projects_proposal() {
        use veyra_ui::display_ipc::*;
        let (mut client,broker)=fixture();
        assert!(client.set_interest(Interest::Display));
        assert_eq!(receive(&broker).command,Command::Interest(Interest::Display));
        let initial=display_snapshot(5,1,100,true);
        assert!(publish(&broker,&mut client,&initial));
        let target=DisplayConfig{output:1,mode:2,scale_percent:125};
        let apply=DisplayRequest::Apply{topology:9,config:target};
        assert!(!client.commit_display(apply,5));
        client.mark_presented();
        for rejected in [
            DisplayRequest::Apply{topology:8,config:target},
            DisplayRequest::Apply{topology:9,config:DisplayConfig{output:2,..target}},
            DisplayRequest::Apply{topology:9,config:DisplayConfig{mode:99,..target}},
            DisplayRequest::Apply{topology:9,config:DisplayConfig{scale_percent:110,..target}},
            DisplayRequest::Keep{token:7},
        ]{assert!(!client.commit_display(rejected,5));}
        assert!(!client.commit_display(apply,4));
        assert!(client.commit_display(apply,5));
        let request=receive(&broker);
        assert_eq!(request.command,Command::Display(apply));
        // Pending request must not alter the actual readback.
        assert_eq!(client.state.display,initial.display);
        assert!(!client.commit_display(apply,5));
        let mut applied=display_snapshot(6,2,125,true);
        applied.display.status=DisplayStatus::Applied;
        applied.display.trial=Some(DisplayTrial{token:17,seconds:15});
        applied.ack=Some(Ack{sequence:request.sequence,status:AckStatus::Confirmed});
        assert!(publish(&broker,&mut client,&applied));
        assert_eq!(client.state.display,applied.display);
        assert!(!client.state.can_set(ControlTarget::Brightness));
        assert!(!client.state.can_display(DisplayRequest::Keep{token:18}));
        assert!(!client.commit_display(DisplayRequest::Keep{token:17},6));
        client.mark_presented();
        // A ticking trial invalidates the previous frame's generation.
        let mut next=applied.clone();next.generation=7;next.display.trial.as_mut().unwrap().seconds=14;next.ack=None;
        assert!(publish(&broker,&mut client,&next));
        assert!(!client.commit_display(DisplayRequest::Keep{token:17},6));
        client.mark_presented();
        assert!(client.commit_display(DisplayRequest::Keep{token:17},7));
        let keep=receive(&broker);
        assert_eq!(keep.command,Command::Display(DisplayRequest::Keep{token:17}));
        let mut confirmed=display_snapshot(8,2,125,true);
        confirmed.display.status=DisplayStatus::Confirmed;
        confirmed.ack=Some(Ack{sequence:keep.sequence,status:AckStatus::Confirmed});
        assert!(publish(&broker,&mut client,&confirmed));
        assert!(client.state.display.trial.is_none());
        assert_eq!(client.state.display,confirmed.display);
    }
    #[test]
    fn layout_trial_rejects_legacy_and_confirms_reordered_readback() {
        use veyra_ui::display_ipc::*;
        let (mut client,broker)=fixture();
        client.set_interest(Interest::Display);let _=receive(&broker);
        let mut initial=display_snapshot(21,1,100,true);
        let c=initial.display.catalog.as_mut().unwrap();
        c.extended=true;
        let mut placements=[None;MAX_HEADS];
        placements[0]=Some(DisplayPlacement{config:c.current.unwrap(),x:0,y:0});
        placements[1]=Some(DisplayPlacement{config:DisplayConfig{output:2,mode:1,scale_percent:100},x:1920,y:0});
        let layout=DisplayLayout{primary:1,extended:true,placements};
        c.layout=Some(layout);
        let mut proposed=layout;
        proposed.placements[1].as_mut().unwrap().config.scale_percent=125;
        assert!(c.accepts_layout(proposed));
        assert!(publish(&broker,&mut client,&initial));
        client.mark_presented();
        let legacy=DisplayRequest::Apply{topology:9,config:DisplayConfig{output:1,mode:2,scale_percent:125}};
        assert!(!client.commit_display(legacy,21));
        let mut reordered=layout;reordered.placements.swap(0,5);
        assert!(!client.commit_display(DisplayRequest::ApplyLayout{topology:9,layout:reordered},21));
        let request=DisplayRequest::ApplyLayout{topology:9,layout:proposed};
        assert!(!client.commit_display(request,20));
        assert!(client.commit_display(request,21));
        let req=receive(&broker);assert_eq!(req.command,Command::Display(request));
        assert_eq!(client.state.display,initial.display);
        let mut applied=initial.clone();applied.generation=22;
        proposed.placements.swap(0,5);
        applied.display.catalog.as_mut().unwrap().layout=Some(proposed);
        applied.display.trial=Some(DisplayTrial{token:44,seconds:15});
        applied.display.status=DisplayStatus::Applied;
        applied.ack=Some(Ack{sequence:req.sequence,status:AckStatus::Confirmed});
        assert!(publish(&broker,&mut client,&applied));
        assert_eq!(client.state.display,applied.display);
        assert!(client.flight.is_none());
        assert!(!client.state.can_display(request));
        assert!(!client.commit_display(DisplayRequest::Keep{token:44},21));
        client.mark_presented();
        assert!(client.commit_display(DisplayRequest::Keep{token:44},22));
    }
    #[test]
    fn display_read_only_or_inactive_interest_cannot_apply_and_revert_needs_exact_trial() {
        use veyra_ui::display_ipc::*;
        let (mut client,broker)=fixture();
        client.set_interest(Interest::Display);let _=receive(&broker);
        let read_only=display_snapshot(1,1,100,false);
        assert!(publish(&broker,&mut client,&read_only));
        client.mark_presented();
        let apply=DisplayRequest::Apply{topology:9,config:DisplayConfig{output:1,mode:2,scale_percent:100}};
        assert!(!client.commit_display(apply,1));
        let mut trial=display_snapshot(2,2,100,true);
        trial.display.status=DisplayStatus::Applied;
        trial.display.trial=Some(DisplayTrial{token:3,seconds:9});
        assert!(publish(&broker,&mut client,&trial));
        client.mark_presented();
        assert!(!client.commit_display(DisplayRequest::Revert{token:4},2));
        assert!(client.commit_display(DisplayRequest::Revert{token:3},2));
        let r=receive(&broker);
        assert_eq!(r.command,Command::Display(DisplayRequest::Revert{token:3}));
        let mut reverted=display_snapshot(3,1,100,true);
        reverted.display.status=DisplayStatus::Reverted;
        reverted.ack=Some(Ack{sequence:r.sequence,status:AckStatus::Confirmed});
        assert!(publish(&broker,&mut client,&reverted));
        assert_eq!(client.state.display,reverted.display);
        client.set_interest(Interest::Sound);let _=receive(&broker);
        client.mark_presented();
        assert!(!client.commit_display(apply,3));
    }
    fn radio_snapshot(generation: u64) -> Snapshot {
        use veyra_ui::network_ipc::*;
        let mut snap = snapshot(generation);
        snap.radio = RadioSnapshot {
            wifi: WifiSnapshot {
                enabled: Some(true),
                state: RadioState::Connected,
                current: Some(NetworkKey(10)),
                networks: Some(vec![WifiNetwork {
                    key: NetworkKey(11),
                    label: "QA Wifi".into(),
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
                    disconnect: true,
                    remember: false,
                },
            },
            bluetooth: BluetoothSnapshot {
                enabled: Some(true),
                state: RadioState::Disconnected,
                devices: Some(vec![BluetoothDevice {
                    key: NetworkKey(21),
                    label: "QA Bluetooth".into(),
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
            },
            ..Default::default()
        };
        snap
    }
    #[test]
    fn radio_actions_require_confirmation_secret_and_exact_generation() {
        use veyra_ui::network_ipc::{NetworkKey, RadioKind, WifiAction};
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Wifi);
        receive(&broker);
        let mut initial = radio_snapshot(1);
        publish(&broker, &mut client, &initial);
        let action = RadioAction::Wifi(WifiAction::Join(NetworkKey(11)));
        assert!(!client.commit_radio(action, true, Secret::new(b"fixture-password"), 1));
        client.mark_presented();
        assert!(!client.commit_radio(action, false, Secret::new(b"fixture-password"), 1));
        assert!(!client.commit_radio(action, true, None, 1));
        assert!(!client.commit_radio(action, true, Secret::new(b"fixture-password"), 0));
        assert!(client.commit_radio(action, true, Secret::new(b"fixture-password"), 1));
        let req = receive(&broker);
        assert!(
            matches!(req.command,Command::Radio(RadioRequest{action:a,confirmed:true,secret:Some(_)} ) if a==action)
        );
        assert_eq!(client.state().radio.wifi.current, Some(NetworkKey(10)));
        assert_eq!(client.state().radio.pending, Some(RadioKind::WifiJoin));
        initial.generation = 2;
        initial.ack = Some(Ack {
            sequence: req.sequence,
            status: AckStatus::Rejected,
        });
        publish(&broker, &mut client, &initial);
        assert_eq!(client.state().radio.failed, Some(RadioKind::WifiJoin));
        assert_eq!(client.state().radio.wifi.current, Some(NetworkKey(10)));
    }
    #[test]
    fn pairing_prompt_requires_presented_exact_token_and_blur_cancels() {
        use veyra_ui::network_ipc::{BluetoothAction, NetworkKey, PairPromptKind, RadioKind};
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Bluetooth);
        receive(&broker);
        let mut pending = radio_snapshot(1);
        publish(&broker, &mut client, &pending);
        client.mark_presented();
        let action = RadioAction::Bluetooth(BluetoothAction::Pair(NetworkKey(21)));
        assert!(!client.commit_radio(action, false, None, 1));
        assert!(client.commit_radio(action, true, None, 1));
        let req = receive(&broker);
        assert!(matches!(req.command, Command::Radio(_)));
        pending.generation = 2;
        pending.busy = true;
        pending.radio.pending = Some(RadioKind::BluetoothPair);
        pending.radio.prompt = Some(PairPrompt {
            token: 22,
            device: NetworkKey(21),
            kind: PairPromptKind::ConfirmPasskey(123456),
        });
        publish(&broker, &mut client, &pending);
        let reply = || PairResponse {
            token: 22,
            accepted: true,
            secret: None,
        };
        assert!(!client.reply_pair(reply(), 2));
        client.mark_presented();
        assert!(!client.reply_pair(reply(), 1));
        assert!(!client.reply_pair(
            PairResponse {
                token: 23,
                accepted: true,
                secret: None
            },
            2
        ));
        client.set_interest(Interest::None);
        assert_eq!(receive(&broker).command, Command::Interest(Interest::None));
        assert!(!client.reply_pair(reply(), 2));
        client.set_interest(Interest::Bluetooth);
        receive(&broker);
        pending.generation = 3;
        publish(&broker, &mut client, &pending);
        client.mark_presented();
        assert!(client.pairing_prompt().is_none());
        assert!(!client.reply_pair(reply(), 3));
    }
    #[test]
    fn pairing_reply_is_once_and_no_optimistic_pairing() {
        use veyra_ui::network_ipc::{BluetoothAction, NetworkKey, PairPromptKind, RadioKind};
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Bluetooth);
        receive(&broker);
        let mut pending = radio_snapshot(1);
        publish(&broker, &mut client, &pending);
        client.mark_presented();
        let action = RadioAction::Bluetooth(BluetoothAction::Pair(NetworkKey(21)));
        assert!(client.commit_radio(action, true, None, 1));
        let pair = receive(&broker);
        pending.generation = 2;
        pending.busy = true;
        pending.radio.pending = Some(RadioKind::BluetoothPair);
        pending.radio.prompt = Some(PairPrompt {
            token: 23,
            device: NetworkKey(21),
            kind: PairPromptKind::EnterPasskey,
        });
        publish(&broker, &mut client, &pending);
        client.mark_presented();
        assert!(client.reply_pair(
            PairResponse {
                token: 23,
                accepted: true,
                secret: Secret::new(b"123456")
            },
            2
        ));
        assert!(matches!(receive(&broker).command, Command::PairReply(_)));
        assert!(!client.state().radio.bluetooth.devices.as_ref().unwrap()[0].paired);
        client.mark_presented();
        assert!(!client.reply_pair(
            PairResponse {
                token: 23,
                accepted: true,
                secret: Secret::new(b"123456")
            },
            2
        ));
        pending.generation = 3;
        pending.ack = Some(Ack {
            sequence: pair.sequence,
            status: AckStatus::Confirmed,
        });
        pending.busy = false;
        pending.radio.pending = None;
        pending.radio.prompt = None;
        pending.radio.bluetooth.devices.as_mut().unwrap()[0].paired = true;
        publish(&broker, &mut client, &pending);
        assert!(client.state().radio.bluetooth.devices.as_ref().unwrap()[0].paired);
        assert!(!client.state().busy);
    }
    fn live_slider_snapshot(generation: u64, id: u64, kind: LevelKind, ending: bool) -> Snapshot {
        use veyra_ui::system_control_ipc::SliderLease;
        let mut snap = snapshot(generation);
        snap.busy = true;
        snap.pending = Some(kind.kind());
        snap.slider = Some(SliderLease { id, kind, ending });
        snap
    }
    fn no_packet(socket: &UnixDatagram) {
        socket.set_nonblocking(true).unwrap();
        let mut bytes = [0u8; MAX_PACKET];
        let result = socket.recv(&mut bytes);
        socket.set_nonblocking(false).unwrap();
        assert!(matches!(result,Err(e)if e.kind()==io::ErrorKind::WouldBlock));
    }
    #[test]
    fn slider_begin_updates_live_latest_wins_and_final_is_absolute() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        publish(&broker, &mut client, &snapshot(1));
        let target = ControlTarget::OutputVolume;
        assert!(!client.begin_slider(target, 54, 1));
        client.mark_presented();
        assert!(client.begin_slider(target, 54, 1));
        let begin = receive(&broker);
        assert_eq!(
            begin.command,
            Command::SliderBegin {
                kind: LevelKind::OutputVolume,
                value: 54
            }
        );
        assert_eq!(client.state.drag, Some((target, 54)));
        let mut hardware = HardwareData::default();
        client.write_hardware(&mut hardware);
        assert_eq!(hardware.audio.output.unwrap().volume_percent, Some(46));
        assert!(client.state.can_set(target));
        assert!(!client.state.can_set(ControlTarget::InputVolume));
        assert!(!client.state.can_mute(DeviceDirection::Output));
        assert!(!client.begin_slider(target, 90, 1));
        for value in [58, 65, 70, 80] {
            assert!(client.update_slider(target, value));
        }
        no_packet(&broker);
        let due = client.slider.as_ref().unwrap().next_send;
        assert!(!client.pump_slider(due - Duration::from_millis(1)));
        no_packet(&broker);
        assert!(client.pump_slider(due));
        assert_eq!(
            receive(&broker).command,
            Command::SliderUpdate {
                lease: begin.sequence,
                value: 80
            }
        );
        let mut interim = live_slider_snapshot(2, begin.sequence, LevelKind::OutputVolume, false);
        interim.audio.output.as_mut().unwrap().volume_percent = Some(54);
        publish(&broker, &mut client, &interim);
        assert_eq!(client.state.drag, Some((target, 80)));
        assert!(client.slider_tracking(target));
        // An intermediate readback or unrelated ACK cannot move the thumb.
        interim.generation = 3;
        interim.ack = Some(Ack {
            sequence: begin.sequence + 100,
            status: AckStatus::Confirmed,
        });
        publish(&broker, &mut client, &interim);
        assert_eq!(client.state.drag, Some((target, 80)));
        assert!(client.update_slider(target, 88));
        assert!(client.end_slider(target, 93));
        assert_eq!(client.state.drag, Some((target, 93)));
        assert!(!client.state.can_set(target));
        no_packet(&broker);
        let due = client.slider.as_ref().unwrap().next_send;
        assert!(client.pump_slider(due));
        assert_eq!(
            receive(&broker).command,
            Command::SliderEnd {
                lease: begin.sequence,
                value: 93
            }
        );
        let mut ending = live_slider_snapshot(4, begin.sequence, LevelKind::OutputVolume, true);
        ending.audio.output.as_mut().unwrap().volume_percent = Some(80);
        publish(&broker, &mut client, &ending);
        assert_eq!(client.state.drag, Some((target, 93)));
        let mut final_read = snapshot(5);
        final_read.audio.output.as_mut().unwrap().volume_percent = Some(93);
        final_read.ack = Some(Ack {
            sequence: begin.sequence,
            status: AckStatus::Confirmed,
        });
        publish(&broker, &mut client, &final_read);
        assert!(
            client.slider.is_none()
                && client.state.drag.is_none()
                && !client.state.busy
                && !client.state.failed
        );
        assert_eq!(client.slider_value(target), Some(93));
        no_packet(&broker);
    }
    #[test]
    fn cancellation_discards_unsent_final_and_never_retries_or_rolls_back() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Display);
        receive(&broker);
        publish(&broker, &mut client, &snapshot(1));
        client.mark_presented();
        let target = ControlTarget::Brightness;
        assert!(client.begin_slider(target, 0, 1));
        let begin = receive(&broker);
        assert_eq!(
            begin.command,
            Command::SliderBegin {
                kind: LevelKind::Brightness,
                value: 5
            }
        );
        assert!(client.update_slider(target, 70));
        assert!(client.end_slider(target, 90));
        assert!(client.cancel_slider("configure"));
        assert_eq!(
            receive(&broker).command,
            Command::SliderCancel {
                lease: begin.sequence
            }
        );
        assert!(client.state.drag.is_none());
        assert!(!client.update_slider(target, 100));
        assert!(!client.end_slider(target, 100));
        assert!(!client.pump_slider(Instant::now() + Duration::from_secs(1)));
        no_packet(&broker);
        let mut cancelled = snapshot(2);
        cancelled.audio.brightness = Some(5);
        cancelled.ack = Some(Ack {
            sequence: begin.sequence,
            status: AckStatus::Rejected,
        });
        publish(&broker, &mut client, &cancelled);
        assert!(!client.state.failed && !client.state.busy);
        assert_eq!(client.slider_value(target), Some(5));
        no_packet(&broker);
    }
    #[test]
    fn input_volume_does_not_unmute_and_focus_leave_cancels() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        let mut initial = snapshot(1);
        initial.audio.input.as_mut().unwrap().muted = Some(true);
        publish(&broker, &mut client, &initial);
        client.mark_presented();
        let target = ControlTarget::InputVolume;
        assert!(client.begin_slider(target, 40, 1));
        let begin = receive(&broker);
        assert_eq!(
            begin.command,
            Command::SliderBegin {
                kind: LevelKind::InputVolume,
                value: 40
            }
        );
        assert!(client.update_slider(target, 61));
        client.set_interest(Interest::None);
        assert_eq!(
            receive(&broker).command,
            Command::SliderCancel {
                lease: begin.sequence
            }
        );
        assert_eq!(receive(&broker).command, Command::Interest(Interest::None));
        assert!(client.state.drag.is_none());
        assert!(!client.update_slider(target, 90));
        assert!(!client.pump_slider(Instant::now() + Duration::from_secs(1)));
        no_packet(&broker);
        let mut hardware = HardwareData::default();
        client.write_hardware(&mut hardware);
        assert_eq!(hardware.audio.input.unwrap().muted, Some(true));
    }
    #[test]
    fn changing_default_device_revokes_slider_before_any_new_write() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        publish(&broker, &mut client, &snapshot(1));
        client.mark_presented();
        let target = ControlTarget::OutputVolume;
        assert!(client.begin_slider(target, 55, 1));
        let begin = receive(&broker);
        assert!(client.update_slider(target, 80));
        let mut changed = live_slider_snapshot(2, begin.sequence, LevelKind::OutputVolume, false);
        changed.audio.output.as_mut().unwrap().key = Some(key(3));
        publish(&broker, &mut client, &changed);
        assert_eq!(
            receive(&broker).command,
            Command::SliderCancel {
                lease: begin.sequence
            }
        );
        assert!(!client.slider_tracking(target));
        assert!(!client.pump_slider(Instant::now() + SLIDER_INTERVAL));
        no_packet(&broker);
    }
    #[test]
    fn lease_expiry_cancels_stationary_pointer_and_ignores_revoked_generation() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        publish(&broker, &mut client, &snapshot(1));
        client.mark_presented();
        let target = ControlTarget::OutputVolume;
        assert!(client.begin_slider(target, 60, 1));
        let begin = receive(&broker);
        let active = live_slider_snapshot(2, begin.sequence, LevelKind::OutputVolume, false);
        publish(&broker, &mut client, &active);
        assert!(client.tick(Instant::now() + SLIDER_IDLE + Duration::from_secs(1)));
        assert_eq!(
            receive(&broker).command,
            Command::SliderCancel {
                lease: begin.sequence
            }
        );
        assert!(!client.update_slider(target, 90));
        let mut ended = snapshot(3);
        ended.ack = Some(Ack {
            sequence: begin.sequence,
            status: AckStatus::Failed,
        });
        publish(&broker, &mut client, &ended);
        assert!(client.slider.is_none());
        assert!(!publish(&broker, &mut client, &active));
        assert!(!client.begin_slider(target, 90, 2));
        no_packet(&broker);
    }
    #[test]
    fn release_requires_presented_generation_and_only_confirmed_snapshot_changes_value() {
        let (mut client, broker) = fixture();
        assert!(client.set_interest(Interest::Sound));
        let req = receive(&broker);
        assert_eq!(req.command, Command::Interest(Interest::Sound));
        assert_eq!(req.generation, 0);
        let initial = snapshot(1);
        assert!(publish(&broker, &mut client, &initial));
        let hit = ControlHit::Slider(ControlTarget::OutputVolume, 70);
        assert!(!client.commit(hit, 1));
        client.mark_presented();
        assert!(client.commit(hit, 1));
        let req = receive(&broker);
        assert_eq!(req.command, Command::Set(Action::OutputVolume(70)));
        assert_eq!(req.generation, 1);
        let mut hardware = HardwareData::default();
        client.write_hardware(&mut hardware);
        assert_eq!(
            hardware.audio.output.as_ref().unwrap().volume_percent,
            Some(46)
        );
        assert!(client.state().busy && !client.state().can_set(ControlTarget::OutputVolume));
        assert!(!client.commit(hit, 1));
        let mut observed = snapshot(2);
        observed.pending = Some(Kind::OutputVolume);
        observed.busy = true;
        assert!(publish(&broker, &mut client, &observed));
        let mut verified = snapshot(3);
        verified.audio.output.as_mut().unwrap().volume_percent = Some(70);
        verified.ack = Some(Ack {
            sequence: req.sequence,
            status: AckStatus::Confirmed,
        });
        assert!(publish(&broker, &mut client, &verified));
        client.write_hardware(&mut hardware);
        assert_eq!(
            hardware.audio.output.as_ref().unwrap().volume_percent,
            Some(70)
        );
        assert!(!client.state().busy && !client.state().failed);
    }

    #[test]
    fn stale_busy_unavailable_cross_page_and_device_key_cannot_mutate() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        publish(&broker, &mut client, &snapshot(1));
        client.mark_presented();
        assert!(!client.commit(ControlHit::Slider(ControlTarget::Brightness, 20), 1));
        assert!(!client.commit(
            ControlHit::Device(DeviceDirection::Output, DeviceKey { id: 3, serial: 999 }),
            1
        ));
        assert!(!client.commit(ControlHit::Device(DeviceDirection::Output, key(1)), 1));
        let mut newer = snapshot(2);
        newer.capabilities.remove(Kind::OutputDevice);
        publish(&broker, &mut client, &newer);
        assert!(!client.commit(ControlHit::Slider(ControlTarget::OutputVolume, 60), 1));
        client.mark_presented();
        assert!(!client.commit(ControlHit::Device(DeviceDirection::Output, key(3)), 2));
        client.set_interest(Interest::None);
        assert_eq!(receive(&broker).command, Command::Interest(Interest::None));
        assert!(!client.commit(ControlHit::Mute(DeviceDirection::Output, true), 2));
        assert!(!ControlState::default().can_set(ControlTarget::OutputVolume));
    }

    #[test]
    fn brightness_floor_and_rejected_ack_leave_observed_value_untouched() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Display);
        receive(&broker);
        publish(&broker, &mut client, &snapshot(1));
        client.mark_presented();
        assert!(client.commit(ControlHit::Slider(ControlTarget::Brightness, 0), 1));
        let req = receive(&broker);
        assert_eq!(req.command, Command::Set(Action::Brightness(5)));
        let mut refused = snapshot(2);
        refused.ack = Some(Ack {
            sequence: req.sequence,
            status: AckStatus::Rejected,
        });
        publish(&broker, &mut client, &refused);
        let mut hardware = HardwareData::default();
        client.write_hardware(&mut hardware);
        assert_eq!(hardware.brightness.unwrap().percent, 63);
        assert!(client.state().failed && !client.state().busy);
    }

    #[test]
    fn duplicates_and_malformed_packets_do_not_reenable_or_change_controls() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        let current = snapshot(5);
        publish(&broker, &mut client, &current);
        client.mark_presented();
        assert!(!publish(&broker, &mut client, &current));
        assert!(!publish(&broker, &mut client, &snapshot(4)));
        broker.send(b"invalid").unwrap();
        assert!(!client.drain());
        let mut conflict = current.clone();
        conflict.audio.brightness = Some(1);
        assert!(publish(&broker, &mut client, &conflict));
        assert_eq!(client.fd(), -1);
        assert!(!client.state().connected);
    }

    #[test]
    fn timeout_only_requests_readback_and_never_retries_write() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        publish(&broker, &mut client, &snapshot(1));
        client.mark_presented();
        assert!(client.commit(ControlHit::Mute(DeviceDirection::Input, true), 1));
        assert_eq!(
            receive(&broker).command,
            Command::Set(Action::InputMute(true))
        );
        assert!(client.tick(Instant::now() + ACK_TIMEOUT + Duration::from_secs(1)));
        assert_eq!(receive(&broker).command, Command::Refresh);
        assert!(!client.state().connected);
        assert!(client.state().failed);
        // A readback obtained after an unknown action outcome is fresh
        // actual data, not confirmation of the original request.
        assert!(publish(&broker, &mut client, &snapshot(2)));
        assert!(client.state().connected && client.state().failed);
    }

    #[test]
    fn missing_initial_readback_is_unavailable_not_an_action_failure() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        assert!(client.tick(Instant::now() + SNAPSHOT_TIMEOUT + Duration::from_secs(1)));
        assert!(!client.state().connected);
        assert!(!client.state().failed);
    }

    #[test]
    fn global_busy_even_without_pending_kind_disables_all_actions() {
        let (mut client, broker) = fixture();
        client.set_interest(Interest::Sound);
        receive(&broker);
        let mut busy = snapshot(1);
        busy.busy = true;
        assert!(publish(&broker, &mut client, &busy));
        client.mark_presented();
        assert!(client.state().busy);
        assert!(!client.commit(ControlHit::Slider(ControlTarget::OutputVolume, 55), 1));
    }
}
