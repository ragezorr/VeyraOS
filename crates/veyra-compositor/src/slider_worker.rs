//! A single physical drag is one bounded worker lease. No queue of pointer
//! motion events: there is one latest requested value, one in-flight setter,
//! and an explicit terminal value or cancellation. All reads/writes run on the
//! existing controls worker, never on the compositor event/render loop.
use super::*;
use veyra_ui::system_control_ipc::LevelKind;

const STEP_INTERVAL: Duration = Duration::from_millis(40);
const IDLE_LIMIT: Duration = Duration::from_secs(30);
#[derive(Clone, Copy)]
pub(super) struct Mailbox {
    pub sequence: u64,
    pub revision: u64,
    pub kind: LevelKind,
    pub value: u8,
    pub ending: bool,
    pub cancelled: bool,
    pub updated: Instant,
}
pub(super) type Slot = Arc<Mutex<Option<Mailbox>>>;
fn current(slot: &Slot, sequence: u64) -> Option<Mailbox> {
    slot.lock()
        .ok()?
        .as_ref()
        .copied()
        .filter(|m| m.sequence == sequence)
}
fn publish(snapshot: &mut Snapshot, shared: &Arc<Mutex<Snapshot>>, writer: &mut UnixStream) {
    snapshot.revision = snapshot.revision.saturating_add(1);
    if let Ok(mut result) = shared.lock() {
        *result = snapshot.clone();
    }
    let _ = writer.write(&[1]);
}
fn observed(kind: LevelKind, snapshot: &Snapshot) -> Option<u8> {
    kind.value(&snapshot.audio)
}
fn observed_mute(kind: LevelKind, snapshot: &Snapshot) -> Option<bool> {
    match kind {
        LevelKind::OutputVolume => snapshot.audio.output.as_ref().and_then(|e| e.muted),
        LevelKind::InputVolume => snapshot.audio.input.as_ref().and_then(|e| e.muted),
        LevelKind::Brightness => None,
    }
}
fn exact_audio_level(kind: LevelKind, snapshot: &Snapshot, value: u8) -> bool {
    match kind {
        LevelKind::OutputVolume => {
            snapshot
                .audio
                .output
                .as_ref()
                .and_then(|e| e.volume_percent)
                == Some(u16::from(value))
                && (value != 0
                    || snapshot.audio.output.as_ref().and_then(|e| e.muted) == Some(true))
        }
        LevelKind::InputVolume => {
            snapshot.audio.input.as_ref().and_then(|e| e.volume_percent) == Some(u16::from(value))
        }
        LevelKind::Brightness => snapshot.audio.brightness == Some(value),
    }
}
fn available(mode: &Mode, snapshot: &Snapshot, kind: LevelKind) -> bool {
    mode.audio_writable()
        && snapshot.capabilities.allows(kind.kind())
        && kind.action(50).available(&snapshot.audio)
}
fn target_same(
    mode: &Mode,
    kind: LevelKind,
    audio_before: &Reading,
    audio_after: &Reading,
    brightness_before: &audio_brightness::BrightnessReading,
    brightness_after: &audio_brightness::BrightnessReading,
) -> bool {
    if matches!(mode, Mode::Fixture(_)) {
        match kind {
            LevelKind::OutputVolume => audio_before
                .state
                .output
                .as_ref()
                .and_then(|e| e.key)
                .is_some_and(|key| {
                    audio_after.state.output.as_ref().and_then(|e| e.key) == Some(key)
                }),
            LevelKind::InputVolume => audio_before
                .state
                .input
                .as_ref()
                .and_then(|e| e.key)
                .is_some_and(|key| {
                    audio_after.state.input.as_ref().and_then(|e| e.key) == Some(key)
                }),
            LevelKind::Brightness => {
                brightness_before.percent.is_some() && brightness_after.percent.is_some()
            }
        }
    } else {
        match kind {
            LevelKind::Brightness => brightness_before.same_authority(brightness_after),
            _ => audio_before.same_endpoint_identity(audio_after, kind.kind()),
        }
    }
}
#[allow(clippy::too_many_arguments)] // the single worker owns all authoritative state, bus reads and wake writer
pub(super) fn run(
    mode: &mut Mode,
    slot: &Slot,
    start: Mailbox,
    snapshot: &mut Snapshot,
    audio: &mut Reading,
    brightness: &mut audio_brightness::BrightnessReading,
    shared: &Arc<Mutex<Snapshot>>,
    writer: &mut UnixStream,
    stop: &AtomicBool,
    trace: bool,
) {
    let sequence = start.sequence;
    let kind = start.kind;
    let accepted = start.revision == snapshot.revision && available(mode, snapshot, kind);
    let audio_before = audio.clone();
    let brightness_before = brightness.clone();
    let alive = || {
        !stop.load(Ordering::Acquire)
            && current(slot, sequence)
                .is_some_and(|m| !m.cancelled && m.updated.elapsed() < IDLE_LIMIT)
    };
    let mut last_desired = None;
    let mut last_observed = None;
    let mut last_mute = None;
    let mut last_start = None::<Instant>;
    let mut completed_desired = None;
    let mut failed = !accepted;
    if trace && accepted {
        eprintln!("control slider begin kind={}", kind.name());
    }
    while accepted && !failed && alive() {
        let Some(mail) = current(slot, sequence) else {
            break;
        };
        let desired = kind.normalize(mail.value);
        if last_desired != Some(desired) {
            if let Some(last) = last_start
                && last.elapsed() < STEP_INTERVAL
            {
                thread::park_timeout(STEP_INTERVAL.saturating_sub(last.elapsed()));
                continue;
            }
            // If the begin value equals the authoritative level, there is
            // no setter. A quantified raw hardware level can differ from a
            // requested integer; remember that request to avoid repeats.
            if exact_audio_level(kind, snapshot, desired) && last_desired.is_none() {
                last_desired = Some(desired);
                last_observed = observed(kind, snapshot);
                last_mute = observed_mute(kind, snapshot);
            } else {
                last_start = Some(Instant::now());
                let applied = mode.apply_slider(kind, desired, audio, brightness, &alive);
                if !applied {
                    failed = true;
                    break;
                }
                let brightness_value = brightness.percent;
                snapshot.audio = audio.state.clone();
                snapshot.audio.brightness = brightness_value;
                mode.update_shell(snapshot);
                mode.restrict_brightness(snapshot, brightness);
                last_desired = Some(desired);
                last_observed = observed(kind, snapshot);
                last_mute = observed_mute(kind, snapshot);
                if last_observed.is_none() {
                    failed = true;
                    break;
                }
                // Lightweight readback is authoritative but cannot satisfy a
                // new domain refresh or publish a new catalog.
                snapshot.read_mask = 0;
                if trace {
                    eprintln!(
                        "control slider step kind={} value={} actual={}",
                        kind.name(),
                        desired,
                        last_observed.unwrap_or_default()
                    );
                }
                publish(snapshot, shared, writer);
            }
        }
        // Re-read mailbox after each completed setter, not the stale value
        // observed before it. End includes the exact released latest value.
        let Some(latest) = current(slot, sequence) else {
            break;
        };
        if latest.ending && !latest.cancelled && last_desired == Some(kind.normalize(latest.value))
        {
            completed_desired = last_desired;
            break;
        }
        if latest.value != desired {
            continue;
        }
        // No redundant writes or busy work while the pointer is stationary.
        thread::park_timeout(IDLE_LIMIT.saturating_sub(latest.updated.elapsed()));
    }
    // A full authoritative read ONLY at the terminal boundary. Also catches
    // device changes made by another program after the last confirmed step.
    let domain = match kind {
        LevelKind::Brightness => BRIGHTNESS,
        _ => SOUND,
    };
    if domain == BRIGHTNESS {
        *brightness = mode.read_brightness_authority();
        snapshot.audio.brightness = brightness.percent;
    } else {
        *audio = mode.read_audio();
        snapshot.audio = audio.state.clone();
        snapshot.audio.brightness = brightness.percent;
    }
    mode.update_shell(snapshot);
    mode.restrict_brightness(snapshot, brightness);
    let target = target_same(
        mode,
        kind,
        &audio_before,
        audio,
        &brightness_before,
        brightness,
    );
    let readback = observed(kind, snapshot);
    // Hardware backlights quantize. The backend verified its raw level;
    // the final reread must still match that precise observed percentage.
    // Audio requires the same actual readback and original endpoint.
    // Lock and remove only our own mailbox at the terminal boundary.
    // Cancellation while the final getter was running still wins.
    let cancelled = slot.lock().map_or(true, |mut cell| {
        let cancelled = cell.as_ref().is_none_or(|m| {
            m.sequence != sequence || m.cancelled || m.updated.elapsed() >= IDLE_LIMIT
        }) || stop.load(Ordering::Acquire);
        if cell.as_ref().is_some_and(|m| m.sequence == sequence) {
            *cell = None;
        }
        cancelled
    });
    let confirmed = accepted
        && !failed
        && !cancelled
        && completed_desired.is_some()
        && target
        && available(mode, snapshot, kind)
        && readback.is_some()
        && readback == last_observed
        && observed_mute(kind, snapshot) == last_mute;
    snapshot.completed = sequence;
    snapshot.completed_ok = confirmed;
    snapshot.read_mask = domain;
    snapshot.data.failed = if !confirmed && !cancelled {
        match kind {
            LevelKind::Brightness => Some(ControlKind::Brightness),
            LevelKind::OutputVolume => Some(ControlKind::Volume),
            _ => None,
        }
    } else {
        None
    };
    if trace {
        if cancelled {
            eprintln!("control slider cancel kind={}", kind.name());
        }
        eprintln!(
            "control slider end kind={} confirmed={confirmed}",
            kind.name()
        );
    }
    publish(snapshot, shared, writer);
}
