//! Session-only working desktops. The compositor owns exact live Window
//! handles; changing desktop never closes, relaunches or rewrites a client.
use super::*;
use crate::spaces::SpaceId;

const SLIDE_DURATION: Duration = Duration::from_millis(350);
const ZOOM_DURATION: Duration = Duration::from_millis(300);

pub(crate) type SpaceSlideFrame = (SpaceId, SpaceId, bool, f64, Option<Rectangle<i32, Logical>>);

pub(super) struct SpaceSlide {
    from: SpaceId,
    to: SpaceId,
    reverse: bool,
    started: Instant,
    preferred: Option<Window>,
    origin: Option<Rectangle<i32, Logical>>,
}

impl State {
    pub(crate) fn spaces_order(&self) -> &[SpaceId] {
        self.spaces.ordered()
    }

    pub(crate) fn current_space(&self) -> SpaceId {
        self.spaces.current()
    }

    pub(crate) fn tile_on_current_space(&self, tile: &Tile) -> bool {
        self.spaces.is_current(&tile.window)
    }

    pub(crate) fn tile_in_space(&self, tile: &Tile, space: SpaceId) -> bool {
        self.tile_visible_anywhere(tile) && self.spaces.space_of(&tile.window) == Some(space)
    }

    pub(super) fn tile_visible_anywhere(&self, tile: &Tile) -> bool {
        tile.mapped
            && !tile.minimized
            && !tile.dock_hidden
            && self.spaces.space_of(&tile.window).is_some()
            && tile.accessory_owner.as_ref().is_none_or(|owner| {
                self.tiles.iter().any(|candidate| {
                    &candidate.window == owner
                        && candidate.mapped
                        && !candidate.minimized
                        && !candidate.dock_hidden
                        && self.spaces.space_of(owner).is_some()
                })
            })
    }

    pub(super) fn space_focus_target(&self, preferred: Option<&Window>) -> Option<Window> {
        preferred
            .filter(|window| {
                self.tiles
                    .iter()
                    .any(|tile| &tile.window == *window && self.tile_visible(tile))
            })
            .cloned()
            .or_else(|| {
                self.spaces
                    .last_focus(self.current_space())
                    .filter(|window| {
                        self.tiles
                            .iter()
                            .any(|tile| &tile.window == *window && self.tile_visible(tile))
                    })
                    .cloned()
            })
            .or_else(|| self.successor())
    }

    pub(super) fn focus_mapped_window(&mut self, window: Window, serial: Serial) -> bool {
        let Some(destination) = self.spaces.space_of(&window) else {
            return false;
        };
        let Some(index) = self.tiles.iter().position(|tile| {
            tile.window == window && tile.mapped && tile.accessory_owner.is_none()
        }) else {
            return false;
        };
        self.tiles[index].dock_hidden = false;
        if destination != self.current_space() {
            // A cross-Space app selection has one slide, not a simultaneous
            // Dock minimize animation from a window absent on this desktop.
            self.tiles[index].minimized = false;
            self.switch_space(destination, Some(window), true, serial, 0)
        } else {
            if let Some(app) = self.window_transition_app(&window) {
                self.restore_window(&window, app);
            } else {
                self.tiles[index].minimized = false;
            }
            self.change_focus(Some(window), serial);
            self.refresh_pointer_focus(serial, 0);
            self.dirty = true;
            true
        }
    }

    pub(super) fn switch_adjacent_space(
        &mut self,
        reverse: bool,
        serial: Serial,
        time: u32,
    ) -> bool {
        if self.desktop.is_none() || self.space_slide.is_some() || !self.workspace_ready() {
            return false;
        }
        let Some(destination) = self.spaces.adjacent(reverse) else {
            return false;
        };
        self.switch_space(destination, None, true, serial, time)
    }

    /// An explicit desktop change is permitted only to a still-existing
    /// desktop ID. The output remains one Wayland output, not virtual screens.
    pub(super) fn switch_space(
        &mut self,
        destination: SpaceId,
        preferred: Option<Window>,
        animate: bool,
        serial: Serial,
        time: u32,
    ) -> bool {
        let from = self.current_space();
        if destination == from {
            if let Some(window) = preferred {
                self.change_focus(Some(window), serial);
            }
            return false;
        }
        let Some(from_index) = self.spaces.index(from) else {
            return false;
        };
        let Some(to_index) = self.spaces.index(destination) else {
            return false;
        };
        if self.space_slide.is_some() {
            return false;
        }
        let reverse = to_index < from_index;
        self.cancel_workspace();
        self.close_dock_context();
        self.cancel_dock_drag();
        self.set_status_open(None);
        self.arrange_popup.dismiss(false);
        self.status_menu.activating = None;
        self.status_menu.banner_presented = None;
        self.update_banner_hover(false, Instant::now());
        self.dock_hover_enabled = false;
        self.decoration_hover = None;
        self.title_clicks = TitleClicks::default();
        self.window_transitions.clear();
        self.animated_window_regions.clear();
        self.change_focus(None, serial);
        if !self.spaces.switch(destination) {
            return false;
        }
        if self.banner_trace() {
            eprintln!(
                "space switch from={} to={} reverse={reverse}",
                from.get(),
                destination.get()
            );
        }
        self.space_slide = Some(SpaceSlide {
            from,
            to: destination,
            reverse,
            started: Instant::now(),
            preferred,
            origin: None,
        });
        if !animate || std::env::var("VEYRA_REDUCE_MOTION").as_deref() == Ok("1") {
            self.finish_space_slide(serial, time);
        } else {
            // The new desktop is authoritative, but retain no client input
            // focus until the actual destination frame has been presented.
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(self, None, serial);
            }
            self.refresh_pointer_focus(serial, time);
            self.dirty = true;
        }
        true
    }

    pub(super) fn switch_space_from_thumbnail(
        &mut self,
        destination: SpaceId,
        origin: Option<Rectangle<i32, Logical>>,
        serial: Serial,
        time: u32,
    ) -> bool {
        let switched = self.switch_space(destination, None, true, serial, time);
        if switched && let Some(slide) = &mut self.space_slide {
            slide.origin = origin.filter(|rect| !rect.size.is_empty());
        }
        switched
    }

    pub(crate) fn space_slide_frame(&self, now: Instant) -> Option<SpaceSlideFrame> {
        let slide = self.space_slide.as_ref()?;
        let duration = if slide.origin.is_some() {
            ZOOM_DURATION
        } else {
            SLIDE_DURATION
        };
        let progress = (now.saturating_duration_since(slide.started).as_secs_f64()
            / duration.as_secs_f64())
        .clamp(0., 1.);
        Some((slide.from, slide.to, slide.reverse, progress, slide.origin))
    }

    pub(crate) fn slide_active_app(&self) -> Option<DesktopApp> {
        let slide = self.space_slide.as_ref()?;
        self.space_focus_target(slide.preferred.as_ref())
            .as_ref()
            .and_then(|window| self.window_transition_app(window))
    }

    pub(crate) fn space_slide_due(&self) -> bool {
        self.space_slide.is_some()
    }

    pub(crate) fn space_slide_presented(&mut self, now: Instant) {
        if self
            .space_slide_frame(now)
            .is_some_and(|(_, _, _, p, _)| p >= 1.)
        {
            self.finish_space_slide(SERIAL_COUNTER.next_serial(), 0);
        }
    }

    pub(super) fn finish_space_slide(&mut self, serial: Serial, time: u32) {
        if let Some(slide) = self.space_slide.take() {
            self.change_focus(self.space_focus_target(slide.preferred.as_ref()), serial);
            self.restore_workspace_keyboard(serial);
            self.refresh_pointer_focus(serial, time);
            if self.banner_trace() {
                eprintln!("space settled current={}", self.current_space().get());
            }
            self.dirty = true;
        }
    }

    pub(super) fn cancel_space_slide_on_blur(&mut self) {
        if self.space_slide.take().is_some() {
            self.dirty = true;
        }
    }

    pub(crate) fn tile_frame_visible(&self, tile: &Tile) -> bool {
        if let Some(slide) = &self.space_slide {
            self.tile_in_space(tile, slide.from) || self.tile_in_space(tile, slide.to)
        } else {
            self.tile_visible(tile)
                || self.spaces.space_of(&tile.window).is_some_and(|id| {
                    self.spaces_thumbnail_visible(id) && self.tile_in_space(tile, id)
                })
        }
    }
}
