//! Startup feedback for a real, newly spawned application, not for window mapping.
//! A short movement of only the artwork. Time and amplitude are Veyra tuning;
//! Apple documents the bounce, not a public Golden Gate timing constant.
use std::time::{Duration, Instant};
use veyra_shell::{App, DockLaunchPose};

const SPAN: Duration = Duration::from_millis(410);
fn running(start: Option<Instant>, now: Instant) -> bool {
    start.is_some_and(|s| now.saturating_duration_since(s) < SPAN)
}
fn lift(start: Option<Instant>, now: Instant) -> u8 {
    let Some(start) = start else { return 0 };
    let t = now.saturating_duration_since(start).as_secs_f32() / SPAN.as_secs_f32();
    if t >= 1.0 {
        return 0;
    };
    (4.0 * t * (1.0 - t) * 255.0).round() as u8
}

#[derive(Default)]
pub(crate) struct Launches {
    pub native: [Option<Instant>; App::COUNT],
}

impl Launches {
    pub(crate) fn frame(
        &self,
        now: Instant,
        slots: &[crate::external_dock::Slot],
    ) -> (DockLaunchPose, bool) {
        let mut pose = DockLaunchPose {
            native: self.native.map(|s| lift(s, now)),
            ..Default::default()
        };
        let mut active = self.native.iter().any(|&s| running(s, now));
        for (offset, slot) in pose.external.iter_mut().zip(slots) {
            *offset = lift(slot.launch_started, now);
            active |= running(slot.launch_started, now);
        }
        (pose, active)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_finite_arc_and_exact_rest() {
        let t = Instant::now();
        let start = Some(t);
        assert_eq!(lift(None, t), 0);
        assert_eq!(lift(start, t), 0);
        assert_eq!(lift(start, t + SPAN / 2), 255);
        assert!(lift(start, t + SPAN / 4) > 100);
        assert_eq!(lift(start, t + SPAN), 0);
        assert!(!running(start, t + SPAN));
    }
}
