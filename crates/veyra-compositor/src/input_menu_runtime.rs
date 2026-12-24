//! Input source menu interaction. The source of truth remains the compositor's
//! verified XKB group; no menu click optimistically changes the indicator.
use super::*;
use veyra_shell::{InputMenuAction, InputMenuView};
use veyra_ui::input_sources::Source;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresentedInputMenu {
    pub sources: Vec<Source>,
    pub active: Source,
    pub rows: Vec<(InputMenuAction, ShellRect)>,
}

#[derive(Default)]
pub(super) struct Interaction {
    presented: Option<PresentedInputMenu>,
    highlighted: Option<InputMenuAction>,
    pressed: Option<InputMenuAction>,
}

impl State {
    pub(crate) fn input_source_indicator(&self) -> Option<Source> {
        (self.input_sources_available() && self.input_sources_preferences().indicator_visible())
            .then(|| self.active_input_source())
    }

    pub(crate) fn secure_input_source_indicator(&self) -> Option<Source> {
        (self.input_sources_available() && self.input_sources_preferences().sources.len() > 1)
            .then(|| self.active_input_source())
    }

    pub(crate) fn input_menu_view(&self) -> Option<InputMenuView> {
        let active = self.input_source_indicator()?;
        let sources = &self.input_sources_preferences().sources;
        // A preference reload may be queued behind held keys. Never display
        // a menu with an invented selected source during an unresolved change.
        if !sources.contains(&active) {
            return None;
        }
        Some(InputMenuView {
            sources: sources.clone(),
            active,
            highlighted: self
                .status_menu
                .input_menu
                .highlighted
                .filter(|action| match action {
                    InputMenuAction::Select(source) => sources.contains(source),
                    InputMenuAction::Settings => true,
                }),
        })
    }

    pub(crate) fn set_input_menu_presented(&mut self, presented: Option<PresentedInputMenu>) {
        if self.status_menu.input_menu.presented == presented {
            return;
        }
        // Trace actual submitted row geometry, not intended CSS or stale hits.
        if self.banner_trace()
            && let Some(menu) = presented.as_ref()
        {
            for (action, r) in &menu.rows {
                eprintln!(
                    "desktop input source row action={action:?} center={},{} bounds={},{},{}x{} active={}",
                    r.x + r.width as i32 / 2,
                    r.y + r.height as i32 / 2,
                    r.x,
                    r.y,
                    r.width,
                    r.height,
                    u8::from(*action == InputMenuAction::Select(menu.active))
                );
            }
        }
        let geometry_changed = self
            .status_menu
            .input_menu
            .presented
            .as_ref()
            .map(|v| (&v.sources, &v.rows))
            != presented.as_ref().map(|v| (&v.sources, &v.rows));
        self.status_menu.input_menu.presented = presented;
        if geometry_changed {
            self.update_input_menu_hover();
        }
    }

    pub(super) fn reset_input_menu(&mut self) {
        self.status_menu.input_menu = Interaction::default();
    }

    fn presented_input_menu(&self) -> Option<&PresentedInputMenu> {
        if self.status_open() != Some(StatusPopup::InputSource)
            || self.session_input_blocked()
            || self.immersive()
        {
            return None;
        }
        let view = self.status_menu.input_menu.presented.as_ref()?;
        let prefs = self.input_sources_preferences();
        (self.input_sources_available() && prefs.indicator_visible() && prefs.sources == view.sources)
            .then_some(view)
    }

    fn input_menu_hit(&self) -> Option<InputMenuAction> {
        self.presented_input_menu()?
            .rows
            .iter()
            .find_map(|(action, r)| {
                r.contains(self.pointer_pos.x, self.pointer_pos.y)
                    .then_some(*action)
            })
    }

    pub(super) fn update_input_menu_hover(&mut self) {
        if self.status_open() != Some(StatusPopup::InputSource) {
            return;
        }
        let hover = self.input_menu_hit();
        if self.status_menu.input_menu.highlighted != hover {
            self.status_menu.input_menu.highlighted = hover;
            self.dirty = true;
        }
    }

    pub(super) fn start_input_menu_press(&mut self) {
        self.status_menu.input_menu.pressed = self.input_menu_hit();
    }

    pub(super) fn finish_input_menu_press(&mut self, serial: Serial, time: u32) -> bool {
        let Some(action) = self.status_menu.input_menu.pressed.take() else {
            return false;
        };
        if self.input_menu_hit() == Some(action) {
            self.apply_input_menu_action(action, serial, time);
        }
        true
    }

    fn apply_input_menu_action(&mut self, action: InputMenuAction, serial: Serial, time: u32) {
        if self.presented_input_menu().is_none() {
            return;
        }
        self.set_status_open(None);
        match action {
            InputMenuAction::Select(source) => {
                // May be queued while keys are held; UI always reads the
                // confirmed active source from the actual keyboard backend.
                self.select_input_source(source);
            }
            InputMenuAction::Settings => {
                use veyra_ui::native_lifecycle::Command;
                let opened = self
                    .try_activate_desktop_app(DesktopApp::Settings, serial)
                    .is_ok()
                    && self.desktop.as_mut().is_some_and(|desktop| {
                        desktop
                            .native_command(DesktopApp::Settings, Command::Keyboard)
                            .is_ok()
                    });
                if self.banner_trace() {
                    eprintln!(
                        "desktop input source keyboard settings sent={}",
                        u8::from(opened)
                    );
                }
            }
        }
        self.refresh_pointer_focus(serial, time);
    }

    /// Keyboard navigation is deliberately narrow. Existing Escape/held-edge
    /// handling is shared with other status popups, and guest focus is not
    /// moved unless the user explicitly chooses native Keyboard Settings.
    pub(super) fn input_menu_key(&mut self, symbol: u32, serial: Serial, time: u32) -> bool {
        if self.status_open() != Some(StatusPopup::InputSource) {
            return false;
        }
        use smithay::input::keyboard::keysyms;
        if matches!(
            symbol,
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space
        ) {
            if let Some(action) = self.status_menu.input_menu.highlighted {
                self.apply_input_menu_action(action, serial, time);
            }
            return true;
        }
        if !matches!(symbol, keysyms::KEY_Up | keysyms::KEY_Down) {
            return false;
        }
        if let Some(menu) = self.presented_input_menu() {
            let len = menu.rows.len();
            if len > 0 {
                let index = self
                    .status_menu
                    .input_menu
                    .highlighted
                    .and_then(|action| menu.rows.iter().position(|(row, _)| *row == action));
                let next = if symbol == keysyms::KEY_Up {
                    index.map_or(len - 1, |i| (i + len - 1) % len)
                } else {
                    index.map_or(0, |i| (i + 1) % len)
                };
                self.status_menu.input_menu.highlighted = Some(menu.rows[next].0);
                self.dirty = true;
            }
        }
        true
    }
}
