//! Only validated title-drag grabs of native windows arm this recognizer.
//! Measure in compositor coordinates: a dragged window follows the pointer,
//! so the client's local positions cannot distinguish a move from a click.
use smithay::utils::{Logical, Point};
use std::time::{Duration, Instant};

const CLICK_SLOP_SQUARED: f64 = 16.;
const MAX_HOLD: Duration = Duration::from_millis(400);
const DOUBLE_CLICK: Duration = Duration::from_millis(380);

struct Click<T> {
    window: T,
    at: Point<f64, Logical>,
    time: Instant,
    press: u64,
}

pub(super) struct TitleClicks<T> {
    armed: Option<Click<T>>,
    previous: Option<Click<T>>,
    press: u64,
}

impl<T> Default for TitleClicks<T> {
    fn default() -> Self {
        Self {
            armed: None,
            previous: None,
            press: 0,
        }
    }
}

fn within(a: Point<f64, Logical>, b: Point<f64, Logical>) -> bool {
    let delta = a - b;
    delta.x.mul_add(delta.x, delta.y * delta.y) <= CLICK_SLOP_SQUARED
}

impl<T: Eq> TitleClicks<T> {
    pub(super) fn press(&mut self) {
        self.press = self.press.wrapping_add(1);
        self.armed = None;
    }

    pub(super) fn arm(&mut self, window: T, at: Point<f64, Logical>, time: Instant) {
        self.armed.get_or_insert(Click {
            window,
            at,
            time,
            press: self.press,
        });
    }

    pub(super) fn motion(&mut self, at: Point<f64, Logical>) {
        if self
            .armed
            .as_ref()
            .is_some_and(|click| !within(click.at, at))
        {
            self.armed = None;
            self.previous = None;
        }
    }

    pub(super) fn release(&mut self, at: Point<f64, Logical>, time: Instant) -> Option<T> {
        let previous = self.previous.take();
        let click = self.armed.take()?;
        if !within(click.at, at) || time.saturating_duration_since(click.time) > MAX_HOLD {
            return None;
        }
        if previous.is_some_and(|previous| {
            previous.window == click.window
                && previous.press.wrapping_add(1) == click.press
                && time.saturating_duration_since(previous.time) <= DOUBLE_CLICK
                && within(previous.at, at)
        }) {
            // A third click after a recognized double-click starts a new
            // pair; we must not toggle twice on a triple-click.
            return Some(click.window);
        }
        self.previous = Some(Click { time, at, ..click });
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(
        clicks: &mut TitleClicks<u8>,
        window: u8,
        position: (f64, f64),
        now: Instant,
    ) -> Option<u8> {
        clicks.press();
        clicks.arm(window, position.into(), now);
        clicks.release(position.into(), now + Duration::from_millis(20))
    }

    #[test]
    fn title_double_click_consumes_both_clicks() {
        let now = Instant::now();
        let mut clicks = TitleClicks::default();
        assert_eq!(click(&mut clicks, 1, (70., 57.), now), None);
        assert_eq!(
            click(&mut clicks, 1, (71., 58.), now + Duration::from_millis(100)),
            Some(1)
        );
        assert_eq!(
            click(&mut clicks, 1, (71., 58.), now + Duration::from_millis(200)),
            None
        );
    }

    #[test]
    fn motion_out_and_back_does_not_become_a_double_click() {
        let now = Instant::now();
        let mut clicks = TitleClicks::default();
        assert_eq!(click(&mut clicks, 1, (70., 57.), now), None);
        clicks.press();
        clicks.arm(1, (70., 57.).into(), now + Duration::from_millis(100));
        clicks.motion((85., 57.).into());
        assert_eq!(
            clicks.release((70., 57.).into(), now + Duration::from_millis(140)),
            None
        );
        assert_eq!(
            click(&mut clicks, 1, (70., 57.), now + Duration::from_millis(200)),
            None
        );
    }

    #[test]
    fn time_target_distance_and_intervening_presses_are_required() {
        let now = Instant::now();
        for (id, x, ms, intervening) in [
            (2, 70., 200, false),
            (1, 76., 200, false),
            (1, 70., 390, false),
            (1, 70., 200, true),
        ] {
            let mut clicks = TitleClicks::default();
            assert_eq!(click(&mut clicks, 1, (70., 57.), now), None);
            if intervening {
                clicks.press(); // click went to another control, not title
            }
            assert_eq!(
                click(&mut clicks, id, (x, 57.), now + Duration::from_millis(ms)),
                None
            );
        }
    }
}
