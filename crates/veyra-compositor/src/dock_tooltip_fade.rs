//! V41's bounded shared tooltip group opacity, scheduled independently of
//! icon motion and label text changes. No work is due after the final frame.
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default)]
struct Segment {
    at: Option<Instant>,
    from: f32,
    to: f32,
    span: Duration,
}
impl Segment {
    fn sample(self, now: Instant) -> (f32, bool) {
        let Some(at) = self.at else {
            return (self.to, false);
        };
        let elapsed = now.saturating_duration_since(at);
        if elapsed >= self.span {
            return (self.to, false);
        }
        let x = elapsed.as_secs_f32() / self.span.as_secs_f32();
        let cubic = |t: f32, a: f32, b: f32| {
            let inv = 1. - t;
            3. * inv * inv * t * a + 3. * inv * t * t * b + t * t * t
        };
        // CSS cubic-bezier(.22,.72,.23,1); invert CSS x, not parameter t.
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..12 {
            let t = (lo + hi) * 0.5;
            if cubic(t, 0.22, 0.23) < x {
                lo = t
            } else {
                hi = t
            }
        }
        let y = cubic((lo + hi) * 0.5, 0.72, 1.);
        (self.from + (self.to - self.from) * y, true)
    }
    fn toward(self, at: Instant, show: bool) -> Self {
        let to = if show { 1. } else { 0. };
        if self.to == to {
            return self;
        }
        let from = self.sample(at).0;
        Self {
            at: Some(at),
            from,
            to,
            span: Duration::from_secs_f32((from - to).abs() * if show { 0.100 } else { 0.085 }),
        }
    }
}
#[derive(Default)]
pub(super) struct Fade {
    base: Segment,
    pending: Option<(Instant, bool)>,
}
impl Fade {
    fn segment(&self, now: Instant) -> Segment {
        match self.pending {
            Some((at, show)) if now >= at => self.base.toward(at, show),
            _ => self.base,
        }
    }
    pub fn schedule(&mut self, now: Instant, at: Instant, show: bool) {
        self.base = self.segment(now);
        self.pending = Some((at, show));
    }
    pub fn sample(&self, now: Instant) -> (u8, bool) {
        let segment = self.segment(now);
        let (alpha, running) = segment.sample(now);
        let alpha = (alpha * 255.).round() as u8;
        // Both easing axes are monotonic. Once the sampled u8 opacity has
        // reached the endpoint, any remaining sub-byte tail is invisible.
        // Do not advance the refresh clock for identical pixels. A delayed
        // label switch/reversal still has its own wake deadline in DockMotion.
        (alpha, running && alpha != (segment.to * 255.).round() as u8)
    }
    pub fn shift(&mut self, delta: Duration) {
        self.base.at = self.base.at.map(|at| at + delta);
        self.pending = self.pending.map(|(at, show)| (at + delta, show));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_wake_for_the_invisible_quantized_tail() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut fade = Fade::default();
        fade.schedule(t, ms(105), true);
        assert_eq!(fade.sample(ms(104)), (0, false));
        assert_eq!(fade.sample(ms(105)), (0, true));
        assert!((1..255).contains(&fade.sample(ms(135)).0));
        assert_eq!(fade.sample(ms(204)), (255, false));
        assert_eq!(fade.sample(ms(205)), (255, false));
        fade.schedule(ms(210), ms(258), false);
        assert_eq!(fade.sample(ms(257)), (255, false));
        assert_eq!(fade.sample(ms(258)), (255, true));
        assert!((1..255).contains(&fade.sample(ms(285)).0));
        assert_eq!(fade.sample(ms(342)), (0, false));
        assert_eq!(fade.sample(ms(343)), (0, false));
    }

    #[test]
    fn cancelled_reveal_and_interrupted_hide_do_not_jump() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut fade = Fade::default();
        fade.schedule(t, ms(105), true);
        fade.schedule(ms(80), ms(80), false);
        assert_eq!(fade.sample(ms(250)), (0, false));
        fade.schedule(ms(260), ms(260), true);
        fade.schedule(ms(370), ms(370), false);
        let before = fade.sample(ms(390)).0;
        assert!((1..255).contains(&before));
        fade.schedule(ms(390), ms(390), true);
        assert_eq!(fade.sample(ms(390)).0, before);
        assert_eq!(fade.sample(ms(490)), (255, false));
    }
}
