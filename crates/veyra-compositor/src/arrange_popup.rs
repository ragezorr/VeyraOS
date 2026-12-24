//! Hover timing, target ownership and paired pointer edges for the green-button menu.
use smithay::desktop::Window;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use veyra_shell::{ArrangeCell, ArrangeMenu};

const DWELL: Duration = Duration::from_millis(450);
const LEAVE: Duration = Duration::from_millis(120);

#[derive(Default)]
pub(crate) struct ArrangePopup {
    pending: Option<(Window, Instant)>,
    open: Option<(Window, ArrangeMenu)>,
    leaving: Option<Instant>,
    suppress: bool,
    capture: BTreeSet<u32>,
    pressed: Option<(Window, ArrangeCell)>,
    pub escape: bool,
}

pub(crate) enum Button {
    Forward,
    Consumed,
    Pick(Window, ArrangeCell),
}

impl ArrangePopup {
    pub fn menu(&self) -> Option<ArrangeMenu> {
        self.open.as_ref().map(|(_, menu)| *menu)
    }
    pub fn timeout(&self, now: Instant) -> Option<Duration> {
        let deadline = self
            .pending
            .as_ref()
            .map(|(_, end)| *end)
            .or(self.leaving)?;
        Some(deadline.saturating_duration_since(now))
    }
    pub fn dismiss(&mut self, suppress: bool) {
        self.pending = None;
        self.open = None;
        self.leaving = None;
        self.pressed = None;
        self.suppress = suppress;
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn update(
        &mut self,
        candidate: Option<(Window, ArrangeMenu, bool)>,
        pointer: (f64, f64),
        now: Instant,
    ) {
        let Some((target, mut menu, unobstructed)) = candidate else {
            self.dismiss(self.suppress);
            return;
        };
        let (x, y) = pointer;
        let on_green = menu.on_green(x, y);
        if !on_green {
            self.suppress = false;
        }
        if let Some((window, current)) = self.open.as_mut() {
            if *window != target || current.body != menu.body || current.green != menu.green {
                self.dismiss(on_green);
                return;
            }
            if on_green || menu.covers(x, y) {
                self.leaving = None;
                menu.hover = menu.cell(x, y);
            } else if now >= *self.leaving.get_or_insert(now + LEAVE) {
                self.dismiss(false);
                return;
            }
            *current = menu;
            return;
        }
        if !on_green || !unobstructed || self.suppress || !self.capture.is_empty() {
            self.pending = None;
            return;
        }
        match &self.pending {
            Some((w, deadline)) if *w == target && now >= *deadline => {
                self.pending = None;
                if std::env::var("VEYRA_WINDOW_ARRANGE_TRACE").as_deref() == Ok("1") {
                    let r = menu.body;
                    eprintln!(
                        "window arrange popup x={} y={} w={} h={}",
                        r.x, r.y, r.width, r.height
                    );
                }
                self.open = Some((target, menu));
            }
            Some((w, _)) if *w == target => {}
            _ => self.pending = Some((target, now + DWELL)),
        }
    }

    pub fn button(&mut self, code: u32, pressed: bool, pointer: (f64, f64)) -> Button {
        let (x, y) = pointer;
        if !pressed {
            if !self.capture.remove(&code) {
                return Button::Forward;
            }
            if code == 0x110
                && let Some((window, cell)) = self.pressed.take()
                && self
                    .open
                    .as_ref()
                    .is_some_and(|(w, m)| *w == window && m.cell(x, y) == Some(cell))
            {
                self.dismiss(true);
                return Button::Pick(window, cell);
            }
            return Button::Consumed;
        }
        let Some((window, menu)) = self.open.as_ref() else {
            self.pending = None;
            // A different button remains captured across the dismissing
            // press. Do not split a multi-button gesture between surfaces.
            if !self.capture.is_empty() {
                self.capture.insert(code);
                return Button::Consumed;
            }
            self.suppress = true;
            return Button::Forward;
        };
        if menu.on_green(x, y) {
            self.dismiss(true);
            return Button::Forward;
        }
        self.capture.insert(code);
        if let Some(cell) = menu.cell(x, y) {
            if code == 0x110 {
                self.pressed = Some((window.clone(), cell));
            }
        } else if !menu.covers(x, y) {
            self.dismiss(true);
        }
        Button::Consumed
    }
}
