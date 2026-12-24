//! Directory-local selection keyed by raw entry identity, not display text or indexes.
use std::{
    borrow::Borrow,
    collections::BTreeSet,
    ffi::{OsStr, OsString},
};

/// The raw entry key in a single directory, never its display name.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ItemId(pub OsString);

impl Borrow<OsStr> for ItemId {
    fn borrow(&self) -> &OsStr {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub super_key: bool,
    pub shift: bool,
}

#[derive(Default, Debug)]
pub struct Selection {
    selected: BTreeSet<ItemId>,
    anchor: Option<ItemId>,
    lead: Option<ItemId>,
}

impl Selection {
    pub fn contains(&self, key: &OsStr) -> bool {
        self.selected.contains(key)
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    #[cfg(test)]
    pub fn anchor(&self) -> Option<&ItemId> {
        self.anchor.as_ref()
    }

    pub fn lead(&self) -> Option<&ItemId> {
        self.lead.as_ref()
    }

    /// Guard selection-based actions at dispatch, not just in menu painting.
    /// Resolve the key to a current, verified operation target before use.
    pub fn single_target(&self) -> Option<&ItemId> {
        (self.len() == 1).then(|| self.selected.first()).flatten()
    }

    /// Source slice is the actual filtered paint order: list top-to-bottom or
    /// grid row-major (same order regardless of column count).
    pub fn reconcile(&mut self, visible: &[ItemId]) {
        let live: BTreeSet<_> = visible.iter().collect();
        self.selected.retain(|id| live.contains(id));
        if self.anchor.as_ref().is_some_and(|id| !live.contains(id)) {
            self.anchor = None;
        }
        if self.lead.as_ref().is_some_and(|id| !live.contains(id)) {
            self.lead = None;
        }
    }

    pub fn replace(&mut self, target: ItemId) {
        self.clear();
        self.selected.insert(target.clone());
        self.anchor = Some(target.clone());
        self.lead = Some(target);
    }

    pub fn select_all(&mut self, visible: &[ItemId]) {
        self.reconcile(visible);
        self.selected = visible.iter().cloned().collect();
        if self.anchor.is_none() {
            self.anchor = visible.first().cloned();
        }
        if self.lead.is_none() {
            self.lead = visible.last().cloned();
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Modifiers combine as Ctrl/Super+Shift = union with the visual range.
    /// Missing anchor falls back to the target, not a stale index.
    pub fn click(&mut self, target: &ItemId, modifiers: Modifiers, visible: &[ItemId]) {
        self.reconcile(visible);
        let Some(to) = visible.iter().position(|id| id == target) else {
            return;
        };
        let toggle = modifiers.ctrl || modifiers.super_key;
        if modifiers.shift {
            let from = self
                .anchor
                .as_ref()
                .and_then(|id| visible.iter().position(|candidate| candidate == id));
            let from = from.unwrap_or_else(|| {
                self.anchor = Some(target.clone());
                to
            });
            if !toggle {
                self.selected.clear();
            }
            self.selected
                .extend(visible[from.min(to)..=from.max(to)].iter().cloned());
        } else {
            if !toggle {
                self.selected.clear();
            }
            if !toggle || !self.selected.remove(target) {
                self.selected.insert(target.clone());
            }
            self.anchor = Some(target.clone());
        }
        self.lead = Some(target.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<ItemId> {
        names.iter().map(|name| ItemId(name.into())).collect()
    }

    const SHIFT: Modifiers = Modifiers {
        ctrl: false,
        super_key: false,
        shift: true,
    };
    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        super_key: false,
        shift: false,
    };
    const SUPER: Modifiers = Modifiers {
        ctrl: false,
        super_key: true,
        shift: false,
    };
    const CTRL_SHIFT: Modifiers = Modifiers {
        shift: true,
        ..CTRL
    };

    #[test]
    fn plain_replaces_and_ctrl_and_super_toggle() {
        let v = ids(&["a", "b", "c"]);
        let mut s = Selection::default();
        s.click(&v[0], Modifiers::default(), &v);
        s.click(&v[1], CTRL, &v);
        assert!(s.contains(&v[0].0) && s.contains(&v[1].0));
        assert_eq!(s.single_target(), None);
        s.click(&v[0], SUPER, &v);
        assert_eq!(s.single_target(), Some(&v[1]));
        assert_eq!(s.anchor(), Some(&v[0]));
        assert_eq!(s.lead(), Some(&v[0]));
        s.click(&v[2], Modifiers::default(), &v);
        assert_eq!(s.single_target(), Some(&v[2]));
        s.click(&v[2], CTRL, &v);
        assert!(s.is_empty());
    }

    #[test]
    fn reverse_and_shrinking_shift_range_matches_row_major_list_or_grid() {
        // Crosses the first row boundary for a grid of 3 columns.
        let v = ids(&["a", "b", "c", "d", "e", "f"]);
        let mut s = Selection::default();
        s.click(&v[4], Modifiers::default(), &v);
        s.click(&v[1], SHIFT, &v);
        assert_eq!(s.len(), 4);
        assert!(v[1..=4].iter().all(|id| s.contains(&id.0)));
        s.click(&v[3], SHIFT, &v);
        assert_eq!(s.len(), 2);
        assert!(!s.contains(&v[2].0));
        assert_eq!(s.anchor(), Some(&v[4]));
        assert_eq!(s.lead(), Some(&v[3]));
    }

    #[test]
    fn additive_range_preserves_the_nonadjacent_choice() {
        let v = ids(&["a", "b", "c", "d", "e"]);
        let mut s = Selection::default();
        s.click(&v[0], Modifiers::default(), &v);
        s.click(&v[2], CTRL, &v);
        s.click(&v[4], CTRL_SHIFT, &v);
        assert_eq!(s.len(), 4);
        assert!(!s.contains(&v[1].0));
        assert_eq!(s.anchor(), Some(&v[2]));
        assert_ne!(s.anchor(), s.lead());
    }

    #[test]
    fn a_sorted_filtered_range_uses_only_the_current_visible_order() {
        let v = ids(&["a", "b", "c", "d", "e"]);
        let mut s = Selection::default();
        s.click(&v[4], Modifiers::default(), &v);
        let filtered_sorted = [v[4].clone(), v[2].clone(), v[0].clone()];
        s.click(&v[0], SHIFT, &filtered_sorted);
        assert_eq!(s.len(), 3);
        assert!(!s.contains(&v[1].0) && !s.contains(&v[3].0));
    }

    #[test]
    fn hidden_anchor_and_lead_are_removed_and_never_resurrected() {
        let v = ids(&["a", "b", "c"]);
        let mut s = Selection::default();
        s.click(&v[0], Modifiers::default(), &v);
        s.click(&v[2], SHIFT, &v);
        s.reconcile(&v[1..2]);
        assert_eq!(s.anchor(), None);
        assert_eq!(s.lead(), None);
        assert_eq!(s.single_target(), Some(&v[1]));
        s.click(&v[2], SHIFT, &v[1..2]);
        assert_eq!(s.single_target(), Some(&v[1]));
        s.click(&v[1], SHIFT, &v[1..]);
        s.reconcile(&v);
        assert_eq!(s.single_target(), Some(&v[1]));
        assert_eq!(s.anchor(), Some(&v[1]));
    }

    #[test]
    fn navigation_clears_even_when_the_next_directory_has_the_same_key() {
        let v = ids(&["same-name"]);
        let mut s = Selection::default();
        s.click(&v[0], Modifiers::default(), &v);
        s.clear();
        s.reconcile(&v);
        assert!(s.is_empty());
        assert_eq!(s.anchor(), None);
        assert_eq!(s.lead(), None);
    }

    #[cfg(unix)]
    #[test]
    fn raw_non_utf8_keys_do_not_collide_when_display_names_do() {
        use std::os::unix::ffi::OsStringExt;
        let v = [
            ItemId(OsString::from_vec(vec![0xff])),
            ItemId(OsString::from_vec(vec![0xfe])),
        ];
        assert_eq!(v[0].0.to_string_lossy(), v[1].0.to_string_lossy());
        let mut s = Selection::default();
        s.click(&v[0], Modifiers::default(), &v);
        s.click(&v[1], CTRL, &v);
        assert_eq!(s.len(), 2);
    }
}
