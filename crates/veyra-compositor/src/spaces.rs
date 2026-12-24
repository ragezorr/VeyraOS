//! Session-local compositor workspace policy. Space identities are stable
//! across index changes, never reused, never coupled to host virtual desks.
//! This module has no Wayland, renderer, file I/O, placement or process
//! operations; the caller owns the real windows and their saved geometry.
use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
};

pub(crate) const MAX_SPACES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SpaceId(u64);

impl SpaceId {
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Removal {
    pub removed: SpaceId,
    pub destination: SpaceId,
    pub current_changed: bool,
    /// Independent root windows, not subordinate accessories.
    pub relocated: usize,
}

enum Member<W> {
    Root(SpaceId),
    Accessory(W),
}

/// Owns only a window's session membership. A move changes its SpaceId,
/// never destroys/recreates a window or modifies its placement,
/// fullscreen, hidden or minimized state.
pub(crate) struct Spaces<W> {
    ordered: Vec<SpaceId>,
    current: SpaceId,
    next: Option<u64>,
    membership: HashMap<W, Member<W>>,
    // First element is the most recently focused independent window.
    // Every root occurs at most once, and only in its actual desktop.
    focus: HashMap<SpaceId, Vec<W>>,
    revision: u64,
}

impl<W> Default for Spaces<W> {
    fn default() -> Self {
        let initial = SpaceId(1);
        Self {
            ordered: vec![initial],
            current: initial,
            next: Some(2),
            membership: HashMap::new(),
            focus: HashMap::new(),
            revision: 0,
        }
    }
}

impl<W: Clone + Eq + Hash> Spaces<W> {
    pub(super) fn export_ids(&self) -> (Vec<u64>, u64, u64) {
        (
            self.ordered.iter().map(|x| x.get()).collect(),
            self.current.get(),
            self.next.map_or(u64::MAX, |n| n.saturating_sub(1)),
        )
    }
    /// Install only into the initial, empty runtime. No window IDs are ever deserialized.
    pub(super) fn restore_ids(&mut self, ids: &[u64], active: u64, high: u64) -> bool {
        if !self.membership.is_empty()
            || self.revision != 0
            || !crate::session_layout::valid_spaces(ids, active, high)
        {
            return false;
        }
        self.ordered = ids.iter().copied().map(SpaceId).collect();
        self.current = SpaceId(active);
        self.next = high.checked_add(1);
        self.changed();
        true
    }
    pub fn current(&self) -> SpaceId {
        self.current
    }

    pub fn ordered(&self) -> &[SpaceId] {
        &self.ordered
    }

    pub fn index(&self, id: SpaceId) -> Option<usize> {
        self.ordered.iter().position(|known| *known == id)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self) {
        // Protect geometry/policy snapshots from a stale ID/order or a
        // membership change. Focus-only history does not change geometry.
        self.revision = self.revision.wrapping_add(1);
    }

    /// Append a genuinely empty Space; creation never changes the current
    /// one. IDs are monotonic for this session even when earlier desks
    /// have been removed. A theoretically exhausted counter fails closed.
    pub fn add(&mut self) -> Option<SpaceId> {
        if self.ordered.len() >= MAX_SPACES {
            return None;
        }
        let id = SpaceId(self.next?);
        self.next = id.get().checked_add(1);
        self.ordered.push(id);
        self.changed();
        Some(id)
    }

    pub fn switch(&mut self, id: SpaceId) -> bool {
        self.index(id).is_some_and(|index| self.switch_index(index))
    }

    /// Zero-based displayed order, not a stable identity. Presented hit
    /// targets should save their actual SpaceId and use switch(id).
    pub fn switch_index(&mut self, index: usize) -> bool {
        let Some(&id) = self.ordered.get(index) else {
            return false;
        };
        if self.current == id {
            return false;
        }
        self.current = id;
        self.changed();
        true
    }

    pub fn adjacent(&self, reverse: bool) -> Option<SpaceId> {
        let index = self.index(self.current)?;
        let index = if reverse {
            index.checked_sub(1)?
        } else {
            index.checked_add(1)?
        };
        self.ordered.get(index).copied()
    }

    /// Remove one desktop without closing any window. Migrate its root
    /// memberships to the previous desktop when present, otherwise the
    /// next one. Accessories are still linked to their original root.
    pub fn remove(&mut self, id: SpaceId) -> Option<Removal> {
        if self.ordered.len() == 1 {
            return None;
        }
        let index = self.index(id)?;
        let neighbor_index = if index > 0 { index - 1 } else { index + 1 };
        let destination = self.ordered[neighbor_index];
        let current_changed = self.current == id;
        let mut relocated = 0;
        for member in self.membership.values_mut() {
            if let Member::Root(space) = member
                && *space == id
            {
                *space = destination;
                relocated += 1;
            }
        }
        // Keep the current workspace's focus precedence if removing it;
        // deleting a different Space cannot unexpectedly take focus from
        // the unaffected destination's remembered frontmost window.
        let moved_focus = self.focus.remove(&id).unwrap_or_default();
        let dest_focus = self.focus.entry(destination).or_default();
        if current_changed {
            let old = std::mem::take(dest_focus);
            dest_focus.extend(moved_focus);
            dest_focus.extend(old);
        } else {
            dest_focus.extend(moved_focus);
        }
        self.ordered.remove(index);
        if current_changed {
            self.current = destination;
        }
        self.prune_focus();
        self.changed();
        Some(Removal {
            removed: id,
            destination,
            current_changed,
            relocated,
        })
    }

    /// Follow exact owner handles to the independent root. A child may
    /// map before its parent; until that parent is itself assigned, this
    /// returns None (never incorrectly put the accessory on the current
    /// desktop). Step bound protects against accidental malformed cycles.
    fn root<'a>(&'a self, window: &'a W) -> Option<(&'a W, SpaceId)> {
        let mut node = window;
        for _ in 0..=self.membership.len() {
            match self.membership.get(node)? {
                Member::Root(space) => return Some((node, *space)),
                Member::Accessory(owner) => node = owner,
            }
        }
        None
    }

    pub fn space_of(&self, window: &W) -> Option<SpaceId> {
        self.root(window).map(|(_, space)| space)
    }

    pub fn is_current(&self, window: &W) -> bool {
        self.space_of(window) == Some(self.current)
    }

    fn valid_owner(&self, child: &W, owner: &W) -> bool {
        let mut node = owner;
        for _ in 0..=self.membership.len() {
            if node == child {
                return false;
            }
            match self.membership.get(node) {
                Some(Member::Accessory(parent)) => node = parent,
                _ => return true,
            }
        }
        false
    }

    /// Assign a newly mapped independent root to the current desktop, or
    /// link an accessory to its actual parent. Repeated mapping/configures
    /// preserve an existing root's membership. Reparenting is explicit,
    /// safe and never causes an unrelated desktop switch.
    ///
    /// Returns true only for an actual membership change, false for an
    /// identical assignment or rejected self/cyclic relationship.
    pub fn assign(&mut self, window: W, parent: Option<&W>) -> bool {
        if let Some(parent) = parent {
            if !self.valid_owner(&window, parent) {
                return false;
            }
            if matches!(self.membership.get(&window), Some(Member::Accessory(existing)) if existing == parent)
            {
                return false;
            }
            self.membership
                .insert(window, Member::Accessory(parent.clone()));
        } else {
            if matches!(self.membership.get(&window), Some(Member::Root(_))) {
                return false;
            }
            // An explicitly detached child remains in its previous
            // resolved owner's Space instead of jumping to a random
            // current desktop.
            let space = self.space_of(&window).unwrap_or(self.current);
            self.membership.insert(window, Member::Root(space));
        }
        self.prune_focus();
        self.changed();
        true
    }

    /// Move one independent live window without changing either identity
    /// or any of its other compositor state. An accessory is never moved
    /// independently; following the parent link is immediate for all of
    /// its descendants. No switch is implicit in a move.
    pub fn move_window(&mut self, window: &W, destination: SpaceId) -> bool {
        if self.index(destination).is_none() {
            return false;
        }
        let Some(Member::Root(source)) = self.membership.get_mut(window) else {
            return false;
        };
        if *source == destination {
            return false;
        }
        // History describes focus actually received on this desk. Moving
        // is not focus, so don't preempt its user's previous frontmost app.
        *source = destination;
        self.prune_focus();
        self.changed();
        true
    }

    /// Destroy cleanup, not a temporary buffer unmap. Remove dead handles, including all
    /// descendants of a dead parent, so no stale owner clone nor hidden
    /// accessory can be revived by reusing an app-id/window title.
    pub fn forget(&mut self, window: &W) -> bool {
        self.retain(|candidate| candidate != window)
    }

    /// Bulk cleanup also accepts unresolved owner handles of a child
    /// that mapped early. A live owner omitted from membership is safe:
    /// the client can still finish mapping later.
    pub fn retain(&mut self, mut live: impl FnMut(&W) -> bool) -> bool {
        let mut doomed = self
            .membership
            .keys()
            .filter(|window| !live(window))
            .cloned()
            .collect::<HashSet<_>>();
        for member in self.membership.values() {
            if let Member::Accessory(owner) = member
                && !self.membership.contains_key(owner)
                && !live(owner)
            {
                doomed.insert(owner.clone());
            }
        }
        if doomed.is_empty() {
            return false;
        }
        // Reverse links are ephemeral during removal only. Walk each
        // descendant once, so a malicious deep chain is linear-time rather
        // than repeatedly scanning every mapped window.
        let mut children: HashMap<&W, Vec<&W>> = HashMap::new();
        for (window, member) in &self.membership {
            if let Member::Accessory(parent) = member {
                children.entry(parent).or_default().push(window);
            }
        }
        let mut queue = doomed.iter().cloned().collect::<Vec<_>>();
        while let Some(window) = queue.pop() {
            if let Some(descendants) = children.remove(&window) {
                for child in descendants {
                    let child = child.clone();
                    if doomed.insert(child.clone()) {
                        queue.push(child);
                    }
                }
            }
        }
        let before = self.membership.len();
        self.membership.retain(|window, _| !doomed.contains(window));
        let changed = before != self.membership.len();
        if changed {
            self.prune_focus();
            self.changed();
        }
        changed
    }

    /// Record a genuine applied focus in the current desktop. A focused
    /// accessory credits its independent parent, so restoring focus later
    /// can never target a dead transient surface.
    pub fn remember_focus(&mut self, window: &W) -> bool {
        let Some((root, space)) = self.root(window) else {
            return false;
        };
        if space != self.current {
            return false;
        }
        let root = root.clone();
        let history = self.focus.entry(space).or_default();
        if history.first() == Some(&root) {
            return false;
        }
        history.retain(|known| known != &root);
        history.insert(0, root);
        true
    }

    /// Most recently focused surviving independent root on this Space.
    /// Visibility/minimized policy is deliberately left to the compositor.
    pub fn last_focus(&self, id: SpaceId) -> Option<&W> {
        self.focus.get(&id)?.first()
    }

    fn prune_focus(&mut self) {
        let membership = &self.membership;
        self.focus.retain(|id, history| {
            history.retain(
                |window| matches!(membership.get(window), Some(Member::Root(space)) if space == id),
            );
            !history.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn restored_ids_keep_high_water_and_cannot_replace_live_topology() {
        let mut d = super::Spaces::<u8>::default();
        assert!(d.restore_ids(&[1, 3], 3, 9));
        assert_eq!(d.export_ids(), (vec![1, 3], 3, 9));
        assert_eq!(d.add().unwrap().get(), 10);
        d.assign(1, None);
        assert!(!d.restore_ids(&[1], 1, 1));
        assert_eq!(d.space_of(&1).unwrap().get(), 3);
        let mut exhausted = super::Spaces::<u8>::default();
        assert!(exhausted.restore_ids(&[1], 1, u64::MAX));
        assert!(exhausted.add().is_none());
    }
    use super::*;

    fn new() -> Spaces<u32> {
        Spaces::default()
    }

    #[test]
    fn initial_append_bound_and_monotonic_stable_ids() {
        let mut spaces = new();
        let first = spaces.current();
        assert_eq!(first.get(), 1);
        assert_eq!(spaces.ordered(), &[first]);
        let mut prior = first;
        for count in 2..=MAX_SPACES {
            let id = spaces.add().unwrap();
            assert!(id > prior);
            assert_eq!(spaces.ordered().len(), count);
            assert_eq!(spaces.current(), first);
            prior = id;
        }
        let revision = spaces.revision();
        assert_eq!(spaces.add(), None);
        assert_eq!(spaces.revision(), revision);
        let removed = spaces.ordered()[2];
        assert!(spaces.remove(removed).is_some());
        let replacement = spaces.add().unwrap();
        assert!(replacement > prior);
        assert_ne!(replacement, removed);
        assert_eq!(spaces.index(removed), None);
    }

    #[test]
    fn adjacent_no_wrap_and_switches_by_stable_identity_or_index() {
        let mut spaces = new();
        let first = spaces.current();
        let second = spaces.add().unwrap();
        let third = spaces.add().unwrap();
        assert_eq!(spaces.adjacent(true), None);
        assert_eq!(spaces.adjacent(false), Some(second));
        assert!(spaces.switch_index(1));
        assert_eq!(spaces.current(), second);
        assert_eq!(spaces.adjacent(true), Some(first));
        assert_eq!(spaces.adjacent(false), Some(third));
        assert!(spaces.switch(third));
        assert_eq!(spaces.adjacent(false), None);
        assert_eq!(spaces.adjacent(true), Some(second));
        let revision = spaces.revision();
        assert!(!spaces.switch_index(90));
        assert!(!spaces.switch(SpaceId(100)));
        assert!(!spaces.switch(third));
        assert_eq!(spaces.revision(), revision);
        assert_eq!(spaces.current(), third);
    }

    #[test]
    fn root_mapping_is_stable_and_new_root_assigns_to_current() {
        let mut spaces = new();
        let first = spaces.current();
        assert!(spaces.assign(1, None));
        let second = spaces.add().unwrap();
        assert!(spaces.switch(second));
        assert!(!spaces.assign(1, None));
        assert!(spaces.assign(2, None));
        assert_eq!(spaces.space_of(&1), Some(first));
        assert_eq!(spaces.space_of(&2), Some(second));
        assert!(!spaces.is_current(&1));
        assert!(spaces.is_current(&2));
        assert!(spaces.switch(first));
        assert!(spaces.is_current(&1));
        assert!(!spaces.is_current(&2));
    }

    #[test]
    fn accessories_link_early_follow_root_move_and_cannot_move_independently() {
        let mut spaces = new();
        let first = spaces.current();
        assert!(spaces.assign(3, Some(&2)));
        assert!(spaces.assign(2, Some(&1)));
        assert_eq!(spaces.space_of(&3), None);
        assert!(!spaces.is_current(&3));
        assert!(spaces.assign(1, None));
        assert_eq!(spaces.space_of(&3), Some(first));
        let second = spaces.add().unwrap();
        assert!(!spaces.move_window(&2, second));
        assert!(!spaces.move_window(&3, second));
        assert!(spaces.move_window(&1, second));
        assert!(!spaces.move_window(&1, second));
        assert!(!spaces.move_window(&1, SpaceId(900)));
        for window in [1, 2, 3] {
            assert_eq!(spaces.space_of(&window), Some(second));
            assert!(!spaces.is_current(&window));
        }
        assert_eq!(spaces.current(), first);
        assert!(spaces.switch(second));
        assert!(spaces.is_current(&3));
    }

    #[test]
    fn reparenting_existing_root_and_detaching_child_preserve_coherent_membership() {
        let mut spaces = new();
        let first = spaces.current();
        assert!(spaces.assign(7, None));
        let second = spaces.add().unwrap();
        assert!(spaces.switch(second));
        assert!(spaces.assign(8, None));
        assert!(spaces.assign(9, Some(&7)));
        assert_eq!(spaces.space_of(&9), Some(first));
        assert!(spaces.assign(8, Some(&9)));
        assert_eq!(spaces.space_of(&8), Some(first));
        assert!(!spaces.assign(8, Some(&9)));
        assert!(spaces.assign(8, None));
        assert_eq!(spaces.space_of(&8), Some(first));
        assert!(spaces.move_window(&7, second));
        assert_eq!(spaces.space_of(&9), Some(second));
        assert_eq!(spaces.space_of(&8), Some(first));
    }

    #[test]
    fn invalid_cyclic_relationship_leaves_previous_membership_untouched() {
        let mut spaces = new();
        assert!(!spaces.assign(1, Some(&1)));
        assert_eq!(spaces.space_of(&1), None);
        assert!(spaces.assign(1, None));
        assert!(spaces.assign(2, Some(&1)));
        assert!(spaces.assign(3, Some(&2)));
        let revision = spaces.revision();
        assert!(!spaces.assign(1, Some(&3)));
        assert!(!spaces.assign(2, Some(&3)));
        assert_eq!(spaces.revision(), revision);
        assert!(spaces.is_current(&1));
        assert!(spaces.is_current(&2));
        assert!(spaces.is_current(&3));
        assert!(spaces.assign(4, Some(&5)));
        assert!(!spaces.assign(5, Some(&4)));
        assert_eq!(spaces.space_of(&4), None);
    }

    #[test]
    fn remove_inactive_relocates_roots_and_preserves_current_identity() {
        let mut spaces = new();
        let first = spaces.current();
        assert!(spaces.assign(1, None));
        let second = spaces.add().unwrap();
        let third = spaces.add().unwrap();
        assert!(spaces.switch(second));
        assert!(spaces.assign(2, None));
        assert!(spaces.assign(3, Some(&2)));
        assert!(spaces.switch(third));
        assert!(spaces.assign(4, None));
        let removal = spaces.remove(second).unwrap();
        assert_eq!(
            removal,
            Removal {
                removed: second,
                destination: first,
                current_changed: false,
                relocated: 1
            }
        );
        assert_eq!(spaces.current(), third);
        assert_eq!(spaces.ordered(), &[first, third]);
        for window in [1, 2, 3] {
            assert_eq!(spaces.space_of(&window), Some(first));
        }
        assert_eq!(spaces.space_of(&4), Some(third));
        assert!(!spaces.switch(second));
        assert!(!spaces.move_window(&4, second));
    }

    #[test]
    fn removing_first_current_uses_right_neighbor_and_last_cannot_be_removed() {
        let mut spaces = new();
        let first = spaces.current();
        assert!(spaces.assign(1, None));
        assert!(spaces.assign(2, Some(&1)));
        let second = spaces.add().unwrap();
        assert_eq!(
            spaces.remove(first),
            Some(Removal {
                removed: first,
                destination: second,
                current_changed: true,
                relocated: 1
            })
        );
        assert_eq!(spaces.current(), second);
        assert!(spaces.is_current(&1));
        assert!(spaces.is_current(&2));
        let revision = spaces.revision();
        assert_eq!(spaces.remove(second), None);
        assert_eq!(spaces.remove(first), None);
        assert_eq!(spaces.revision(), revision);
    }

    #[test]
    fn dead_owner_and_children_cleanup_never_revives_old_accessories() {
        let mut spaces = new();
        spaces.assign(1, None);
        spaces.assign(2, Some(&1));
        spaces.assign(3, Some(&2));
        spaces.assign(4, None);
        spaces.assign(10, Some(&99));
        spaces.remember_focus(&1);
        let revision = spaces.revision();
        assert!(spaces.forget(&1));
        assert!(spaces.revision() != revision);
        assert_eq!(spaces.last_focus(spaces.current()), None);
        for window in [1, 2, 3] {
            assert_eq!(spaces.space_of(&window), None);
        }
        assert!(spaces.forget(&99));
        assert!(spaces.assign(1, None));
        assert!(spaces.assign(99, None));
        for child in [2, 3, 10] {
            assert_eq!(spaces.space_of(&child), None);
        }
        assert!(spaces.is_current(&4));
        let revision = spaces.revision();
        assert!(!spaces.forget(&1000));
        assert_eq!(spaces.revision(), revision);
    }

    #[test]
    fn bulk_pruning_preserves_unmapped_but_live_owner_and_unaffected_roots() {
        let mut spaces = new();
        spaces.assign(1, None);
        spaces.assign(2, Some(&1));
        spaces.assign(3, Some(&2));
        spaces.assign(4, Some(&5));
        spaces.assign(6, None);
        assert!(spaces.retain(|window| *window != 2));
        assert!(spaces.is_current(&1));
        assert_eq!(spaces.space_of(&2), None);
        assert_eq!(spaces.space_of(&3), None);
        assert_eq!(spaces.space_of(&4), None);
        assert!(spaces.assign(5, None));
        assert!(spaces.is_current(&4));
        assert!(spaces.is_current(&6));
    }

    #[test]
    fn focus_history_is_per_space_root_only_and_falls_back_on_close_or_move() {
        let mut spaces = new();
        let first = spaces.current();
        spaces.assign(1, None);
        spaces.assign(2, None);
        spaces.assign(3, Some(&2));
        assert!(spaces.remember_focus(&1));
        let revision = spaces.revision();
        assert!(spaces.remember_focus(&3));
        assert_eq!(spaces.revision(), revision);
        assert_eq!(spaces.last_focus(first), Some(&2));
        assert!(!spaces.remember_focus(&3));
        let second = spaces.add().unwrap();
        spaces.switch(second);
        spaces.assign(4, None);
        assert!(spaces.remember_focus(&4));
        assert!(!spaces.remember_focus(&2));
        assert_eq!(spaces.last_focus(first), Some(&2));
        assert_eq!(spaces.last_focus(second), Some(&4));
        spaces.move_window(&2, second);
        assert_eq!(spaces.last_focus(first), Some(&1));
        assert_eq!(spaces.last_focus(second), Some(&4));
        assert!(spaces.remember_focus(&2));
        assert_eq!(spaces.last_focus(second), Some(&2));
        assert!(spaces.forget(&2));
        assert_eq!(spaces.last_focus(second), Some(&4));
    }

    #[test]
    fn removal_preserves_focus_priority_and_forgets_removed_history_key() {
        let mut spaces = new();
        let first = spaces.current();
        spaces.assign(1, None);
        spaces.remember_focus(&1);
        let second = spaces.add().unwrap();
        spaces.switch(second);
        spaces.assign(2, None);
        spaces.remember_focus(&2);
        let third = spaces.add().unwrap();
        spaces.switch(third);
        spaces.assign(3, None);
        spaces.remember_focus(&3);
        spaces.remove(second);
        assert_eq!(spaces.last_focus(first), Some(&1));
        assert_eq!(spaces.last_focus(second), None);
        spaces.remove(third);
        assert_eq!(spaces.current(), first);
        assert_eq!(spaces.last_focus(first), Some(&3));
        spaces.forget(&3);
        assert_eq!(spaces.last_focus(first), Some(&1));
        spaces.forget(&1);
        assert_eq!(spaces.last_focus(first), Some(&2));
    }

    #[test]
    fn exhausted_id_allocation_never_wraps_or_reuses() {
        let mut spaces = new();
        spaces.next = Some(u64::MAX);
        let final_id = spaces.add().unwrap();
        assert_eq!(final_id.get(), u64::MAX);
        spaces.remove(final_id);
        assert_eq!(spaces.add(), None);
    }
}
