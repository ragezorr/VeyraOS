use crate::notification_service::{CloseReason, Notification};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use veyra_shell::{
    App, DockBadges, LiveNotification, LiveNotificationAction, LiveNotificationButton,
    LiveNotificationCenter,
};
use veyra_ui::notification_prefs::{Policy, Preferences};

// History is deliberately session-local. Out-of-band or expired requests cannot
// be closed twice, but an ordinary expired notification remains in the center.
const HISTORY_CAPACITY: usize = 64;
pub type Close = (u32, u64, CloseReason);

#[derive(Default)]
pub struct History {
    entries: VecDeque<Entry>,
    pending: Option<u32>,
    next_group: u64,
    expanded: Option<u64>,
    detail: Option<u32>,
    detail_previous_offset: usize,
    offset: usize,
    dnd: bool,
    available: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RelativeAge {
    Now,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

impl RelativeAge {
    fn from_elapsed(elapsed: Duration) -> Self {
        let seconds = elapsed.as_secs();
        match seconds {
            0..=59 => Self::Now,
            60..=3_599 => Self::Minutes(seconds / 60),
            3_600..=86_399 => Self::Hours(seconds / 3_600),
            _ => Self::Days(seconds / 86_400),
        }
    }

    fn label(self) -> String {
        match self {
            Self::Now => "сейчас".into(),
            Self::Minutes(minutes) => format!("{minutes} мин"),
            Self::Hours(hours) => format!("{hours} ч"),
            Self::Days(days) => format!("{days} дн"),
        }
    }

    fn next(self) -> Duration {
        let seconds = match self {
            Self::Now => 60,
            Self::Minutes(minutes) => (minutes + 1) * 60,
            Self::Hours(hours) => (hours + 1) * 3_600,
            Self::Days(days) => days.saturating_add(1).saturating_mul(86_400),
        };
        Duration::from_secs(seconds)
    }
}

struct Entry {
    card: LiveNotification,
    delivered: Instant,
    age: RelativeAge,
    sender: String,
    desktop_id: Option<String>,
    dock_app: Option<App>,
    unseen: bool,
    grouped: bool,
    original_text: Option<(String, String, Vec<LiveNotificationButton>)>,
    generation: u64,
    deadline: Option<Instant>,
    active: bool,
    transient: bool,
}

impl Entry {
    fn set_previews(&mut self, show: bool) -> bool {
        if show {
            let Some((title, body, actions)) = self.original_text.take() else {
                return false;
            };
            self.card.title = title;
            self.card.body = body;
            if self.active {
                self.card.actions = actions;
            }
        } else if self.original_text.is_none() {
            self.original_text = Some((
                std::mem::replace(&mut self.card.title, "Уведомление".into()),
                std::mem::take(&mut self.card.body),
                std::mem::take(&mut self.card.actions),
            ));
        } else {
            return false;
        }
        true
    }

    fn clear_actions(&mut self) -> bool {
        if let Some((_, _, actions)) = &mut self.original_text {
            actions.clear();
        }
        let changed = self.card.has_default_action || !self.card.actions.is_empty();
        self.card.has_default_action = false;
        self.card.actions.clear();
        changed
    }
}

impl History {
    pub fn snapshot(&self) -> LiveNotificationCenter {
        LiveNotificationCenter {
            items: self
                .entries
                .iter()
                .filter(|entry| !entry.transient)
                .map(|entry| entry.card.clone())
                .collect(),
            expanded: self.expanded,
            detail: self.detail,
            hovered: None,
            offset: self.offset,
            dnd: self.dnd,
            available: self.available,
        }
    }

    pub fn online(&mut self) {
        self.available = true;
    }

    pub fn offline(&mut self) {
        self.available = false;
        self.pending = None;
        self.entries.retain_mut(|e| {
            e.active = false;
            e.deadline = None;
            e.clear_actions();
            !e.transient
        });
    }

    pub fn receive(
        &mut self,
        incoming: Notification,
        now: Instant,
        center_open: bool,
        prefs: &Preferences,
        closes: &mut Vec<Close>,
    ) -> bool {
        let Notification {
            id,
            generation,
            sender,
            app,
            title,
            body,
            icon,
            actions,
            desktop_id,
            dock_app,
            timeout_ms,
            urgency,
            transient,
            suppress_sound,
        } = incoming;
        let policy = prefs.for_app(desktop_id.as_deref());
        let replaced_unseen = self
            .entries
            .iter()
            .find(|entry| entry.card.id == id)
            .map(|entry| entry.unseen);
        if !policy.allow || (!policy.desktop && !policy.notification_center) {
            self.remove(id);
            self.reconcile_expansion();
            closes.push((id, generation, CloseReason::Undefined));
            return false;
        }
        let transient = transient || !policy.notification_center;
        if self.detail == Some(id) {
            // A replacement is a new delivery, even if its pixels look the same.
            self.close_detail();
        }
        if self.detail.is_none() {
            self.offset = 0;
        }
        // Continue to scope grouped history to the authenticated sender.
        let group = policy
            .group_by_app
            .then(|| {
                self.entries
                    .iter()
                    .find(|entry| {
                        entry.grouped
                            && entry.sender == sender
                            && entry.card.app == app
                            && entry.desktop_id == desktop_id
                    })
                    .map(|entry| entry.card.group)
            })
            .flatten()
            .unwrap_or_else(|| self.new_group());
        self.remove(id);
        let mut entry = Entry {
            card: LiveNotification {
                id,
                group,
                app,
                title,
                body,
                time: RelativeAge::Now.label(),
                icon,
                urgent: urgency == 2,
                has_default_action: actions.iter().any(|button| button.key == "default"),
                actions: actions
                    .into_iter()
                    .filter(|button| button.key != "default")
                    .collect(),
            },
            delivered: now,
            age: RelativeAge::Now,
            sender,
            desktop_id,
            dock_app,
            unseen: !center_open && !transient && replaced_unseen.unwrap_or(true),
            grouped: policy.group_by_app,
            original_text: None,
            generation,
            deadline: (timeout_ms != 0).then(|| now + Duration::from_millis(u64::from(timeout_ms))),
            active: true,
            transient,
        };
        entry.set_previews(prefs.show_previews);
        self.entries.push_front(entry);
        if self.dnd || center_open || !policy.desktop {
            self.discard_transient(id, closes);
        } else if let Some(old) = self.pending.replace(id) {
            self.discard_transient(old, closes);
        }
        if self.entries.len() > HISTORY_CAPACITY {
            let entry = self.entries.pop_back().expect("history exceeded capacity");
            if self.pending == Some(entry.card.id) {
                self.pending = None;
            }
            if entry.active {
                closes.push((entry.card.id, entry.generation, CloseReason::Undefined));
            }
        }
        self.reconcile_expansion();
        replaced_unseen.is_none() && !self.dnd && !suppress_sound && policy.desktop && policy.sound
    }

    fn new_group(&mut self) -> u64 {
        self.next_group = self.next_group.wrapping_add(1).max(1);
        self.next_group
    }

    pub fn mark_seen(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            changed |= std::mem::take(&mut entry.unseen);
        }
        changed
    }

    pub fn dock_badges(&self, prefs: &Preferences) -> DockBadges {
        let mut badges = DockBadges::default();
        for entry in &self.entries {
            if entry.unseen
                && let Some(app) = entry.dock_app
            {
                let policy = prefs.for_app(entry.desktop_id.as_deref());
                if policy.allow && policy.badge && policy.notification_center {
                    badges.add_unseen(app);
                }
            }
        }
        badges
    }

    pub fn unseen_external_badge(&self, desktop_id: &str, prefs: &Preferences) -> u8 {
        let policy = prefs.for_app(Some(desktop_id));
        if !policy.allow || !policy.badge || !policy.notification_center {
            return 0;
        }
        self.entries
            .iter()
            .filter(|entry| entry.unseen && entry.desktop_id.as_deref() == Some(desktop_id))
            .count()
            .min(u8::MAX as usize) as u8
    }

    pub fn card_policy(&self, id: u32, prefs: &Preferences) -> Option<Policy> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.card.id == id && entry.active)?;
        Some(prefs.for_app(entry.desktop_id.as_deref()))
    }

    /// Stop live protocol actions for an app that has just been blocked,
    /// without silently deleting the notification history already delivered.
    pub fn enforce_permissions(&mut self, prefs: &Preferences, closes: &mut Vec<Close>) -> bool {
        let mut changed = false;
        self.entries.retain_mut(|entry| {
            if !entry.active || prefs.for_app(entry.desktop_id.as_deref()).allow {
                return true;
            }
            entry.active = false;
            entry.deadline = None;
            entry.unseen = false;
            changed |= entry.clear_actions();
            if self.pending == Some(entry.card.id) {
                self.pending = None;
            }
            closes.push((entry.card.id, entry.generation, CloseReason::Undefined));
            !entry.transient
        });
        changed
    }

    pub fn previews_and_grouping(&mut self, prefs: &Preferences) -> bool {
        let regroup = self
            .entries
            .iter()
            .any(|entry| entry.grouped != prefs.for_app(entry.desktop_id.as_deref()).group_by_app);
        let mut changed = regroup;
        if !prefs.show_previews {
            changed |= self.close_detail();
        }
        for entry in &mut self.entries {
            changed |= entry.set_previews(prefs.show_previews);
        }
        if regroup {
            let mut entries = std::mem::take(&mut self.entries);
            for i in 0..entries.len() {
                let entry = &entries[i];
                let grouped = prefs.for_app(entry.desktop_id.as_deref()).group_by_app;
                let earlier = (0..i).find(|&j| {
                    let other = &entries[j];
                    grouped
                        && other.grouped
                        && other.sender == entry.sender
                        && other.card.app == entry.card.app
                        && other.desktop_id == entry.desktop_id
                });
                let group = earlier.map_or_else(|| self.new_group(), |j| entries[j].card.group);
                entries[i].grouped = grouped;
                entries[i].card.group = group;
            }
            self.entries = entries;
            self.expanded = None;
            self.close_detail();
            self.offset = 0;
        }
        changed
    }

    pub fn action_target(
        &self,
        id: u32,
        named_index: Option<usize>,
        now: Instant,
    ) -> Option<(u64, &str)> {
        let entry = self.entries.iter().find(|entry| {
            entry.card.id == id
                && entry.active
                && entry.deadline.is_none_or(|deadline| now < deadline)
        })?;
        let key = match named_index {
            Some(index) => entry.card.actions.get(index)?.key.as_str(),
            None if entry.card.has_default_action => "default",
            None => return None,
        };
        Some((entry.generation, key))
    }

    pub fn consume_action(&mut self, id: u32, generation: u64, index: Option<usize>) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.active && entry.card.id == id && entry.generation == generation)
        {
            entry.unseen = false;
            if let Some(index) = index {
                if index < entry.card.actions.len() {
                    entry.card.actions.remove(index);
                }
            } else {
                entry.card.has_default_action = false;
            }
        }
    }

    pub fn card(&self, id: u32) -> Option<&LiveNotification> {
        self.entries
            .iter()
            .find(|entry| entry.active && entry.card.id == id)
            .map(|e| &e.card)
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn take_pending(&mut self) -> Option<u32> {
        self.pending.take()
    }

    pub fn suppress_pending(&mut self, closes: &mut Vec<Close>) {
        if let Some(id) = self.take_pending() {
            self.discard_transient(id, closes);
        }
    }

    pub fn discard_transient(&mut self, id: u32, closes: &mut Vec<Close>) {
        if self.entries.iter().any(|e| e.card.id == id && e.transient) {
            self.dismiss(id, CloseReason::Expired, closes);
        }
    }

    pub fn dismiss(&mut self, id: u32, reason: CloseReason, closes: &mut Vec<Close>) {
        if let Some(entry) = self.remove(id).filter(|entry| entry.active) {
            closes.push((id, entry.generation, reason));
        }
        self.reconcile_expansion();
    }

    pub fn client_closed(&mut self, id: u32) {
        self.remove(id);
        self.reconcile_expansion();
    }

    fn remove(&mut self, id: u32) -> Option<Entry> {
        if self.pending == Some(id) {
            self.pending = None;
        }
        let pos = self.entries.iter().position(|e| e.card.id == id)?;
        self.entries.remove(pos)
    }

    pub fn close_detail(&mut self) -> bool {
        if self.detail.take().is_some() {
            self.offset = std::mem::take(&mut self.detail_previous_offset);
            true
        } else {
            false
        }
    }

    fn contains_history(&self, id: u32) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.card.id == id && !entry.transient)
    }

    fn pinned_priority(&self) -> Option<u32> {
        self.entries
            .iter()
            .find(|entry| !entry.transient && entry.card.urgent)
            .map(|entry| entry.card.id)
    }

    fn reconcile_expansion(&mut self) {
        if self.detail.is_some_and(|id| !self.contains_history(id)) {
            self.close_detail();
        }
        let pinned = self.pinned_priority();
        if let Some(group) = self.expanded
            && self
                .entries
                .iter()
                .filter(|e| !e.transient && e.card.group == group && Some(e.card.id) != pinned)
                .take(2)
                .count()
                < 2
        {
            self.expanded = None;
            if self.detail.is_none() {
                self.offset = 0;
            } else {
                self.detail_previous_offset = 0;
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.entries.iter().filter_map(|e| e.deadline).min()
    }

    /// Use the last rendered age bucket, not wall clock or a repeating timer.
    /// A due, missed boundary remains due until the UI catches up.
    pub fn label_deadline(&self) -> Option<Instant> {
        self.entries
            .iter()
            .filter(|entry| !entry.transient)
            .filter_map(|entry| entry.delivered.checked_add(entry.age.next()))
            .min()
    }

    pub fn refresh_labels(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            if entry.transient {
                continue;
            }
            let age = RelativeAge::from_elapsed(now.saturating_duration_since(entry.delivered));
            if entry.age != age {
                entry.age = age;
                entry.card.time = age.label();
                changed = true;
            }
        }
        changed
    }

    pub fn expire(&mut self, now: Instant, closes: &mut Vec<Close>) -> bool {
        let mut visual_change = false;
        self.entries.retain_mut(|e| {
            if e.deadline.is_some_and(|d| d <= now) {
                e.deadline = None;
                e.active = false;
                visual_change |= !e.transient && e.clear_actions();
                closes.push((e.card.id, e.generation, CloseReason::Expired));
                if self.pending == Some(e.card.id) {
                    self.pending = None;
                }
                !e.transient
            } else {
                true
            }
        });
        visual_change
    }

    pub fn perform(&mut self, action: LiveNotificationAction, closes: &mut Vec<Close>) {
        match action {
            LiveNotificationAction::Expand(group) => {
                self.expanded = Some(group);
                self.offset = 0;
            }
            LiveNotificationAction::Collapse(group) if self.expanded == Some(group) => {
                self.close_detail();
                self.expanded = None;
                self.offset = 0;
            }
            LiveNotificationAction::Collapse(_) => (),
            LiveNotificationAction::ShowDetail(id) if self.contains_history(id) => {
                if self.detail.is_none() {
                    self.detail_previous_offset = self.offset;
                }
                self.detail = Some(id);
                self.offset = 0;
            }
            LiveNotificationAction::HideDetail(id) if self.detail == Some(id) => {
                self.close_detail();
            }
            LiveNotificationAction::ShowDetail(_) | LiveNotificationAction::HideDetail(_) => (),
            LiveNotificationAction::Dismiss(id) if self.contains_history(id) => {
                self.dismiss(id, CloseReason::Dismissed, closes);
            }
            LiveNotificationAction::Dismiss(_) => (),
            LiveNotificationAction::ClearGroup(group) if self.expanded == Some(group) => {
                // The current priority card is rendered separately from the
                // timeline stack. The group affordance never affects it.
                let pinned = self.pinned_priority();
                self.retain_history(
                    |card| card.group != group || Some(card.id) == pinned,
                    closes,
                );
            }
            LiveNotificationAction::ClearGroup(_) => (),
            LiveNotificationAction::Clear => {
                self.retain_history(|_| false, closes);
                self.close_detail();
                self.expanded = None;
                self.offset = 0;
            }
            // Protocol actions must go through the current-generation worker.
            LiveNotificationAction::ActivateDefault(_)
            | LiveNotificationAction::InvokeNamed(..) => (),
            LiveNotificationAction::ToggleDnd => {
                self.dnd = !self.dnd;
                if self.dnd {
                    self.suppress_pending(closes);
                }
                self.offset = 0;
            }
        }
    }

    fn retain_history(
        &mut self,
        keep: impl Fn(&LiveNotification) -> bool,
        closes: &mut Vec<Close>,
    ) {
        self.entries.retain(|entry| {
            if entry.transient || keep(&entry.card) {
                return true;
            }
            if entry.active {
                closes.push((entry.card.id, entry.generation, CloseReason::Dismissed));
            }
            if self.pending == Some(entry.card.id) {
                self.pending = None;
            }
            false
        });
        self.reconcile_expansion();
    }

    pub fn set_offset(&mut self, value: usize) {
        self.offset = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(id: u32, sender: &str, app: &str) -> Notification {
        Notification {
            id,
            generation: u64::from(id),
            sender: sender.to_owned(),
            app: app.to_owned(),
            title: format!("title {id}"),
            body: String::new(),
            icon: None,
            actions: Vec::new(),
            desktop_id: None,
            dock_app: None,
            timeout_ms: 1000,
            urgency: 1,
            transient: false,
            suppress_sound: false,
        }
    }

    fn push(history: &mut History, incoming: Notification, now: Instant, closes: &mut Vec<Close>) {
        history.receive(incoming, now, false, &Preferences::default(), closes);
    }

    fn verified_note(id: u32) -> Notification {
        Notification {
            desktop_id: Some("local.veyra.Notes".into()),
            dock_app: Some(App::Notes),
            body: "Message body".into(),
            actions: vec![
                LiveNotificationButton {
                    key: "default".into(),
                    label: String::new(),
                },
                LiveNotificationButton {
                    key: "open-notebook".into(),
                    label: "Open notebook".into(),
                },
            ],
            ..notification(id, ":1.1", "Notes")
        }
    }

    fn policy_fixture() -> (
        tempfile::TempDir,
        veyra_ui::notification_prefs::Session,
        veyra_ui::notification_prefs::DesktopId,
    ) {
        use std::os::unix::fs::PermissionsExt;
        use veyra_ui::notification_prefs::{DesktopId, Session};
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let session = Session::new(dir.path()).unwrap();
        let id = DesktopId::parse("local.veyra.Notes").unwrap();
        session
            .remember("local.veyra.Notes", "Notes", true)
            .unwrap();
        (dir, session, id)
    }

    #[test]
    fn actions_require_current_live_generation_and_previews_hide_named_labels() {
        let (_dir, prefs, _) = policy_fixture();
        let mut history = History::default();
        let mut closes = Vec::new();
        let start = Instant::now();
        let private = prefs.set_show_previews(false).unwrap();
        history.receive(verified_note(1), start, false, &private, &mut closes);
        let card = &history.snapshot().items[0];
        assert_eq!(card.title, "Уведомление");
        assert!(card.body.is_empty());
        assert!(card.actions.is_empty());
        assert_eq!(history.action_target(1, None, start), Some((1, "default")));
        assert!(history.action_target(1, Some(0), start).is_none());

        let public = prefs.set_show_previews(true).unwrap();
        assert!(history.previews_and_grouping(&public));
        assert_eq!(history.snapshot().items[0].body, "Message body");
        assert_eq!(
            history.action_target(1, Some(0), start),
            Some((1, "open-notebook"))
        );
        history.consume_action(1, 9, Some(0));
        assert!(history.action_target(1, Some(0), start).is_some());
        history.consume_action(1, 1, Some(0));
        assert!(history.action_target(1, Some(0), start).is_none());

        let deadline = start + Duration::from_secs(1);
        assert!(
            history.action_target(1, None, deadline).is_none(),
            "activation cannot race tick expiry"
        );
        assert!(history.expire(deadline, &mut closes));
        assert!(
            history
                .snapshot()
                .items
                .iter()
                .all(|item| !item.has_default_action && item.actions.is_empty())
        );
        assert_eq!(closes.len(), 1);
    }

    #[test]
    fn watched_prefs_and_unseen_badges_follow_verified_delivery_not_app_unread_counts() {
        let (_dir, store, id) = policy_fixture();
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        let audible = store
            .set_policy(
                &id,
                Policy {
                    sound: true,
                    ..Policy::default()
                },
            )
            .unwrap();
        assert!(history.receive(verified_note(1), now, false, &audible, &mut closes));
        assert_eq!(history.dock_badges(&audible).count(App::Notes), 1);
        let replacement = Notification {
            generation: 2,
            ..verified_note(1)
        };
        assert!(!history.receive(replacement, now, false, &audible, &mut closes));
        assert_eq!(
            history.dock_badges(&audible).count(App::Notes),
            1,
            "replacement is not a new delivery"
        );
        assert!(history.mark_seen());
        assert_eq!(history.dock_badges(&audible).count(App::Notes), 0);
        assert!(!history.receive(verified_note(1), now, false, &audible, &mut closes));
        assert_eq!(
            history.dock_badges(&audible).count(App::Notes),
            0,
            "replacing seen does not restore badge"
        );

        let silent = Notification {
            suppress_sound: true,
            ..verified_note(2)
        };
        assert!(!history.receive(silent, now, false, &audible, &mut closes));
        assert_eq!(history.dock_badges(&audible).count(App::Notes), 1);
        let old = history.snapshot();
        assert_eq!(old.items[0].group, old.items[1].group);
        let split = store
            .set_policy(
                &id,
                Policy {
                    badge: false,
                    group_by_app: false,
                    ..Policy::default()
                },
            )
            .unwrap();
        assert!(history.previews_and_grouping(&split));
        let separate = history.snapshot();
        assert_ne!(separate.items[0].group, separate.items[1].group);
        assert_eq!(history.dock_badges(&split).count(App::Notes), 0);

        let blocked = store
            .set_policy(
                &id,
                Policy {
                    allow: false,
                    ..Policy::default()
                },
            )
            .unwrap();
        assert!(history.enforce_permissions(&blocked, &mut closes));
        assert!(history.action_target(2, None, now).is_none());
        assert_eq!(
            history.snapshot().items.len(),
            2,
            "archived bodies are not silently deleted"
        );
        assert!(!history.receive(verified_note(3), now, false, &blocked, &mut closes));
        assert_eq!(history.snapshot().items.len(), 2);
        assert_eq!(
            closes
                .iter()
                .map(|close| close.2 as u32)
                .collect::<Vec<_>>(),
            vec![4, 4, 4]
        );
    }

    #[test]
    fn center_only_and_banner_only_deliveries_are_not_equivalent() {
        let (_dir, store, id) = policy_fixture();
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        let center = store
            .set_policy(
                &id,
                Policy {
                    desktop: false,
                    sound: true,
                    ..Policy::default()
                },
            )
            .unwrap();
        assert!(!history.receive(verified_note(1), now, false, &center, &mut closes));
        assert!(history.take_pending().is_none());
        assert_eq!(history.snapshot().items.len(), 1);
        let banner = store
            .set_policy(
                &id,
                Policy {
                    notification_center: false,
                    ..Policy::default()
                },
            )
            .unwrap();
        assert!(!history.receive(verified_note(2), now, false, &banner, &mut closes));
        assert_eq!(history.take_pending(), Some(2));
        assert_eq!(history.snapshot().items.len(), 1);
        assert_eq!(history.dock_badges(&banner).count(App::Notes), 0);
    }

    #[test]
    fn groups_are_scoped_to_the_sender_and_survive_replacement() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        push(
            &mut history,
            notification(1, ":1.1", "App"),
            now,
            &mut closes,
        );
        push(
            &mut history,
            notification(2, ":1.2", "App"),
            now,
            &mut closes,
        );
        push(
            &mut history,
            notification(3, ":1.1", "App"),
            now,
            &mut closes,
        );
        push(
            &mut history,
            notification(4, ":1.1", "Other"),
            now,
            &mut closes,
        );
        let view = history.snapshot();
        assert_eq!(view.items[1].group, view.items[3].group);
        assert_ne!(view.items[1].group, view.items[2].group);
        assert_ne!(view.items[0].group, view.items[1].group);
        let mut replacement = notification(1, ":1.1", "App");
        replacement.title = "replacement".into();
        replacement.generation = 5;
        push(&mut history, replacement, now, &mut closes);
        let view = history.snapshot();
        assert_eq!(view.items.len(), 4);
        assert_eq!(view.items[0].title, "replacement");
        assert_eq!(view.items[0].group, view.items[2].group);
        assert!(closes.is_empty());
        history.dismiss(1, CloseReason::Dismissed, &mut closes);
        assert_eq!((closes[0].0, closes[0].1), (1, 5));
    }

    #[test]
    fn detail_restores_offset_and_cannot_follow_replacement_or_removed_card() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        push(
            &mut history,
            notification(1, ":1.1", "App"),
            now,
            &mut closes,
        );
        history.set_offset(3);
        history.perform(LiveNotificationAction::ShowDetail(1), &mut closes);
        assert_eq!(history.snapshot().detail, Some(1));
        assert_eq!(history.snapshot().offset, 0);
        history.set_offset(9);
        history.perform(LiveNotificationAction::HideDetail(2), &mut closes);
        assert_eq!(
            history.snapshot().offset,
            9,
            "stale Back cannot close a different detail"
        );
        history.perform(LiveNotificationAction::HideDetail(1), &mut closes);
        assert_eq!(history.snapshot().offset, 3);
        history.perform(LiveNotificationAction::ShowDetail(1), &mut closes);
        let mut replacement = notification(1, ":1.1", "App");
        replacement.generation = 5;
        push(&mut history, replacement, now, &mut closes);
        assert_eq!(history.snapshot().detail, None);
        history.perform(LiveNotificationAction::ShowDetail(1), &mut closes);
        history.client_closed(1);
        assert_eq!(history.snapshot().detail, None);
        assert!(closes.is_empty());
    }

    #[test]
    fn dismiss_only_closes_active_card_and_group_clear_preserves_separate_priority() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        push(
            &mut history,
            notification(1, ":1.1", "App"),
            now,
            &mut closes,
        );
        let expired = now + Duration::from_secs(1);
        history.expire(expired, &mut closes);
        history.perform(LiveNotificationAction::Dismiss(1), &mut closes);
        assert!(history.snapshot().items.is_empty());
        assert_eq!(closes.len(), 1, "archived card already told its client");
        closes.clear();

        for id in 2..=5 {
            let mut incoming = notification(id, ":1.1", if id == 5 { "Other" } else { "App" });
            if id == 4 {
                incoming.urgency = 2;
            }
            push(&mut history, incoming, expired, &mut closes);
        }
        let group = history.snapshot().items[1].group;
        history.perform(LiveNotificationAction::ClearGroup(group), &mut closes);
        assert!(closes.is_empty(), "collapsed groups do not expose clear");
        history.perform(LiveNotificationAction::Expand(group), &mut closes);
        history.perform(LiveNotificationAction::ClearGroup(group), &mut closes);
        let remaining: Vec<_> = history
            .snapshot()
            .items
            .iter()
            .map(|card| card.id)
            .collect();
        assert_eq!(remaining, vec![5, 4]);
        assert_eq!(history.snapshot().expanded, None);
        assert_eq!(
            closes
                .iter()
                .map(|close| (close.0, close.2 as u32))
                .collect::<Vec<_>>(),
            vec![(3, 2), (2, 2)]
        );
        history.perform(LiveNotificationAction::Dismiss(4), &mut closes);
        assert_eq!(
            (closes.last().unwrap().0, closes.last().unwrap().2 as u32),
            (4, 2)
        );
        assert_eq!(history.snapshot().items[0].id, 5);
    }

    #[test]
    fn labels_follow_monotonic_bucket_boundaries_without_repainting_within_a_bucket() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        push(
            &mut history,
            notification(1, ":1.1", "App"),
            now,
            &mut closes,
        );
        assert_eq!(history.snapshot().items[0].time, "сейчас");
        assert_eq!(
            history.label_deadline(),
            Some(now + Duration::from_secs(60))
        );
        assert!(!history.refresh_labels(now + Duration::from_millis(59_999)));

        for (elapsed, next, label) in [
            (60, 120, "1 мин"),
            (120, 180, "2 мин"),
            (3_599, 3_600, "59 мин"),
            (3_600, 7_200, "1 ч"),
            (86_399, 86_400, "23 ч"),
            (86_400, 172_800, "1 дн"),
            (172_900, 259_200, "2 дн"),
        ] {
            let at = now + Duration::from_secs(elapsed);
            assert!(history.refresh_labels(at));
            assert_eq!(history.snapshot().items[0].time, label);
            assert!(!history.refresh_labels(at));
            assert_eq!(
                history.label_deadline(),
                Some(now + Duration::from_secs(next))
            );
        }
    }

    #[test]
    fn replacement_restarts_relative_age_and_transient_items_have_no_center_timer() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        let mut ephemeral = notification(2, ":1.1", "App");
        ephemeral.transient = true;
        push(&mut history, ephemeral, now, &mut closes);
        assert_eq!(history.label_deadline(), None);
        push(
            &mut history,
            notification(1, ":1.1", "App"),
            now,
            &mut closes,
        );
        let later = now + Duration::from_secs(150);
        assert!(history.refresh_labels(later));
        assert_eq!(history.snapshot().items[0].time, "2 мин");
        let mut replacement = notification(1, ":1.1", "App");
        replacement.generation = 3;
        push(&mut history, replacement, later, &mut closes);
        assert_eq!(history.snapshot().items[0].time, "сейчас");
        assert_eq!(
            history.label_deadline(),
            Some(later + Duration::from_secs(60))
        );
    }

    #[test]
    fn validated_icon_follows_replacement_and_expiry_without_retaining_stale_art() {
        use veyra_shell::NotificationIcon;

        let red = NotificationIcon::from_rgba8(1, 1, &[210, 60, 50, 255]).unwrap();
        let blue = NotificationIcon::from_rgba8(1, 1, &[50, 60, 210, 255]).unwrap();
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        let mut first = notification(1, ":1.1", "App");
        first.icon = Some(red.clone());
        push(&mut history, first, now, &mut closes);
        let old_snapshot = history.snapshot();
        assert!(old_snapshot.items[0].icon.as_ref() == Some(&red));

        let mut replacement = notification(1, ":1.1", "App");
        replacement.icon = Some(blue.clone());
        replacement.generation = 2;
        push(&mut history, replacement, now, &mut closes);
        assert!(history.card(1).unwrap().icon.as_ref() == Some(&blue));
        assert!(old_snapshot.items[0].icon.as_ref() == Some(&red));

        let mut no_icon = notification(1, ":1.1", "App");
        no_icon.generation = 3;
        push(&mut history, no_icon, now, &mut closes);
        assert!(
            history.card(1).unwrap().icon.is_none(),
            "replacement uses fallback"
        );
        assert!(
            history.snapshot().items[0].icon.is_none(),
            "no stale art in history"
        );

        let mut expiring = notification(2, ":1.1", "App");
        expiring.icon = Some(blue.clone());
        push(&mut history, expiring, now, &mut closes);
        history.expire(now + Duration::from_secs(1), &mut closes);
        assert!(history.card(2).is_none());
        assert!(history.snapshot().items[0].icon.as_ref() == Some(&blue));
        history.perform(LiveNotificationAction::Clear, &mut closes);
        assert!(history.snapshot().items.is_empty());
        assert_eq!(
            closes.len(),
            2,
            "already expired entries are not closed twice"
        );
    }

    #[test]
    fn expiry_archives_ordinary_items_and_closes_once() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        push(
            &mut history,
            notification(1, ":1.1", "App"),
            now,
            &mut closes,
        );
        let mut transient = notification(2, ":1.1", "App");
        transient.transient = true;
        push(&mut history, transient, now, &mut closes);
        history.expire(now + Duration::from_secs(1), &mut closes);
        assert!(history.card(1).is_none());
        assert!(history.card(2).is_none());
        assert_eq!(history.snapshot().items[0].id, 1);
        assert_eq!(closes.iter().map(|c| c.0).collect::<Vec<_>>(), vec![2, 1]);
        history.perform(LiveNotificationAction::Clear, &mut closes);
        assert!(history.snapshot().items.is_empty());
        assert_eq!(closes.len(), 2);
    }

    #[test]
    fn dnd_is_ephemeral_keeps_history_and_drops_transient() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        history.online();
        history.perform(LiveNotificationAction::ToggleDnd, &mut closes);
        push(
            &mut history,
            notification(1, ":1.1", "App"),
            now,
            &mut closes,
        );
        push(
            &mut history,
            Notification {
                transient: true,
                ..notification(2, ":1.1", "App")
            },
            now,
            &mut closes,
        );
        assert!(history.take_pending().is_none());
        assert_eq!(history.snapshot().items.len(), 1);
        assert_eq!(closes[0].0, 2);
        history.offline();
        assert!(!history.snapshot().available);
        assert_eq!(history.snapshot().items.len(), 1);
        assert!(!History::default().snapshot().dnd);
    }

    #[test]
    fn capacity_evicts_oldest_and_client_close_does_not_emit() {
        let mut history = History::default();
        let mut closes = Vec::new();
        let now = Instant::now();
        for id in 1..=(HISTORY_CAPACITY as u32 + 1) {
            push(
                &mut history,
                notification(id, ":1.1", "App"),
                now,
                &mut closes,
            );
        }
        assert_eq!(history.snapshot().items.len(), HISTORY_CAPACITY);
        assert_eq!(closes[0].0, 1);
        history.client_closed(2);
        assert_eq!(closes.len(), 1);
        assert_eq!(history.snapshot().items.len(), HISTORY_CAPACITY - 1);
    }
}
