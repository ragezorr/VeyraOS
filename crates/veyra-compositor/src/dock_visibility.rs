//! Event-driven Dock auto-hide. The tray moves as a single geometry offset;
//! no clock is scheduled at either terminal state. Timing is Veyra tuning.
use std::time::{Duration, Instant};
use veyra_shell::Layout;

const DURATION: Duration = Duration::from_millis(190);

pub(crate) struct DockVisibility {
    from: f64,
    visible: bool,
    start: Option<Instant>,
}

impl DockVisibility {
    pub fn new(visible: bool) -> Self {
        Self {
            from: if visible { 0. } else { 1. },
            visible,
            start: None,
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    fn goal(&self) -> f64 {
        if self.visible { 0. } else { 1. }
    }

    fn phase(&self, now: Instant) -> f64 {
        let Some(start) = self.start else {
            return self.goal();
        };
        let t = (now.saturating_duration_since(start).as_secs_f64() / DURATION.as_secs_f64())
            .clamp(0., 1.);
        let ease = t * t * (3. - 2. * t);
        self.from + (self.goal() - self.from) * ease
    }

    pub fn set_visible(&mut self, visible: bool, now: Instant, reduced: bool) {
        if visible == self.visible {
            return;
        }
        self.from = self.phase(now);
        self.visible = visible;
        self.start = (!reduced && (self.from - self.goal()).abs() > f64::EPSILON).then_some(now);
    }

    pub fn active(&self, now: Instant) -> bool {
        self.start
            .is_some_and(|s| now.saturating_duration_since(s) < DURATION)
    }

    pub fn layout(&self, base: Layout, now: Instant) -> Layout {
        // The settled tray has a four-logical-point bottom gap. Moving its
        // top to the output edge is sufficient; shell suppresses all ink at
        // that terminal pose, including lifted artwork and stale badges.
        let extent = f64::from(base.dock().height + 4);
        base.with_dock_y_offset((self.phase(now) * extent).round() as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_slide_reversal_and_no_idle_wake() {
        let now = Instant::now();
        let l = Layout::new(1000, 670);
        let mut m = DockVisibility::new(false);
        let hidden = m.layout(l, now);
        assert_eq!(hidden.dock().y, 670);
        assert!(!m.active(now));
        m.set_visible(true, now, false);
        assert_eq!(m.layout(l, now), hidden);
        let mid = now + DURATION / 2;
        let half = m.layout(l, mid);
        assert!(half.dock().y > l.dock().y && half.dock().y < hidden.dock().y);
        m.set_visible(false, mid, false);
        assert_eq!(m.layout(l, mid), half);
        assert_eq!(m.layout(l, mid + DURATION), hidden);
        assert!(!m.active(mid + DURATION));
        m.set_visible(true, mid + DURATION, true);
        assert_eq!(m.layout(l, mid + DURATION), l);
        assert!(!m.active(mid + DURATION));
    }
}
