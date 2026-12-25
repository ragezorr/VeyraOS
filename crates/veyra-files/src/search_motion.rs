//! A toolbar pose shared by painting and hit testing. A target change starts
//! at the last presented pose, not an extrapolated frame the user never saw.
use std::time::{Duration, Instant};

const FULL: u16 = 1024;
const LENGTH: Duration = Duration::from_millis(180);
const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug)]
struct Transition {
    from: u16,
    start: Instant,
    duration: Duration,
    next: Instant,
}

#[derive(Debug)]
pub struct SearchMotion {
    pose: u16,
    target: u16,
    transition: Option<Transition>,
    reduced: bool,
}

impl SearchMotion {
    pub fn new(reduced: bool) -> Self {
        Self { pose: 0, target: 0, transition: None, reduced }
    }

    pub fn fraction(&self) -> f32 {
        f32::from(self.pose) / f32::from(FULL)
    }

    pub fn progress(&self) -> u16 {
        self.pose
    }

    pub fn active(&self) -> bool {
        self.transition.is_some()
    }

    pub fn collapsing(&self) -> bool {
        self.target == 0 && self.active()
    }

    /// Called just before rendering. Between calls the pose stays immutable,
    /// so subsequent pointer events use the exact geometry last committed.
    /// Narrow layouts already show a fixed-width search field (no motion).
    pub fn update(&mut self, now: Instant, expanded: bool, can_animate: bool) -> bool {
        let target = if expanded { FULL } else { 0 };
        let old = self.pose;
        if self.reduced || !can_animate {
            self.pose = target;
            self.target = target;
            self.transition = None;
            return self.pose != old;
        }
        if target != self.target {
            self.target = target;
            self.transition = (self.pose != target).then(|| {
                // Short reversals cover a shorter distance without becoming
                // a discontinuous snap. The last presented pose is exact.
                let distance = f64::from(self.pose.abs_diff(target)) / f64::from(FULL);
                let duration = LENGTH.mul_f64(distance.max(0.35));
                Transition { from: self.pose, start: now, duration, next: now + FRAME }
            });
            return false;
        }
        let Some(mut t) = self.transition else { return false };
        if now < t.next { return false }
        let elapsed = now.saturating_duration_since(t.start);
        if elapsed >= t.duration {
            self.pose = target;
            self.transition = None;
        } else {
            let u = elapsed.as_secs_f32() / t.duration.as_secs_f32();
            let eased = u*u*(3.0-2.0*u);
            let value = f32::from(t.from) + (f32::from(target)-f32::from(t.from))*eased;
            self.pose = (value.round() as u16).clamp(t.from.min(target), t.from.max(target));
            // Stop once the quantized endpoint is reached; no idle wake.
            if self.pose == target {
                self.transition = None;
            } else {
                t.next = (now + FRAME).min(t.start + t.duration);
                self.transition = Some(t);
            }
        }
        self.pose != old
    }

    /// Milliseconds until an actual motion frame, or -1 if fully settled.
    pub fn timeout(&self, now: Instant) -> i32 {
        self.transition.map_or(-1, |t| {
            t.next.saturating_duration_since(now).as_millis().max(1) as i32
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_and_collapses_monotonically_then_stops_waking() {
        let t=Instant::now();
        let mut m=SearchMotion::new(false);
        assert!(!m.update(t,true,true));
        assert_eq!(m.fraction(),0.);
        assert!(m.active());
        let mut samples=vec![m.pose];
        for i in 1..=13 {
            m.update(t+FRAME*i,true,true);
            samples.push(m.pose);
        }
        assert_eq!(m.fraction(),1.);
        assert!(samples.windows(2).all(|w| w[0]<=w[1]));
        assert!(samples.iter().filter(|&&p| p>0&&p<FULL).count()>=8);
        assert!(!m.active());
        assert_eq!(m.timeout(t+LENGTH),-1);
        assert!(!m.update(t+LENGTH*2,true,true));
        let reverse=t+LENGTH*3;
        assert!(!m.update(reverse,false,true));
        assert!(m.collapsing());
        let mut prev=FULL;
        for i in 1..=13 {
            m.update(reverse+FRAME*i,false,true);
            assert!(m.pose<=prev);
            prev=m.pose;
        }
        assert_eq!(m.fraction(),0.);
        assert!(!m.collapsing());
        assert_eq!(m.timeout(reverse+LENGTH),-1);
    }

    #[test]
    fn reversal_preserves_last_pose_even_when_target_changes_between_frames() {
        let t=Instant::now();
        let mut m=SearchMotion::new(false);
        m.update(t,true,true);
        m.update(t+Duration::from_millis(50),true,true);
        let before=m.pose;
        assert!(before>0 && before<FULL);
        assert!(!m.update(t+Duration::from_millis(60),false,true));
        assert_eq!(m.pose,before);
        m.update(t+Duration::from_millis(80),false,true);
        let reversing=m.pose;
        assert!(reversing<before);
        assert!(!m.update(t+Duration::from_millis(85),true,true));
        assert_eq!(m.pose,reversing);
        m.update(t+Duration::from_millis(101),true,true);
        assert!(m.pose>reversing);
        m.update(t+Duration::from_millis(300),true,true);
        assert_eq!(m.pose,FULL);
        assert_eq!(m.timeout(t+LENGTH*3),-1);
    }

    #[test]
    fn reduced_motion_and_fixed_width_snap_without_poll_timer() {
        let t=Instant::now();
        for (reduced, can_animate) in [(true,true),(false,false)] {
            let mut m=SearchMotion::new(reduced);
            assert!(m.update(t,true,can_animate));
            assert_eq!(m.pose,FULL);
            assert_eq!(m.timeout(t),-1);
            assert!(m.update(t,false,can_animate));
            assert_eq!(m.pose,0);
            assert_eq!(m.timeout(t),-1);
        }
    }
}
