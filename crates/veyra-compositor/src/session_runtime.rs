//! Only compositor-owned children with a real root surface may occupy one
//! of the four slots. The disk format cannot request a launch or steal focus.
use super::*;
use crate::session_layout::{Key, Layout, Place};

pub(super) struct Session {
    model: Layout,
    roots: [Option<Window>; 4],
    startup_files: bool,
}
impl State {
    pub(crate) fn install_session(&mut self, model: Layout, startup_files: bool) -> bool {
        if self.session.is_some()
            || !self
                .spaces
                .restore_ids(&model.desks, model.active, model.high)
        {
            return false;
        }
        self.session = Some(Session {
            model,
            roots: Default::default(),
            startup_files,
        });
        true
    }
    fn session_key(&self, w: &Window) -> Option<Key> {
        let top = w.toplevel()?;
        if top.parent().is_some() {
            return None;
        }
        match self.window_transition_app(w) {
            Some(DesktopApp::Files) => Some(Key::Files),
            Some(DesktopApp::Notes) => Some(Key::Notes),
            Some(DesktopApp::Settings) => Some(Key::Settings),
            Some(DesktopApp::Monitor) => Some(Key::Monitor),
            None => None,
        }
    }
    pub(super) fn remember_session_window(&mut self, w: &Window) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(key) = session.roots.iter().position(|win| win.as_ref() == Some(w)) else {
            return;
        };
        if self.session_key(w) != Some(Key::ALL[key]) {
            return;
        }
        let Some(t) = self
            .tiles
            .iter()
            .find(|t| t.mapped && t.window == *w && t.accessory_owner.is_none())
        else {
            return;
        };
        let p = if let Some(p) = t.normal_placement {
            p
        } else if t.mode == WindowMode::Normal && t.pending_placement.is_none() {
            t.placement()
        } else {
            return;
        };
        if p.size.w < 1 || p.size.w > 4000 || p.size.h < 1 || p.size.h > 3000 {
            return;
        }
        let loc = p.pos + t.window.geometry().loc;
        if !(-65536..=65536).contains(&loc.x) || !(-65536..=65536).contains(&loc.y) {
            return;
        }
        let Some(desk) = self.spaces.space_of(w) else {
            return;
        };
        if let Some(session) = &mut self.session {
            session.model.apps[key] = Some(Place {
                desk: desk.get(),
                x: loc.x,
                y: loc.y,
                w: p.size.w,
                h: p.size.h,
            });
        }
    }
    pub(super) fn forget_session_window(&mut self, w: &Window) {
        self.remember_session_window(w);
        if let Some(session) = &mut self.session {
            for known in &mut session.roots {
                if known.as_ref() == Some(w) {
                    *known = None;
                }
            }
        }
    }
    pub(super) fn restore_session_window(&mut self, w: &Window) {
        if self.session.is_none() {
            return;
        }
        let Some(key) = self.session_key(w) else {
            return;
        };
        let Some(idx) = self
            .tiles
            .iter()
            .position(|t| t.window == *w && t.mapped && t.accessory_owner.is_none())
        else {
            return;
        };
        let Some(session) = &mut self.session else {
            return;
        };
        let n = key as usize;
        if session.roots[n].is_some() {
            return;
        } // never repurpose a second same-app toplevel
        session.roots[n] = Some(w.clone());
        let startup = key == Key::Files && std::mem::take(&mut session.startup_files);
        let saved = session.model.apps[n];
        let Some(saved) = saved else {
            self.remember_session_window(w);
            return;
        };
        let work = self.maximized_placement();
        let t = &mut self.tiles[idx];
        if t.requested_mode() == WindowMode::Normal && t.pending_placement.is_none() {
            let (min, max) = t.size_bounds().limits();
            let fixed = saved.fit(
                (work.pos.x, work.pos.y, work.size.w, work.size.h),
                min.into(),
                max.into(),
            );
            let pos = Point::<i32, Logical>::from((fixed.x, fixed.y)) - t.window.geometry().loc;
            let placement = Placement {
                pos,
                size: (fixed.w, fixed.h).into(),
            };
            if t.window.geometry().size == placement.size {
                t.pos = placement.pos;
            } else {
                Self::request_placement(t, placement, WindowMode::Normal, None);
            }
        } // A client which already requested fullscreen keeps its own configure.
        if let Some(id) = self
            .spaces
            .ordered()
            .iter()
            .copied()
            .find(|id| id.get() == saved.desk)
            && self.spaces.move_window(w, id)
            && !startup
            && id != self.spaces.current()
            && !self.focus_mapped_window(w.clone(), SERIAL_COUNTER.next_serial())
        {
            // A navigation transition may already be in progress. Keep an
            // explicitly opened app on the current desk, never strand it.
            self.spaces.move_window(w, self.current_space());
        }
    }
    pub(crate) fn session_snapshot(&mut self) -> Option<Layout> {
        let roots = self.session.as_ref()?.roots.clone();
        for w in roots.iter().flatten() {
            self.remember_session_window(w);
        }
        let mut l = self.session.as_ref()?.model.clone();
        (l.desks, l.active, l.high) = self.spaces.export_ids();
        for p in l.apps.iter_mut().flatten() {
            if !l.desks.contains(&p.desk) {
                p.desk = l.active;
            }
        }
        Some(l)
    }
}
