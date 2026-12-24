//! Modal overview/switcher policy. No host commands, screenshots or guest
//! input forwarding; a selection is a real, still-mapped Window handle.
use super::*;
use crate::{
    app_switcher::{Candidate, Identity, Switcher, SwitcherView},
    overview_render::SpaceRenderState,
    spaces::{MAX_SPACES, SpaceId},
    spaces_layout::{SpaceHit, SpaceInput, SpacesLayout},
    window_overview::{OverviewInput, OverviewLayout, OverviewMode},
};
use std::{
    borrow::Cow,
    hash::{DefaultHasher, Hash, Hasher},
};

const MAX_WORKSPACE_WINDOWS: usize = 64;
const OVERVIEW_DURATION: Duration = Duration::from_millis(240);
const OVERVIEW_EXIT_DURATION: Duration = Duration::from_millis(180);
const SPACE_REFLOW_DURATION: Duration = Duration::from_millis(300);

struct SpaceReflow {
    from_spaces: SpacesLayout<SpaceId>,
    from_windows: OverviewLayout<Window>,
    started: Instant,
}
impl SpaceReflow {
    fn phase(&self, now: Instant) -> f64 {
        let p = (now.saturating_duration_since(self.started).as_secs_f64()
            / SPACE_REFLOW_DURATION.as_secs_f64())
        .clamp(0., 1.);
        p * p * (3. - 2. * p)
    }
}

pub(super) struct Closing {
    start: Instant,
    initial_progress: f64,
    selected: Option<Window>,
}

pub(super) struct SpaceDrag {
    window: Window,
    initial: Rectangle<i32, Logical>,
    origin: Point<f64, Logical>,
    revision: u64,
    active: bool,
}

pub(super) struct SpacePanel {
    layout: SpacesLayout<SpaceId>,
    hovered: Option<SpaceId>,
    close_hovered: Option<SpaceId>,
    plus_hovered: bool,
    view_revision: u64,
    presented_revision: Option<u64>,
    drag: Option<SpaceDrag>,
    reflow: Option<SpaceReflow>,
}

pub(super) enum Overlay {
    Windows {
        layout: OverviewLayout<Window>,
        identity: Option<Identity<Window>>,
        opened: Instant,
        presented: bool,
        hover: Option<Window>,
        closing: Option<Closing>,
        spaces_panel: Option<Box<SpacePanel>>,
    },
    Apps {
        switcher: Switcher<Window>,
        presented: bool,
    },
}

#[derive(PartialEq, Eq)]
pub(super) enum Pick {
    Blank,
    Window(Window),
    Space {
        hit: SpaceHit<SpaceId>,
        revision: u64,
    },
}

fn mode_name(mode: OverviewMode) -> &'static str {
    match mode {
        OverviewMode::MissionControl => "mission-control",
        OverviewMode::AppExpose => "app-expose",
    }
}

pub(super) fn window_token(window: &Window) -> String {
    // Window's Hash tracks its compositor-side identity, not its non-global
    // per-client Wayland object number, so debug tracing can disambiguate peers.
    let mut h = DefaultHasher::new();
    window.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn window_title(window: &Window) -> String {
    window
        .toplevel()
        .and_then(|top| {
            with_states(top.wl_surface(), |states| {
                states
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .and_then(|data| data.lock().ok())
                    .and_then(|attrs| attrs.title.as_deref().map(safe_external_title))
            })
        })
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Окно".into())
}

impl State {
    /// Cached ownership is rechecked against the live, verified slot at the
    /// operation boundary. Merely advertising another app's ID is not grouping.
    fn workspace_identity(&self, window: &Window, verify: bool) -> Identity<Window> {
        if let Some(app) = self.window_transition_app(window) {
            return Identity::Native(app);
        }
        if let Some(bound) = self.external_windows.iter().find(|bound| {
            bound.window == *window
                && self.external_dock.index(&bound.id).is_some()
                && window
                    .toplevel()
                    .is_some_and(|top| matches_toplevel_app_id(top.wl_surface(), &bound.id))
        }) && (!verify || self.external_minimize_verified(window))
        {
            return Identity::Verified(bound.id.clone());
        }
        Identity::Window(window.clone())
    }

    fn workspace_tile(&self, window: &Window) -> Option<&Tile> {
        self.tiles
            .iter()
            .find(|tile| tile.window == *window && tile.mapped && tile.accessory_owner.is_none())
    }

    pub(super) fn workspace_ready(&self) -> bool {
        self.desktop.is_some()
            && self.space_slide.is_none()
            && self.workspace_buttons.is_empty()
            && self.drag.is_none()
            && self.resize_grab.is_none()
            && self.dock_drag.is_none()
            && self.decoration_pressed.is_none()
            && self.status_menu.intercepted.is_empty()
            && self.dock_context_intercepted.is_empty()
            && self.decoration_intercepted.is_empty()
            && self.animation_intercepted_buttons.is_empty()
            && self.resize_intercepted_buttons.is_empty()
            && self
                .desktop
                .as_ref()
                .is_none_or(|desktop| desktop.pressed.is_none())
            && self
                .seat
                .get_pointer()
                .is_none_or(|pointer| !pointer.is_grabbed() || self.xdg_pointer_grabbed())
    }

    fn prepare_workspace_overlay(&mut self, serial: Serial, time: u32) {
        self.dismiss_xdg_grab(serial, time);
        self.close_dock_context();
        self.cancel_dock_drag();
        self.set_status_open(None);
        self.status_menu.activating = None;
        self.status_menu.banner_presented = None;
        self.update_banner_hover(false, Instant::now());
        self.arrange_popup.dismiss(false);
        self.decoration_hover = None;
        self.title_clicks = TitleClicks::default();
        self.dock_hover_enabled = false;
        if let Some(desktop) = &mut self.desktop {
            desktop.pressed = None;
        }
        self.workspace_pressed = None;
        // Keep the compositor's active window/stack unchanged while removing
        // the guest keyboard focus. Host Alt/Shift state still gets tracked by
        // Smithay without sending shortcut or modifier events to any guest.
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, None, serial);
        }
        self.refresh_pointer_focus(serial, time);
        self.dirty = true;
    }

    pub(super) fn open_dock_overview(
        &mut self,
        target: &DockContextTarget,
        captured: &[Window],
        serial: Serial,
        time: u32,
    ) -> bool {
        let identity = match target {
            DockContextTarget::Native(app) => Identity::Native(*app),
            DockContextTarget::External(id) => Identity::Verified(id.clone()),
            DockContextTarget::System(_) => return false,
        };
        let windows = captured
            .iter()
            .filter(|window| self.dock_menu_window_owned(target, window))
            .cloned()
            .collect::<Vec<_>>();
        if !windows.iter().any(|window| self.spaces.is_current(window)) {
            if let Some(destination) = windows.iter().find_map(|window| {
                self.workspace_tile(window)
                    .filter(|tile| self.tile_visible_anywhere(tile))?;
                self.spaces.space_of(window)
            }) {
                self.switch_space(destination, None, false, serial, time);
            }
        }
        self.open_workspace_overview(
            OverviewMode::AppExpose,
            Some(identity),
            Some(&windows),
            serial,
            time,
        )
    }

    pub(super) fn open_workspace_overview(
        &mut self,
        mode: OverviewMode,
        identity: Option<Identity<Window>>,
        captured: Option<&[Window]>,
        serial: Serial,
        time: u32,
    ) -> bool {
        if !self.workspace_ready() {
            return false;
        }
        let identity = if mode == OverviewMode::AppExpose {
            let Some(app) = identity.or_else(|| {
                self.focus
                    .as_ref()
                    .map(|window| self.workspace_identity(window, true))
            }) else {
                return false;
            };
            Some(app)
        } else {
            None
        };
        let windows = self.overview_inputs(identity.as_ref(), captured);
        let spaces_panel =
            (mode == OverviewMode::MissionControl).then(|| Box::new(self.new_space_panel(false)));
        let layout = if let Some(panel) = &spaces_panel {
            OverviewLayout::with_spaces_height(
                mode,
                self.extent,
                &windows,
                panel.layout.strip.size.h,
            )
        } else {
            OverviewLayout::new(mode, self.extent, &windows)
        };
        if layout.entries.is_empty() && mode != OverviewMode::MissionControl {
            return false;
        }
        if self.banner_trace() {
            eprintln!(
                "overview open mode={} windows={}",
                mode_name(mode),
                layout.entries.len()
            );
        }
        self.workspace_overlay = Some(Overlay::Windows {
            layout,
            identity,
            opened: Instant::now(),
            presented: false,
            hover: None,
            closing: None,
            spaces_panel,
        });
        self.prepare_workspace_overlay(serial, time);
        true
    }

    fn overview_inputs(
        &self,
        identity: Option<&Identity<Window>>,
        captured: Option<&[Window]>,
    ) -> Vec<OverviewInput<Window>> {
        self.tiles
            .iter()
            .rev()
            .filter(|tile| tile.accessory_owner.is_none() && self.tile_visible(tile))
            .filter(|tile| captured.is_none_or(|windows| windows.contains(&tile.window)))
            .filter(|tile| {
                identity.is_none_or(|id| self.workspace_identity(&tile.window, true) == *id)
            })
            .take(MAX_WORKSPACE_WINDOWS)
            .map(|tile| OverviewInput {
                id: tile.window.clone(),
                source: tile.rect(),
                title: window_title(&tile.window),
                minimized: false,
            })
            .collect()
    }

    fn new_space_panel(&self, expanded: bool) -> SpacePanel {
        let inputs = self
            .spaces_order()
            .iter()
            .enumerate()
            .map(|(index, &id)| SpaceInput {
                id,
                title: if self.spaces_order().len() == 1 {
                    "Рабочий стол".into()
                } else {
                    format!("Рабочий стол {}", index + 1)
                },
                active: id == self.current_space(),
                can_close: self.spaces_order().len() > 1,
            })
            .collect::<Vec<_>>();
        SpacePanel {
            layout: SpacesLayout::new(self.extent, &inputs, expanded, inputs.len() < MAX_SPACES),
            hovered: None,
            close_hovered: None,
            plus_hovered: false,
            view_revision: self.spaces.revision(),
            presented_revision: None,
            drag: None,
            reflow: None,
        }
    }

    fn rebuild_spaces_overview(&mut self, expanded: bool, preserve_drag: bool) {
        let mut next = self.new_space_panel(expanded);
        let windows = self.overview_inputs(None, None);
        let next_layout = OverviewLayout::with_spaces_height(
            OverviewMode::MissionControl,
            self.extent,
            &windows,
            next.layout.strip.size.h,
        );
        let now = Instant::now();
        let reduced = std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1");
        if let Some(Overlay::Windows {
            layout,
            opened,
            presented,
            hover,
            closing: None,
            spaces_panel: Some(panel),
            ..
        }) = &mut self.workspace_overlay
        {
            if preserve_drag {
                next.drag = panel.drag.take();
            }
            // Membership is final immediately; only the visual geometry is
            // interpolated. The displayed source of a reversal never jumps.
            if !reduced {
                let (from_spaces, from_windows) = panel.reflow.as_ref().map_or_else(
                    || (panel.layout.clone(), layout.clone()),
                    |reflow| {
                        (
                            panel
                                .layout
                                .interpolate(&reflow.from_spaces, reflow.phase(now)),
                            layout.reflow_from(&reflow.from_windows, reflow.phase(now)),
                        )
                    },
                );
                next.reflow = Some(SpaceReflow {
                    from_spaces,
                    from_windows,
                    started: now,
                });
            }
            **panel = next;
            *layout = next_layout;
            *hover = None;
            *presented = false;
            // Actual entry/exit animation is independent of this reflow.
            *opened = now.checked_sub(OVERVIEW_DURATION).unwrap_or(now);
            self.dirty = true;
        }
    }

    pub(crate) fn spaces_thumbnail_visible(&self, id: SpaceId) -> bool {
        let Some(Overlay::Windows {
            spaces_panel: Some(panel),
            ..
        }) = &self.workspace_overlay
        else {
            return false;
        };
        panel
            .layout
            .cards
            .iter()
            .any(|card| card.id == id && !card.thumbnail.size.is_empty())
            || panel.reflow.as_ref().is_some_and(|reflow| {
                reflow
                    .from_spaces
                    .cards
                    .iter()
                    .any(|card| card.id == id && !card.thumbnail.size.is_empty())
            })
    }

    pub(crate) fn overview_display_layout(
        &self,
        now: Instant,
    ) -> Option<Cow<'_, OverviewLayout<Window>>> {
        let Some(Overlay::Windows {
            layout,
            spaces_panel,
            ..
        }) = &self.workspace_overlay
        else {
            return None;
        };
        if let Some(reflow) = spaces_panel.as_ref().and_then(|p| p.reflow.as_ref()) {
            return Some(Cow::Owned(
                layout.reflow_from(&reflow.from_windows, reflow.phase(now)),
            ));
        }
        Some(Cow::Borrowed(layout))
    }

    pub(crate) fn spaces_render_view(
        &self,
        now: Instant,
    ) -> Option<(Cow<'_, SpacesLayout<SpaceId>>, SpaceRenderState)> {
        let Some(Overlay::Windows {
            spaces_panel: Some(panel),
            ..
        }) = &self.workspace_overlay
        else {
            return None;
        };
        let drag = panel.drag.as_ref().filter(|drag| drag.active).map(|drag| {
            // Golden Gate shrinks the dragged preview near Spaces. Keep
            // the actual fractional grab anchor; only the ghost changes
            // size, never the presented desktop hit or original window.
            let near = ((f64::from(panel.layout.strip.size.h) + 100. - self.pointer_pos.y) / 100.)
                .clamp(0., 1.);
            let factor = 1. - 0.40 * near * near * (3. - 2. * near);
            let size: Size<i32, Logical> = (
                (f64::from(drag.initial.size.w) * factor).round().max(1.) as i32,
                (f64::from(drag.initial.size.h) * factor).round().max(1.) as i32,
            )
                .into();
            let ax = ((drag.origin.x - f64::from(drag.initial.loc.x))
                / f64::from(drag.initial.size.w.max(1)))
            .clamp(0., 1.);
            let ay = ((drag.origin.y - f64::from(drag.initial.loc.y))
                / f64::from(drag.initial.size.h.max(1)))
            .clamp(0., 1.);
            let x = (self.pointer_pos.x - f64::from(size.w) * ax).round() as i32;
            let y = (self.pointer_pos.y - f64::from(size.h) * ay).round() as i32;
            let rect = Rectangle::new(
                (
                    x.clamp(0, (self.extent.w - size.w).max(0)),
                    y.clamp(0, (self.extent.h - size.h).max(0)),
                )
                    .into(),
                size,
            );
            (drag.window.clone(), rect)
        });
        let layout = if let Some(reflow) = &panel.reflow {
            Cow::Owned(
                panel
                    .layout
                    .interpolate(&reflow.from_spaces, reflow.phase(now)),
            )
        } else {
            Cow::Borrowed(&panel.layout)
        };
        Some((
            layout,
            SpaceRenderState {
                hovered: panel.hovered,
                close_hovered: panel.close_hovered,
                plus_hovered: panel.plus_hovered,
                drag,
            },
        ))
    }

    fn update_spaces_pointer(&mut self) {
        let Some(Overlay::Windows {
            spaces_panel: Some(panel),
            closing: None,
            ..
        }) = &mut self.workspace_overlay
        else {
            return;
        };
        if let Some(drag) = &mut panel.drag {
            let delta = self.pointer_pos - drag.origin;
            if !drag.active && delta.x * delta.x + delta.y * delta.y >= 36. {
                drag.active = true;
                self.dirty = true;
            }
        }
        if !panel.layout.expanded && panel.layout.strip.to_f64().contains(self.pointer_pos) {
            self.rebuild_spaces_overview(true, true);
        }
        let Some(Overlay::Windows {
            spaces_panel: Some(panel),
            closing: None,
            ..
        }) = &mut self.workspace_overlay
        else {
            return;
        };
        if panel.reflow.is_some() {
            return;
        }
        let next_hover = panel.layout.hovered(self.pointer_pos).copied();
        let next_close = match panel.layout.hit(self.pointer_pos, next_hover.as_ref()) {
            Some(SpaceHit::Close(id)) => Some(id),
            _ => None,
        };
        let next_plus = panel.layout.over_plus(self.pointer_pos);
        if (panel.hovered, panel.close_hovered, panel.plus_hovered)
            != (next_hover, next_close, next_plus)
        {
            panel.hovered = next_hover;
            panel.close_hovered = next_close;
            panel.plus_hovered = next_plus;
            panel.presented_revision = None;
            self.dirty = true;
        }
    }

    fn perform_space_hit(
        &mut self,
        hit: SpaceHit<SpaceId>,
        revision: u64,
        serial: Serial,
        time: u32,
    ) {
        if revision != self.spaces.revision() {
            return;
        }
        match hit {
            SpaceHit::Add => {
                if let Some(id) = self.spaces.add() {
                    if self.banner_trace() {
                        eprintln!(
                            "space add id={} current={} total={}",
                            id.get(),
                            self.current_space().get(),
                            self.spaces_order().len()
                        );
                    }
                    self.rebuild_spaces_overview(true, false);
                    self.update_spaces_pointer();
                }
            }
            SpaceHit::Close(id) => {
                if let Some(removal) = self.spaces.remove(id) {
                    if self.banner_trace() {
                        eprintln!(
                            "space remove id={} destination={} current={} relocated={} current_changed={}",
                            removal.removed.get(),
                            removal.destination.get(),
                            self.current_space().get(),
                            removal.relocated,
                            removal.current_changed
                        );
                    }
                    let next = self.space_focus_target(self.focus.as_ref());
                    self.change_focus_impl(next, serial, true);
                    self.rebuild_spaces_overview(true, false);
                    self.update_spaces_pointer();
                }
            }
            SpaceHit::Select(id) => {
                if id == self.current_space() {
                    self.finish_workspace(None, serial, time);
                } else {
                    let origin = match &self.workspace_overlay {
                        Some(Overlay::Windows {
                            spaces_panel: Some(panel),
                            ..
                        }) => panel
                            .layout
                            .cards
                            .iter()
                            .find(|card| card.id == id)
                            .map(|card| card.thumbnail),
                        _ => None,
                    };
                    self.switch_space_from_thumbnail(id, origin, serial, time);
                }
            }
            SpaceHit::Strip => (),
        }
    }

    fn finish_space_drag(&mut self, serial: Serial) -> bool {
        let Some(Overlay::Windows {
            spaces_panel: Some(panel),
            ..
        }) = &mut self.workspace_overlay
        else {
            return false;
        };
        let Some(drag) = panel.drag.take() else {
            return false;
        };
        if !drag.active {
            return false;
        }
        self.dirty = true;
        let dest = (panel.presented_revision == Some(self.spaces.revision())
            && drag.revision == self.spaces.revision())
        .then(|| panel.layout.drop_target(self.pointer_pos).copied())
        .flatten();
        if let Some(destination) = dest
            && let Some(from) = self.spaces.space_of(&drag.window)
            && from == self.current_space()
            && destination != from
            && self
                .workspace_tile(&drag.window)
                .is_some_and(|tile| self.tile_visible(tile))
            && self.spaces.move_window(&drag.window, destination)
        {
            self.remember_session_window(&drag.window);
            if self.banner_trace() {
                eprintln!(
                    "space move surface={} from={} to={}",
                    window_token(&drag.window),
                    from.get(),
                    destination.get()
                );
            }
            if self.focus.as_ref() == Some(&drag.window) {
                self.change_focus_impl(self.space_focus_target(None), serial, true);
            }
            self.rebuild_spaces_overview(true, false);
            self.update_spaces_pointer();
        }
        true
    }

    fn open_switcher(&mut self, reverse: bool, serial: Serial, time: u32) -> bool {
        if !self.workspace_ready() {
            return false;
        }
        let candidates = self
            .tiles
            .iter()
            .rev()
            .filter(|tile| tile.mapped && tile.accessory_owner.is_none())
            .take(MAX_WORKSPACE_WINDOWS)
            .map(|tile| {
                let identity = self.workspace_identity(&tile.window, true);
                let (label, icon) = match &identity {
                    Identity::Native(app) => (
                        match app {
                            DesktopApp::Files => "Файлы",
                            DesktopApp::Notes => "Заметки",
                            DesktopApp::Settings => "Настройки",
                            DesktopApp::Monitor => "Монитор системы",
                        }
                        .to_owned(),
                        None,
                    ),
                    Identity::Verified(id) => self.external_dock.index(id).map_or_else(
                        || (window_title(&tile.window), None),
                        |index| {
                            let slot = &self.external_dock.slots[index];
                            (slot.entry.name().to_owned(), slot.icon.clone())
                        },
                    ),
                    Identity::Window(_) => (window_title(&tile.window), None),
                };
                Candidate {
                    identity,
                    window: tile.window.clone(),
                    label,
                    icon,
                }
            })
            .collect::<Vec<_>>();
        let Some(switcher) = Switcher::start(candidates, self.focus.as_ref(), reverse) else {
            return false;
        };
        let Some(view) = switcher.view(self.extent.w, self.extent.h) else {
            return false;
        };
        if self.banner_trace() {
            eprintln!("switcher open apps={}", switcher.len());
            eprintln!("switcher initial visible={}", view.items.len());
        }
        self.workspace_overlay = Some(Overlay::Apps {
            switcher,
            presented: false,
        });
        self.prepare_workspace_overlay(serial, time);
        true
    }

    pub(crate) fn workspace_modal(&self) -> bool {
        self.workspace_overlay.is_some() || self.space_slide.is_some()
    }

    pub(crate) fn overview_frame(
        &self,
        now: Instant,
    ) -> Option<(&OverviewLayout<Window>, Option<&Window>, f64)> {
        let Overlay::Windows {
            layout,
            opened,
            hover,
            closing,
            ..
        } = self.workspace_overlay.as_ref()?
        else {
            return None;
        };
        let reduced = std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1");
        let progress = if let Some(closing) = closing {
            if reduced {
                0.
            } else {
                closing.initial_progress
                    * (1.
                        - now.saturating_duration_since(closing.start).as_secs_f64()
                            / OVERVIEW_EXIT_DURATION.as_secs_f64())
                    .clamp(0., 1.)
            }
        } else if reduced {
            1.
        } else {
            (now.saturating_duration_since(*opened).as_secs_f64() / OVERVIEW_DURATION.as_secs_f64())
                .clamp(0., 1.)
        };
        Some((layout, hover.as_ref(), progress))
    }

    pub(crate) fn overview_frame_due(&self) -> bool {
        matches!(
            self.workspace_overlay,
            Some(Overlay::Windows {
                presented: false,
                ..
            }) | Some(Overlay::Windows {
                closing: Some(_),
                ..
            })
        )
    }

    pub(crate) fn switcher_view(&self) -> Option<SwitcherView> {
        let Overlay::Apps { switcher, .. } = self.workspace_overlay.as_ref()? else {
            return None;
        };
        switcher.view(self.extent.w, self.extent.h)
    }

    pub(crate) fn workspace_presented(&mut self, now: Instant) {
        let progress = self.overview_frame(now).map(|(_, _, p)| p);
        if progress.is_some_and(|p| p <= 0.)
            && let Some(Overlay::Windows {
                closing: Some(closing),
                ..
            }) = &self.workspace_overlay
        {
            let picked = closing.selected.clone();
            self.commit_workspace(picked, SERIAL_COUNTER.next_serial(), 0);
            return;
        }
        if let Some(Overlay::Windows {
            spaces_panel: Some(panel),
            closing: None,
            ..
        }) = &mut self.workspace_overlay
            && let Some(reflow) = &panel.reflow
        {
            if reflow.phase(now) < 1. {
                return;
            }
            panel.reflow = None;
        }
        let settled = progress.is_some_and(|p| p >= 1.);
        let trace = self.banner_trace();
        let current = self.current_space();
        let revision = self.spaces.revision();
        if settled
            && let Some(Overlay::Windows {
                spaces_panel: Some(panel),
                closing: None,
                ..
            }) = &mut self.workspace_overlay
            && panel.view_revision == revision
            && panel.presented_revision != Some(revision)
        {
            panel.presented_revision = Some(revision);
            if trace {
                let r = panel.layout.strip;
                eprintln!(
                    "spaces strip expanded={} current={} rect={},{} {}x{}",
                    panel.layout.expanded,
                    current.get(),
                    r.loc.x,
                    r.loc.y,
                    r.size.w,
                    r.size.h
                );
                for card in &panel.layout.cards {
                    let r = card.slot;
                    let t = card.thumbnail;
                    let close = card
                        .close
                        .filter(|_| panel.hovered == Some(card.id))
                        .map_or_else(
                            || "none".into(),
                            |c| format!("{},{} {}x{}", c.loc.x, c.loc.y, c.size.w, c.size.h),
                        );
                    eprintln!(
                        "spaces card id={} active={} rect={},{} {}x{} thumbnail={},{} {}x{} close={close}",
                        card.id.get(),
                        card.active,
                        r.loc.x,
                        r.loc.y,
                        r.size.w,
                        r.size.h,
                        t.loc.x,
                        t.loc.y,
                        t.size.w,
                        t.size.h
                    );
                }
                let plus = panel.layout.plus.map_or_else(
                    || "none".into(),
                    |r| format!("{},{} {}x{}", r.loc.x, r.loc.y, r.size.w, r.size.h),
                );
                eprintln!("spaces plus rect={plus}");
            }
        }
        match &mut self.workspace_overlay {
            Some(Overlay::Windows {
                layout,
                presented,
                hover,
                closing: None,
                ..
            }) if settled && !*presented => {
                *presented = true;
                let next = layout.hit(self.pointer_pos).cloned();
                if *hover != next {
                    *hover = next;
                    self.dirty = true;
                }
                if trace {
                    for entry in &layout.entries {
                        let r = entry.preview;
                        eprintln!(
                            "overview window surface={} preview={},{} {}x{} desk={}",
                            window_token(&entry.id),
                            r.loc.x,
                            r.loc.y,
                            r.size.w,
                            r.size.h,
                            current.get()
                        );
                    }
                }
            }
            Some(Overlay::Apps {
                switcher,
                presented,
                ..
            }) if !*presented => {
                *presented = true;
                if trace {
                    if let Some(view) = switcher.view(self.extent.w, self.extent.h) {
                        for item in &view.items {
                            if let Some(window) = switcher.window_at(item.index) {
                                let r = item.bounds;
                                eprintln!(
                                    "switcher item index={} surface={} rect={},{} {}x{} selected={}",
                                    item.index,
                                    window_token(window),
                                    r.x,
                                    r.y,
                                    r.width,
                                    r.height,
                                    item.index == view.selected
                                );
                            }
                        }
                    }
                    if let Some(window) = switcher.selected() {
                        eprintln!("switcher selected surface={}", window_token(window));
                    }
                }
            }
            _ => (),
        }
        self.update_spaces_pointer();
    }

    fn workspace_valid(&self) -> bool {
        match &self.workspace_overlay {
            Some(Overlay::Windows {
                layout, identity, ..
            }) => layout.entries.iter().all(|entry| {
                self.workspace_tile(&entry.id)
                    .is_some_and(|tile| self.tile_visible(tile) && tile.rect() == entry.source)
                    && identity
                        .as_ref()
                        .is_none_or(|id| self.workspace_identity(&entry.id, false) == *id)
            }),
            Some(Overlay::Apps { switcher, .. }) => switcher.all_live(|id, window| {
                self.workspace_tile(window).is_some()
                    && self.workspace_identity(window, false) == *id
            }),
            None => true,
        }
    }

    pub(super) fn validate_workspace(&mut self) {
        if !self.workspace_valid() {
            let serial = SERIAL_COUNTER.next_serial();
            self.cancel_workspace();
            self.restore_workspace_keyboard(serial);
            self.refresh_pointer_focus(serial, 0);
            return;
        }
        if let Some(Overlay::Windows {
            spaces_panel: Some(panel),
            closing: None,
            ..
        }) = &self.workspace_overlay
            && panel.view_revision != self.spaces.revision()
        {
            let expanded = panel.layout.expanded;
            self.workspace_pressed = None;
            self.rebuild_spaces_overview(expanded, false);
            self.update_spaces_pointer();
        }
    }

    pub(super) fn restore_workspace_keyboard(&mut self, serial: Serial) {
        if let Some(keyboard) = self.seat.get_keyboard() {
            let surface = (!self.session_input_blocked()).then_some(self.focus.as_ref()).flatten().and_then(|window| {
                self.workspace_tile(window)
                    .filter(|tile| self.tile_visible(tile))?;
                window.toplevel().map(|top| top.wl_surface().clone())
            });
            keyboard.set_focus(self, surface, serial);
        }
    }

    pub(super) fn cancel_workspace(&mut self) {
        if let Some(overlay) = self.workspace_overlay.take() {
            if self.banner_trace() {
                let kind = match overlay {
                    Overlay::Windows { .. } => "overview",
                    Overlay::Apps { .. } => "switcher",
                };
                eprintln!("{kind} close selected=none");
            }
            self.workspace_pressed = None;
            self.dirty = true;
        }
    }

    pub(super) fn finish_workspace(&mut self, picked: Option<Window>, serial: Serial, time: u32) {
        if self.space_slide_due() {
            self.finish_space_slide(serial, time);
            return;
        }
        let now = Instant::now();
        let progress = self.overview_frame(now).map(|(_, _, p)| p);
        let reduced = std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1");
        if !reduced
            && let Some(progress) = progress
            && let Some(Overlay::Windows {
                layout,
                spaces_panel,
                closing,
                hover,
                ..
            }) = &mut self.workspace_overlay
        {
            if closing.is_none() {
                if let Some(panel) = spaces_panel
                    && let Some(reflow) = panel.reflow.take()
                {
                    *layout = layout.reflow_from(&reflow.from_windows, reflow.phase(now));
                    panel.layout = panel
                        .layout
                        .interpolate(&reflow.from_spaces, reflow.phase(now));
                    panel.drag = None;
                }
                *closing = Some(Closing {
                    start: now,
                    initial_progress: progress,
                    selected: picked,
                });
                *hover = None;
                self.workspace_pressed = None;
                self.dirty = true;
            }
            return;
        }
        self.commit_workspace(picked, serial, time);
    }

    fn commit_workspace(&mut self, picked: Option<Window>, serial: Serial, time: u32) {
        // Revalidate grouped ownership at the actual commit. A dead/revoked
        // client may no longer be the window the presented frame represented.
        let selected = picked.filter(|window| {
            self.workspace_tile(window).is_some()
                && match &self.workspace_overlay {
                    Some(Overlay::Windows {
                        layout, identity, ..
                    }) => {
                        layout.entries.iter().any(|entry| entry.id == *window)
                            && self
                                .workspace_tile(window)
                                .is_some_and(|tile| self.tile_visible(tile))
                            && identity
                                .as_ref()
                                .is_none_or(|id| self.workspace_identity(window, true) == *id)
                    }
                    Some(Overlay::Apps { switcher, .. }) => switcher
                        .identity_of(window)
                        .is_some_and(|id| self.workspace_identity(window, true) == *id),
                    None => false,
                }
        });
        let Some(overlay) = self.workspace_overlay.take() else {
            return;
        };
        self.workspace_pressed = None;
        if self.banner_trace() {
            let kind = match overlay {
                Overlay::Windows { .. } => "overview",
                Overlay::Apps { .. } => "switcher",
            };
            let token = selected
                .as_ref()
                .map_or_else(|| "none".into(), window_token);
            eprintln!("{kind} close selected={token}");
        }
        if let Some(window) = selected {
            self.focus_mapped_window(window, serial);
        }
        if !self.space_slide_due() {
            self.restore_workspace_keyboard(serial);
        }
        self.refresh_pointer_focus(serial, time);
        self.dirty = true;
    }

    pub(super) fn workspace_motion(&mut self, serial: Serial, time: u32) -> bool {
        if !self.workspace_modal() {
            return false;
        }
        self.update_spaces_pointer();
        if matches!(&self.workspace_overlay,Some(Overlay::Windows {spaces_panel:Some(panel),..}) if panel.drag.as_ref().is_some_and(|drag|drag.active))
        {
            self.dirty = true;
        }
        if let Some(Overlay::Windows {
            layout,
            presented,
            hover,
            closing: None,
            ..
        }) = &mut self.workspace_overlay
        {
            let next = presented
                .then(|| layout.hit(self.pointer_pos).cloned())
                .flatten();
            if *hover != next {
                *hover = next;
                self.dirty = true;
            }
        }
        if self.workspace_buttons.is_empty()
            && let Some(Overlay::Apps {
                switcher,
                presented,
                ..
            }) = &mut self.workspace_overlay
            && *presented
        {
            let previous = switcher.selected().cloned();
            if switcher.select_at(
                (self.pointer_pos.x, self.pointer_pos.y),
                self.extent.w,
                self.extent.h,
            ) && switcher.selected() != previous.as_ref()
            {
                *presented = false;
                self.dirty = true;
            }
        }
        // Explicitly leave guest pointer focus during the whole modal lifetime.
        self.refresh_pointer_focus(serial, time);
        true
    }

    fn workspace_pick(&mut self) -> Option<Pick> {
        match &mut self.workspace_overlay {
            Some(Overlay::Windows {
                layout,
                presented: true,
                closing: None,
                spaces_panel,
                ..
            }) => {
                if let Some(panel) = spaces_panel
                    && panel.layout.strip.to_f64().contains(self.pointer_pos)
                {
                    let revision = self.spaces.revision();
                    if panel.presented_revision != Some(revision) {
                        return None;
                    }
                    return panel
                        .layout
                        .hit(self.pointer_pos, panel.hovered.as_ref())
                        .map(|hit| Pick::Space { hit, revision });
                }
                Some(
                    layout
                        .hit(self.pointer_pos)
                        .cloned()
                        .map_or(Pick::Blank, Pick::Window),
                )
            }
            Some(Overlay::Apps {
                switcher,
                presented: true,
                ..
            }) => Some(
                switcher
                    .view(self.extent.w, self.extent.h)
                    .and_then(|view| view.hit((self.pointer_pos.x, self.pointer_pos.y)))
                    .and_then(|index| switcher.window_at(index).cloned())
                    .map_or(Pick::Blank, Pick::Window),
            ),
            _ => None,
        }
    }

    pub(super) fn workspace_pointer(
        &mut self,
        code: u32,
        edge: input::ButtonState,
        serial: Serial,
        time: u32,
    ) -> bool {
        if edge == input::ButtonState::Released {
            if !self.workspace_buttons.remove(&code) {
                return false;
            }
            if code == 0x110 {
                let pressed = self.workspace_pressed.take();
                if self.finish_space_drag(serial) {
                    return true;
                }
                if pressed.is_some() && self.workspace_modal() && self.workspace_pick() == pressed {
                    match pressed {
                        Some(Pick::Space { hit, revision }) => {
                            self.perform_space_hit(hit, revision, serial, time)
                        }
                        Some(Pick::Window(window)) => {
                            self.finish_workspace(Some(window), serial, time)
                        }
                        Some(Pick::Blank) => self.finish_workspace(None, serial, time),
                        None => (),
                    }
                }
            }
            return true;
        }
        if !self.workspace_modal() {
            return false;
        }
        self.workspace_buttons.insert(code);
        if code == 0x110 {
            self.workspace_pressed = self.workspace_pick();
            if let Some(Pick::Window(window)) = &self.workspace_pressed
                && let Some(Overlay::Windows {
                    layout,
                    spaces_panel: Some(panel),
                    closing: None,
                    ..
                }) = &mut self.workspace_overlay
                && let Some(entry) = layout.entries.iter().find(|entry| &entry.id == window)
            {
                panel.drag = Some(SpaceDrag {
                    window: window.clone(),
                    initial: entry.preview,
                    origin: self.pointer_pos,
                    revision: self.spaces.revision(),
                    active: false,
                });
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)] // Input protocol edge and paired selection dispatch.
    pub(super) fn workspace_key(
        &mut self,
        code: u32,
        symbol: u32,
        edge: input::KeyState,
        ctrl: bool,
        alt: bool,
        shift: bool,
        logo: bool,
        serial: Serial,
        time: u32,
        finish_after_filter: &mut Option<Option<Window>>,
    ) -> bool {
        if edge == input::KeyState::Released {
            let captured = self.workspace_keys.remove(&code);
            if !alt && let Some(Overlay::Apps { switcher, .. }) = &self.workspace_overlay {
                // Track the Alt release internally with no guest focus; the
                // selected guest receives keyboard focus only after the filter.
                // All newly intercepted non-modifier pairs stay local.
                *finish_after_filter = Some(switcher.selected().cloned());
            }
            return captured;
        }
        let repeated = self.workspace_keys.contains(&code);
        if self.workspace_modal()
            && matches!(
                symbol,
                keysyms::KEY_Shift_L
                    | keysyms::KEY_Shift_R
                    | keysyms::KEY_Control_L
                    | keysyms::KEY_Control_R
                    | keysyms::KEY_Alt_L
                    | keysyms::KEY_Alt_R
                    | keysyms::KEY_Meta_L
                    | keysyms::KEY_Meta_R
                    | keysyms::KEY_Super_L
                    | keysyms::KEY_Super_R
                    | keysyms::KEY_ISO_Level3_Shift
                    | keysyms::KEY_Caps_Lock
                    | keysyms::KEY_Num_Lock
            )
        {
            return false;
        }
        let tab = matches!(symbol, keysyms::KEY_Tab | keysyms::KEY_ISO_Left_Tab);
        let mission = !alt
            && !logo
            && ((symbol == keysyms::KEY_F3 && !ctrl) || (symbol == keysyms::KEY_Up && ctrl));
        let expose = symbol == keysyms::KEY_Down && ctrl && !alt && !logo;
        let adjacent =
            ctrl && !alt && !logo && matches!(symbol, keysyms::KEY_Left | keysyms::KEY_Right);
        if self.workspace_modal() {
            self.workspace_keys.insert(code);
            if repeated && !tab {
                return true;
            }
            if symbol == keysyms::KEY_Escape || mission || expose {
                *finish_after_filter = Some(None);
            } else if adjacent
                && matches!(
                    &self.workspace_overlay,
                    Some(Overlay::Windows {
                        spaces_panel: Some(_),
                        ..
                    })
                )
            {
                self.switch_adjacent_space(symbol == keysyms::KEY_Left, serial, time);
            } else if let Some(Overlay::Apps {
                switcher,
                presented,
                ..
            }) = &mut self.workspace_overlay
            {
                if (tab && alt) || matches!(symbol, keysyms::KEY_Left | keysyms::KEY_Right) {
                    switcher.cycle(if tab {
                        shift || symbol == keysyms::KEY_ISO_Left_Tab
                    } else {
                        symbol == keysyms::KEY_Left
                    });
                    *presented = false;
                    self.dirty = true;
                } else if matches!(symbol, keysyms::KEY_Return | keysyms::KEY_KP_Enter) {
                    *finish_after_filter = Some(switcher.selected().cloned());
                }
            }
            return true;
        }
        if repeated {
            return true;
        }
        let opened = if mission {
            self.open_workspace_overview(OverviewMode::MissionControl, None, None, serial, time)
        } else if expose {
            self.open_workspace_overview(OverviewMode::AppExpose, None, None, serial, time)
        } else if adjacent {
            self.switch_adjacent_space(symbol == keysyms::KEY_Left, serial, time)
        } else if tab && alt && !ctrl && !logo {
            self.open_switcher(shift || symbol == keysyms::KEY_ISO_Left_Tab, serial, time)
        } else {
            return false;
        };
        // A compositor shortcut should not also become a client command when
        // there are no selectable windows. Only claim it in desktop mode.
        if opened || self.desktop.is_some() {
            self.workspace_keys.insert(code);
            return true;
        }
        false
    }
}
