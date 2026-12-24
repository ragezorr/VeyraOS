//! Lifecycle and input for actual client xdg_popups (not shell panels).
use super::*;
use smithay::{
    backend::renderer::utils::with_renderer_surface_state,
    desktop::{
        PopupGrab, PopupKeyboardGrab, PopupPointerGrab, PopupUngrabStrategy,
        find_popup_root_surface,
    },
    input::pointer::Focus,
};
use std::collections::{HashSet, VecDeque};

const GRANT_AGE: Duration = Duration::from_secs(5);
const MAX_GRANTS: usize = 16;

#[derive(Default)]
pub(super) struct Runtime {
    pub(super) mapped: HashSet<WlSurface>,
    pub(super) authorizations: VecDeque<(Serial, WlSurface, Instant)>,
    grab: Option<(WlSurface, PopupGrab<State>)>,
    consumed: BTreeSet<u32>,
}

fn consume_grant<T: PartialEq>(
    grants: &mut VecDeque<(Serial, T, Instant)>,
    serial: Serial,
    parent: &T,
    now: Instant,
) -> bool {
    grants.retain(|(_, _, when)| now.saturating_duration_since(*when) <= GRANT_AGE);
    let Some(i) = grants
        .iter()
        .position(|(s, target, _)| *s == serial && target == parent)
    else {
        return false;
    };
    grants.remove(i);
    true
}

impl State {
    pub(crate) fn xdg_popup_mapped(&self, surface: &WlSurface) -> bool {
        self.xdg_popups.mapped.contains(surface)
    }
    pub(super) fn xdg_popup_changed(&mut self) {
        self.popup_scene_revision = self.popup_scene_revision.wrapping_add(1);
        self.dirty = true;
    }
    pub(super) fn xdg_pointer_grabbed(&self) -> bool {
        self.xdg_popups.grab.is_some()
    }
    pub(super) fn clear_xdg_input(&mut self) {
        self.xdg_popups.authorizations.clear();
        self.xdg_popups.consumed.clear();
    }
    pub(super) fn note_xdg_input(&mut self, focus: Option<WlSurface>, serial: Serial) {
        let Some(mut surface) = focus else {
            return;
        };
        // A subsurface receives real pointer input on behalf of its shell parent.
        while let Some(parent) = get_parent(&surface) {
            surface = parent;
        }
        let grants = &mut self.xdg_popups.authorizations;
        if grants.len() == MAX_GRANTS {
            grants.pop_front();
        }
        grants.push_back((serial, surface, Instant::now()));
    }
    pub(super) fn grab_xdg_popup(&mut self, popup: PopupSurface, seat: WlSeat, serial: Serial) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else {
            popup.send_popup_done();
            return;
        };
        let parent = popup.get_parent_surface();
        let previous = self.xdg_popups.grab.as_ref().map(|(_, grab)| grab);
        let expected_parent = previous
            .and_then(PopupGrab::current_grab)
            .unwrap_or_else(|| root.clone());
        let already_owned = previous.is_some_and(|g| g.serial() == serial);
        let keyboard = self.seat.get_keyboard();
        let pointer = self.seat.get_pointer();
        let other_grab = keyboard
            .as_ref()
            .is_some_and(|k| k.is_grabbed() && !previous.is_some_and(|g| k.has_grab(g.serial())))
            || pointer.as_ref().is_some_and(|p| {
                p.is_grabbed()
                    && !previous.is_some_and(|g| p.has_grab(g.serial()))
                    && !p.has_grab(serial)
            });
        let allowed = Seat::<Self>::from_resource(&seat).as_ref() == Some(&self.seat)
            && parent.as_ref() == Some(&expected_parent)
            && !other_grab
            && self
                .focus
                .as_ref()
                .and_then(Window::toplevel)
                .is_some_and(|t| t.wl_surface() == &root)
            && !self.workspace_modal()
            && self.status_open().is_none()
            && self.dock_context.is_none()
            && self.drag.is_none()
            && self.resize_grab.is_none()
            && (already_owned
                || consume_grant(
                    &mut self.xdg_popups.authorizations,
                    serial,
                    &expected_parent,
                    Instant::now(),
                ));
        if !allowed {
            let _ = PopupManager::dismiss_popup(&root, &kind);
            self.xdg_popup_changed();
            return;
        }
        let Ok(grab) = self
            .popups
            .grab_popup(root.clone(), kind, &self.seat, serial)
        else {
            return;
        };
        let focus = grab.current_grab();
        // Replacing the nested pointer grab may release its old keyboard grab.
        // Install the new keyboard grab *after* swapping the pointer grab.
        if let Some(p) = pointer {
            p.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
        if let Some(k) = keyboard {
            k.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
            k.set_focus(self, focus, serial);
        }
        self.xdg_popups.grab = Some((root, grab));
        self.xdg_popup_changed();
    }
    fn release_xdg_handles(&mut self, owned: Serial, serial: Serial, time: u32) {
        if let Some(p) = self.seat.get_pointer().filter(|p| p.has_grab(owned)) {
            p.unset_grab(self, serial, time);
        }
        if let Some(k) = self.seat.get_keyboard() {
            if k.has_grab(owned) {
                k.unset_grab(self);
            }
            if !k.is_grabbed() {
                let focus = self
                    .tiles
                    .iter()
                    .find(|t| !self.session_input_blocked()
                        && Some(&t.window) == self.focus.as_ref() && self.tile_visible(t))
                    .and_then(|t| t.window.toplevel())
                    .filter(|top| top.alive())
                    .map(|top| top.wl_surface().clone());
                k.set_focus(self, focus, serial);
            }
        }
        self.refresh_pointer_focus(serial, time);
    }
    pub(super) fn dismiss_xdg_grab(&mut self, serial: Serial, time: u32) {
        let Some((_, mut grab)) = self.xdg_popups.grab.take() else {
            return;
        };
        grab.ungrab(PopupUngrabStrategy::All);
        self.release_xdg_handles(grab.serial(), serial, time);
        self.xdg_popup_changed();
    }
    pub(super) fn reconcile_xdg_grab(&mut self) {
        if self.session_input_blocked() {
            self.dismiss_xdg_grab(SERIAL_COUNTER.next_serial(),0);
            return;
        }
        let Some((root, grab)) = self.xdg_popups.grab.as_ref() else {
            return;
        };
        let next = grab.current_grab();
        if grab.has_ended() || next.as_ref() == Some(root) || next.is_none() {
            let owned = grab.serial();
            self.xdg_popups.grab = None;
            self.release_xdg_handles(owned, SERIAL_COUNTER.next_serial(), 0);
        } else if let Some(k) = self.seat.get_keyboard()
            && k.has_grab(grab.serial())
            && k.current_focus() != next
        {
            k.set_focus(self, next, SERIAL_COUNTER.next_serial());
        }
    }
    pub(super) fn xdg_popup_outside_click(
        &mut self,
        code: u32,
        edge: input::ButtonState,
        serial: Serial,
        time: u32,
    ) -> bool {
        if edge == input::ButtonState::Released && self.xdg_popups.consumed.remove(&code) {
            return true;
        }
        let Some((root, _)) = self.xdg_popups.grab.as_ref() else {
            return false;
        };
        if edge != input::ButtonState::Pressed {
            return false;
        }
        let outside = self.dock_occludes_pointer()
            || self.status_button_at_pointer().is_some()
            || self.banner_occludes_pointer()
            || self
                .under()
                .is_none_or(|(_, target, _)| !target.id().same_client_as(&root.id()));
        if !outside {
            return false;
        }
        self.dismiss_xdg_grab(serial, time);
        self.xdg_popups.consumed.insert(code); // no unmatched release to the newly exposed client
        true
    }
    pub(super) fn dismiss_root_popups(&mut self, root: &WlSurface) {
        if self
            .xdg_popups
            .grab
            .as_ref()
            .is_some_and(|(r, _)| r == root)
        {
            self.dismiss_xdg_grab(SERIAL_COUNTER.next_serial(), 0);
        }
        self.dismiss_popup_children(root, root);
    }
    fn dismiss_popup_children(&mut self, root: &WlSurface, parent: &WlSurface) {
        let children: Vec<_> = PopupManager::popups_for_surface(root)
            .filter_map(|(kind, _)| match &kind {
                PopupKind::Xdg(x) if x.get_parent_surface().as_ref() == Some(parent) => Some(kind),
                _ => None,
            })
            .collect();
        if !children.is_empty() {
            for child in children {
                let _ = PopupManager::dismiss_popup(root, &child);
            }
            self.xdg_popup_changed();
            self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
        }
    }
    pub(super) fn commit_xdg_popup(&mut self, surface: &WlSurface) {
        let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) else {
            return;
        };
        let has_buffer =
            with_renderer_surface_state(surface, |s| s.buffer().is_some()).unwrap_or(false);
        if has_buffer {
            self.xdg_popups.mapped.insert(surface.clone());
        } else if self.xdg_popups.mapped.remove(surface) {
            // A null-buffer unmap is NOT the next initial empty commit.
            // Preserve non-grabbing roles for explicit remap; relinquish an
            // explicit grab immediately even if the client keeps its wl_surface.
            // A mapped submenu is not independently visible when its parent
            // disappears. Pop the active grab stack only as far as this role,
            // leaving any unaffected grabbing ancestor intact.
            if let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) {
                let mut current = self
                    .xdg_popups
                    .grab
                    .as_ref()
                    .filter(|(r, _)| *r == root)
                    .and_then(|(_, grab)| grab.current_grab());
                let mut levels = 0;
                while let Some(target) = current.take() {
                    if target == root {
                        break;
                    }
                    levels += 1;
                    if &target == surface {
                        if let Some((_, grab)) = &mut self.xdg_popups.grab {
                            for _ in 0..levels {
                                grab.ungrab(PopupUngrabStrategy::Topmost);
                            }
                        }
                        break;
                    }
                    let Some(PopupKind::Xdg(child)) = self.popups.find_popup(&target) else {
                        break;
                    };
                    current = child.get_parent_surface();
                }
                self.dismiss_popup_children(&root, surface);
            }
            popup.reset_initial_configure_sent();
            self.reconcile_xdg_grab();
        } else if !popup.is_initial_configure_sent() {
            let _ = popup.send_configure();
        }
        self.xdg_popup_changed();
        self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
    }
    pub(super) fn xdg_popup_destroyed(&mut self, surface: &WlSurface) {
        self.xdg_popups.mapped.remove(surface);
        self.xdg_popups
            .authorizations
            .retain(|(_, s, _)| s != surface);
        self.popups.cleanup();
        self.reconcile_xdg_grab();
        self.xdg_popup_changed(); // role destruction can arrive without ANY wl_surface.commit
        self.refresh_pointer_focus(SERIAL_COUNTER.next_serial(), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_input_is_scoped_recent_and_consumed_once() {
        let now = Instant::now();
        let serial = Serial::from(31);
        let mut q = VecDeque::from([(serial, 7, now)]);
        assert!(!consume_grant(&mut q, serial, &8, now));
        assert!(consume_grant(&mut q, serial, &7, now));
        assert!(!consume_grant(&mut q, serial, &7, now));
        q.push_back((serial, 7, now));
        assert!(!consume_grant(
            &mut q,
            serial,
            &7,
            now + GRANT_AGE + Duration::from_millis(1)
        ));
    }
}
