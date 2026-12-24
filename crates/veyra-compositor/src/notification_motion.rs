//! Presentation timing for the Notification Center and its transient demo banner.
//! The caller supplies local monotonic frame times and owns redraw scheduling.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MotionKind {
    Center,
    CenterExit,
    Banner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MotionFrame {
    /// Positive logical pixels right of the settled position; shared by draw and hit-test.
    pub(crate) offset_x: i32,
    /// Opacity of the Center's regional backdrop mask (not the card/text opacity).
    /// The Banner has no regional mask and always returns zero here.
    pub(crate) backdrop_alpha: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotificationMotion {
    kind: MotionKind,
    started: Instant,
    travel: i32,
    slowdown: u32,
    from: Option<MotionFrame>,
}

const CENTER_TIME: Duration = Duration::from_millis(400);
const CENTER_BACKDROP_TIME: Duration = Duration::from_millis(300);
const CENTER_CLOSE_TIME: Duration = Duration::from_millis(230);
const CENTER_CLOSE_BACKDROP_TIME: Duration = Duration::from_millis(300);
const BANNER_TIME: Duration = Duration::from_millis(220);

impl NotificationMotion {
    /// Start an entrance. `center_travel` is the panel width plus the right
    /// gutter; the Banner instead always uses the V41 17px entrance travel.
    pub(crate) fn new(kind: MotionKind, started: Instant, center_travel: i32) -> Self {
        Self {
            kind,
            started,
            slowdown: 1,
            from: None,
            travel: match kind {
                MotionKind::Center | MotionKind::CenterExit => center_travel.max(0),
                MotionKind::Banner => 17,
            },
        }
    }

    /// Dismiss the Center from its current visual frame, including an
    /// entrance in flight. Position and blur alpha are continuous at reversal.
    /// The caller keeps the regional mask fixed in output coordinates.
    pub(crate) fn closing_center(started: Instant, center_travel: i32, from: MotionFrame) -> Self {
        let mut motion = Self::new(MotionKind::CenterExit, started, center_travel);
        motion.travel = motion.travel.max(from.offset_x);
        motion.from = Some(from);
        motion
    }

    /// Reopen during an exit. The first frame keeps the currently visible
    /// offset and regional opacity, then follows the normal entrance timing.
    pub(crate) fn reopening_center(
        started: Instant,
        center_travel: i32,
        from: MotionFrame,
    ) -> Self {
        let mut motion = Self::new(MotionKind::Center, started, center_travel);
        motion.from = Some(from);
        motion
    }

    pub(crate) fn with_slowdown(mut self, factor: u32) -> Self {
        self.slowdown = factor.max(1);
        self
    }

    fn elapsed(self, now: Instant) -> Duration {
        now.saturating_duration_since(self.started) / self.slowdown
    }

    /// Sample translation and regional blur independently at one monotonic time.
    pub(crate) fn sample(self, now: Instant) -> MotionFrame {
        let elapsed = self.elapsed(now);
        let p = fraction(elapsed, self.duration());
        let (offset, backdrop_alpha) = match self.kind {
            MotionKind::Center => {
                // Critically damped approximation of the release-era
                // frame measurements: no overshoot, small settling tail.
                let curve = |seconds: f64| (1. + 22. * seconds) * (-22. * seconds).exp();
                let tail = curve(CENTER_TIME.as_secs_f64());
                let remaining = (curve(p * CENTER_TIME.as_secs_f64()) - tail) / (1. - tail);
                let samples = [0., 0.21, 0.44, 0.64, 0.77, 0.87, 0.92, 0.96, 0.98, 1.];
                let t = fraction(elapsed, CENTER_BACKDROP_TIME) * (samples.len() - 1) as f64;
                let i = (t as usize).min(samples.len() - 2);
                let opacity = samples[i] + (samples[i + 1] - samples[i]) * (t - i as f64);
                let from = self.from.unwrap_or(MotionFrame {
                    offset_x: self.travel,
                    backdrop_alpha: 0,
                });
                let from_alpha = f64::from(from.backdrop_alpha);
                (
                    f64::from(from.offset_x) * remaining,
                    (from_alpha + (255. - from_alpha) * opacity).round() as u8,
                )
            }
            MotionKind::CenterExit => {
                let from = self.from.unwrap_or(MotionFrame {
                    offset_x: 0,
                    backdrop_alpha: 255,
                });
                let distance = center_close_progress(elapsed);
                let backdrop = center_close_backdrop(elapsed);
                (
                    f64::from(from.offset_x)
                        + (f64::from(self.travel) - f64::from(from.offset_x)) * distance,
                    (f64::from(from.backdrop_alpha) * backdrop).round() as u8,
                )
            }
            MotionKind::Banner => (f64::from(self.travel) * (1. - banner_ease(p)), 0),
        };
        MotionFrame {
            offset_x: offset.round() as i32,
            backdrop_alpha,
        }
    }

    /// Return whether the nominal entrance or exit duration has elapsed.
    pub(crate) fn is_finished(self, now: Instant) -> bool {
        self.elapsed(now) >= self.duration()
    }

    fn duration(self) -> Duration {
        match self.kind {
            MotionKind::CenterExit => CENTER_CLOSE_BACKDROP_TIME,
            MotionKind::Center => CENTER_TIME,
            MotionKind::Banner => BANNER_TIME,
        }
    }
}

/// Approximate the sampled rightward exit in a release-era recording;
/// monotone cubic interpolation avoids velocity jumps between video frames.
fn center_close_progress(elapsed: Duration) -> f64 {
    const KEYS: [(f64, f64); 8] = [
        (0., 0.),
        (33., 0.10),
        (67., 0.32),
        (100., 0.43),
        (133., 0.62),
        (167., 0.90),
        (200., 0.94),
        (230., 1.),
    ];
    let time = fraction(elapsed, CENTER_CLOSE_TIME) * 230.;
    let i = KEYS
        .partition_point(|(t, _)| *t <= time)
        .saturating_sub(1)
        .min(KEYS.len() - 2);
    let secant = |j: usize| (KEYS[j + 1].1 - KEYS[j].1) / (KEYS[j + 1].0 - KEYS[j].0);
    let tangent = |j: usize| {
        if j == 0 || j + 1 == KEYS.len() {
            return 0.;
        }
        let (left, right) = (secant(j - 1), secant(j));
        2. * left * right / (left + right)
    };
    let (t0, x0) = KEYS[i];
    let (t1, x1) = KEYS[i + 1];
    let step = t1 - t0;
    let t = (time - t0) / step;
    let s = 1. - t;
    let m0 = tangent(i) * step;
    let m1 = tangent(i + 1) * step;
    s * s * (1. + 2. * t) * x0 + s * s * t * m0 + t * t * (3. - 2. * t) * x1 - t * t * s * m1
}

/// Regional blur thaw reconstructed independently of the moving cards.
/// The residual tail remains after the last card is fully offscreen.
fn center_close_backdrop(elapsed: Duration) -> f64 {
    const KEYS: [(f64, f64); 11] = [
        (0., 1.),
        (20., 0.88),
        (53., 0.69),
        (86., 0.56),
        (119., 0.43),
        (152., 0.19),
        (185., 0.13),
        (218., 0.06),
        (251., 0.055),
        (284., 0.02),
        (300., 0.),
    ];
    let time = fraction(elapsed, CENTER_CLOSE_BACKDROP_TIME) * 300.;
    let i = KEYS
        .partition_point(|(t, _)| *t <= time)
        .saturating_sub(1)
        .min(KEYS.len() - 2);
    let (t0, a0) = KEYS[i];
    let (t1, a1) = KEYS[i + 1];
    a0 + (a1 - a0) * ((time - t0) / (t1 - t0))
}

fn fraction(elapsed: Duration, duration: Duration) -> f64 {
    (elapsed.as_secs_f64() / duration.as_secs_f64()).min(1.)
}

fn cubic(t: f64, a: f64, b: f64) -> f64 {
    let s = 1. - t;
    3. * s * s * t * a + 3. * s * t * t * b + t * t * t
}

/// V41 cubic-bezier(.2,.8,.2,1) inverted on the time axis, without fading.
fn banner_ease(progress: f64) -> f64 {
    if progress == 0. || progress == 1. {
        return progress;
    }
    let (mut low, mut high) = (0., 1.);
    for _ in 0..18 {
        let mid = (low + high) * 0.5;
        if cubic(mid, 0.2, 0.2) < progress {
            low = mid;
        } else {
            high = mid;
        }
    }
    cubic((low + high) * 0.5, 0.8, 1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_exit_matches_sampled_frames_and_keeps_a_short_backdrop_tail() {
        let start = Instant::now();
        let from = MotionFrame {
            offset_x: 0,
            backdrop_alpha: 255,
        };
        let motion = NotificationMotion::closing_center(start, 354, from);
        for (ms, x) in [
            (0, 0),
            (33, 35),
            (67, 113),
            (100, 152),
            (133, 219),
            (167, 319),
            (200, 333),
            (230, 354),
        ] {
            assert_eq!(motion.sample(start + Duration::from_millis(ms)).offset_x, x);
        }
        assert_eq!(
            motion
                .sample(start + Duration::from_millis(152))
                .backdrop_alpha,
            48
        );
        assert!(motion.sample(start + CENTER_CLOSE_TIME).backdrop_alpha > 0);
        assert!(!motion.is_finished(start + Duration::from_millis(299)));
        assert_eq!(
            motion
                .sample(start + CENTER_CLOSE_BACKDROP_TIME)
                .backdrop_alpha,
            0
        );
        assert!(motion.is_finished(start + CENTER_CLOSE_BACKDROP_TIME));
    }

    #[test]
    fn center_exit_reverses_partial_entrance_without_a_pixel_or_alpha_jump() {
        let beginning = Instant::now();
        let m = NotificationMotion::new(MotionKind::Center, beginning, 354);
        let reversal = beginning + Duration::from_millis(105);
        let from = m.sample(reversal);
        let closing = NotificationMotion::closing_center(reversal, 354, from).with_slowdown(4);
        assert_eq!(closing.sample(reversal), from);
        let mut prev = from;
        for ms in 1..=1200 {
            let next = closing.sample(reversal + Duration::from_millis(ms));
            assert!(next.offset_x >= prev.offset_x);
            assert!(next.backdrop_alpha <= prev.backdrop_alpha);
            prev = next;
        }
        assert_eq!(
            prev,
            MotionFrame {
                offset_x: 354,
                backdrop_alpha: 0
            }
        );
        assert!(closing.is_finished(reversal + Duration::from_millis(1200)));
    }

    #[test]
    fn reopening_from_a_partial_exit_has_no_jump() {
        let beginning = Instant::now();
        let m = NotificationMotion::new(MotionKind::CenterExit, beginning, 354);
        let reversal = beginning + Duration::from_millis(105);
        let from = m.sample(reversal);
        let reopening = NotificationMotion::reopening_center(reversal, 354, from);
        assert_eq!(reopening.sample(reversal), from);
        let mut prev = from;
        for ms in 1..=400 {
            let next = reopening.sample(reversal + Duration::from_millis(ms));
            assert!(next.offset_x <= prev.offset_x);
            assert!(next.backdrop_alpha >= prev.backdrop_alpha);
            prev = next;
        }
        assert_eq!(
            prev,
            MotionFrame {
                offset_x: 0,
                backdrop_alpha: 255
            }
        );
    }

    #[test]
    fn center_matches_observed_progress_and_finishes_at_400() {
        let start = Instant::now();
        let m = NotificationMotion::new(MotionKind::Center, start, 354);
        let sample = |ms| m.sample(start + Duration::from_millis(ms));
        assert_eq!(
            sample(0),
            MotionFrame {
                offset_x: 354,
                backdrop_alpha: 0
            }
        );
        assert!((120..=130).contains(&sample(100).offset_x));
        assert_eq!(
            sample(400),
            MotionFrame {
                offset_x: 0,
                backdrop_alpha: 255
            }
        );
        assert!(!m.is_finished(start + Duration::from_millis(399)));
        assert!(m.is_finished(start + Duration::from_millis(400)));
    }

    #[test]
    fn center_backdrop_fades_separately_without_fading_the_cards() {
        let start = Instant::now();
        let m = NotificationMotion::new(MotionKind::Center, start, 354);
        let halfway = m.sample(start + Duration::from_millis(110));
        assert!((170..=178).contains(&halfway.backdrop_alpha));
        assert!((95..=115).contains(&halfway.offset_x));
        let backdrop_done = m.sample(start + CENTER_BACKDROP_TIME);
        assert_eq!(backdrop_done.backdrop_alpha, 255);
        assert!(backdrop_done.offset_x > 0);
    }

    #[test]
    fn banner_follows_v41_bezier_and_has_no_regional_mask() {
        let start = Instant::now();
        let m = NotificationMotion::new(MotionKind::Banner, start, 400);
        assert_eq!(m.sample(start).offset_x, 17);
        assert!((banner_ease(0.5) - 0.94607946).abs() < 0.00001);
        assert_eq!(m.sample(start + Duration::from_millis(110)).offset_x, 1);
        assert_eq!(
            m.sample(start + BANNER_TIME),
            MotionFrame {
                offset_x: 0,
                backdrop_alpha: 0
            }
        );
        assert!(m.is_finished(start + BANNER_TIME));
    }

    #[test]
    fn sampled_offsets_only_decrease_and_blur_only_increases() {
        let start = Instant::now();
        for kind in [MotionKind::Center, MotionKind::Banner] {
            let m = NotificationMotion::new(kind, start, 354);
            let mut prev = m.sample(start);
            for ms in 1..=500 {
                let frame = m.sample(start + Duration::from_millis(ms));
                assert!(frame.offset_x <= prev.offset_x);
                assert!(frame.backdrop_alpha >= prev.backdrop_alpha);
                prev = frame;
            }
        }
    }
}
