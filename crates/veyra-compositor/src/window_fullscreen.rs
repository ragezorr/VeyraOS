//! Single nested output. Fullscreen is a negotiated xdg state, not desktop Fill.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Return {
    mode: WindowMode,
    client: Placement,
    geometry_origin: Point<i32, Logical>,
    extent: Size<i32, Logical>,
}

/// Bound an old geometry only after an output change. Preserve the whole
/// frame when it fits; an oversized client retains its size and reachable title.
fn restored_origin(
    old: Placement,
    geom: Point<i32, Logical>,
    header: i32,
    area: Placement,
) -> Point<i32, Logical> {
    let outer = old.pos + geom - Point::<i32, Logical>::from((0, header));
    let w = old.size.w.max(1);
    let h = old.size.h.max(1).saturating_add(header);
    let lo = area.pos;
    let x = outer
        .x
        .clamp(lo.x, lo.x.saturating_add((area.size.w - w).max(0)));
    let y = outer
        .y
        .clamp(lo.y, lo.y.saturating_add((area.size.h - h).max(0)));
    Point::<i32, Logical>::from((x, y)) - geom + Point::<i32, Logical>::from((0, header))
}

impl State {
    /// The foreground fullscreen window owns this workspace's display while
    /// focused. Keep actual transient child dialogs and their xdg popup trees.
    pub(crate) fn fullscreen_owner(&self) -> Option<&Window> {
        let mut w = self.focus.as_ref()?;
        for _ in 0..16 {
            let t = self
                .tiles
                .iter()
                .find(|t| &t.window == w && self.tile_visible(t))?;
            if t.mode == WindowMode::Fullscreen {
                return Some(&t.window);
            }
            let parent = t.window.toplevel()?.parent()?;
            w = &self
                .tiles
                .iter()
                .find(|t| {
                    t.window
                        .toplevel()
                        .is_some_and(|top| top.wl_surface() == &parent)
                })?
                .window;
        }
        None
    }

    pub(crate) fn fullscreen_member(&self, window: &Window, owner: &Window) -> bool {
        if window == owner {
            return true;
        }
        let mut parent = window.toplevel().and_then(|t| t.parent());
        for _ in 0..16 {
            let Some(id) = parent.take() else { break };
            let Some(tile) = self.tiles.iter().find(|t| {
                t.window
                    .toplevel()
                    .is_some_and(|top| top.wl_surface() == &id)
            }) else {
                break;
            };
            if &tile.window == owner {
                return true;
            }
            parent = tile.window.toplevel().and_then(|t| t.parent());
        }
        false
    }

    pub(crate) fn immersive(&self) -> bool {
        !self.workspace_modal() && !self.space_slide_due() && self.fullscreen_owner().is_some()
    }

    pub(super) fn set_fullscreen(
        &mut self,
        surface: &ToplevelSurface,
        enter: bool,
        shortcut: bool,
    ) -> bool {
        let extent = self.extent;
        let workspace = self.maximized_placement();
        let Some(tile) = self.tiles.iter_mut().find(|t| {
            t.window
                .toplevel()
                .is_some_and(|s| s.wl_surface() == surface.wl_surface())
        }) else {
            return false;
        };
        let was = tile.requested_mode();
        if (was == WindowMode::Fullscreen) == enter
            || tile.minimized
            || tile.dock_hidden
            || tile.accessory_owner.is_some()
            || surface.parent().is_some()
        {
            if surface.is_initial_configure_sent() {
                surface.send_configure();
            }
            return false;
        }
        let (mode, target) = if enter {
            let previous = tile
                .pending_placement
                .map_or_else(|| tile.placement(), |p| p.placement);
            tile.fullscreen_return = Some(Return {
                mode: was,
                client: previous,
                geometry_origin: tile.window.geometry().loc,
                extent,
            });
            tile.compositor_fullscreen = shortcut;
            if was == WindowMode::Normal {
                tile.normal_placement.get_or_insert(previous);
            }
            (
                WindowMode::Fullscreen,
                Placement {
                    pos: (0, 0).into(),
                    size: extent,
                },
            )
        } else {
            tile.compositor_fullscreen = false;
            let Some(saved) = tile.fullscreen_return.take() else {
                return false;
            };
            let previous_mode = saved.mode;
            let header = if tile.server_decoration && tile.accessory_owner.is_none() {
                SSD_HEIGHT
            } else {
                0
            };
            let restored = if previous_mode == WindowMode::Normal {
                let mut previous = saved.client;
                if extent != saved.extent {
                    previous.pos =
                        restored_origin(previous, saved.geometry_origin, header, workspace);
                }
                previous
            } else {
                // Recompute Fill/halves against the *current* resized output;
                // the server header was suppressed only during fullscreen.
                frame_content_placement(Self::arranged_placement(workspace, previous_mode), header)
            };
            (previous_mode, restored)
        };
        Self::request_placement(tile, target, mode, None);
        self.dirty = true;
        true
    }

    pub(super) fn toggle_focused_fullscreen(&mut self) -> bool {
        let Some(window) = self
            .fullscreen_owner()
            .cloned()
            .or_else(|| self.focus.clone())
        else {
            return false;
        };
        let Some(top) = window.toplevel() else {
            return false;
        };
        let enter = self
            .tiles
            .iter()
            .find(|t| t.window == window)
            .is_some_and(|t| t.requested_mode() != WindowMode::Fullscreen);
        self.set_fullscreen(top, enter, true)
    }

    /// Desktop tiling is deliberately distinct from immersive macOS Split View.
    /// Choose the most recently stacked real window that fits the other half.
    pub(super) fn arrange_pair(&mut self, left: bool) -> bool {
        let Some(first) = self.focus.clone() else {
            return false;
        };
        if self.immersive() {
            return false;
        }
        let pair = if left {
            (WindowArrange::Left, WindowArrange::Right)
        } else {
            (WindowArrange::Right, WindowArrange::Left)
        };
        let fits = |w: &Window, a| {
            self.tiles.iter().find(|t| &t.window == w).is_some_and(|t| {
                self.tile_visible(t)
                    && t.accessory_owner.is_none()
                    && t.window
                        .toplevel()
                        .is_some_and(|top| top.parent().is_none())
                    && !matches!(t.requested_mode(), WindowMode::Fullscreen)
                    && (t.requested_mode() == WindowMode::from_arrange(a)
                        || self.arrange_target(w, a).is_some())
            })
        };
        if !fits(&first, pair.0) {
            return false;
        }
        let Some(other) = self
            .tiles
            .iter()
            .rev()
            .map(|t| &t.window)
            .find(|w| **w != first && fits(w, pair.1))
            .cloned()
        else {
            return false;
        };
        self.arrange_window(&first, pair.0);
        self.arrange_window(&other, pair.1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shrinking_output_restores_actual_outer_geometry_within_its_work_area() {
        let area = Placement {
            pos: (0, 25).into(),
            size: (400, 270).into(),
        };
        let saved = Placement {
            pos: (758, 555).into(),
            size: (315, 180).into(),
        };
        assert_eq!(
            restored_origin(saved, (7, 5).into(), 30, area),
            (78, 110).into()
        );
        let huge = Placement {
            pos: (688, 558).into(),
            size: (600, 500).into(),
        };
        assert_eq!(
            restored_origin(huge, (7, 5).into(), 30, area),
            (-7, 50).into()
        );
        let within = Placement {
            pos: (12, 68).into(),
            size: (315, 180).into(),
        };
        assert_eq!(restored_origin(within, (7, 5).into(), 30, area), within.pos);
    }
}
