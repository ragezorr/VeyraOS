//! Session-only launch identity and pin ordering for the external Dock slots.
use crate::spotlight_apps::{AppEntry, LaunchRecord};
use std::{fs, os::unix::fs::MetadataExt};
use veyra_shell::{MAX_EXTERNAL_DOCK_SLOTS, NotificationIcon};

#[derive(Default)]
pub(crate) struct ExternalDock {
    pub slots: Vec<Slot>,
    pub revision: u64,
}

pub(crate) struct Slot {
    pub launch_started: Option<std::time::Instant>,
    pub entry: AppEntry,
    pub icon: Option<NotificationIcon>,
    pub pinned: bool,
    pub launch: Option<LaunchRecord>,
    pub exited: bool,
    pub pending: Option<u64>,
    pub launch_failed: bool,
}

impl Slot {
    /// A successfully started, authenticated generation is running even
    /// before its first toplevel or between documents. A still-pending
    /// request is not a running application. An authenticated GUI child
    /// can keep the app running after its launcher exits.
    pub fn running(&self, has_verified_window: bool) -> bool {
        has_verified_window || self.launch.is_some() && !self.exited
    }

    pub fn activity(&self) -> bool {
        self.pending.is_some() || self.running(false)
    }
}

impl ExternalDock {
    pub fn index(&self, id: &str) -> Option<usize> {
        self.slots.iter().position(|slot| slot.entry.id() == id)
    }

    fn pin_boundary(&self) -> usize {
        let boundary = self.slots.iter().take_while(|slot| slot.pinned).count();
        debug_assert!(self.slots[boundary..].iter().all(|slot| !slot.pinned));
        boundary
    }

    pub fn pinned_ids(&self) -> impl Iterator<Item = &str> + '_ {
        self.slots[..self.pin_boundary()]
            .iter()
            .map(|slot| slot.entry.id())
    }

    fn changed(&mut self) {
        // Input gestures use a presented revision; any move or membership
        // change invalidates a captured index before it can address a new ID.
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn insert(
        &mut self,
        entry: AppEntry,
        icon: Option<NotificationIcon>,
        pinned: bool,
    ) -> bool {
        if pinned && !entry.pinnable() {
            return false;
        }
        if let Some(i) = self.index(entry.id()) {
            let entry_changed = self.slots[i].entry != entry;
            if entry_changed && (self.slots[i].activity() || self.slots[i].launch.is_some()) {
                return false;
            }
            let slot = &mut self.slots[i];
            slot.entry = entry;
            if icon.is_some() || entry_changed {
                slot.icon = icon;
            }
            if pinned && !slot.pinned {
                self.move_pin(i, true);
            } else if entry_changed {
                self.changed();
            }
        } else {
            if self.slots.len() >= MAX_EXTERNAL_DOCK_SLOTS {
                return false;
            }
            let index = if pinned {
                self.pin_boundary()
            } else {
                self.slots.len()
            };
            self.slots.insert(
                index,
                Slot {
                    launch_started: None,
                    entry,
                    icon,
                    pinned,
                    launch: None,
                    exited: false,
                    pending: None,
                    launch_failed: false,
                },
            );
            self.changed();
        }
        true
    }

    /// Membership changes relocate only this app. Preserve the order of both
    /// surviving groups, and retain the entire launch/watch state of the slot.
    pub fn set_pin(&mut self, id: &str, pinned: bool) -> bool {
        let Some(i) = self.index(id) else {
            return false;
        };
        let slot = &self.slots[i];
        if slot.pinned == pinned || (pinned && !slot.entry.pinnable()) {
            return false;
        }
        self.move_pin(i, pinned);
        true
    }

    fn move_pin(&mut self, index: usize, pinned: bool) {
        let mut slot = self.slots.remove(index);
        slot.pinned = pinned;
        self.slots.insert(self.pin_boundary(), slot);
        self.changed();
    }

    /// Drop a pinned app at another pinned app's previous ordinal.
    /// Canonical IDs are the sole handles; unknown or recent slots are inert.
    pub fn reorder_pinned(&mut self, source_id: &str, target_id: &str) -> bool {
        let (Some(source), Some(target)) = (self.index(source_id), self.index(target_id)) else {
            return false;
        };
        let boundary = self.pin_boundary();
        if source == target || source >= boundary || target >= boundary {
            return false;
        }
        let slot = self.slots.remove(source);
        self.slots.insert(target, slot);
        self.changed();
        true
    }

    pub fn prune(&mut self, mapped: impl Fn(&str) -> bool) -> bool {
        let before = self.slots.len();
        self.slots.retain_mut(|slot| {
            let mapped = mapped(slot.entry.id());
            // A retired generation must not keep a pinned entry stale forever.
            // A surviving authenticated GUI child, however, still owns the
            // binding even when its launcher has already exited.
            if slot.exited && !mapped && slot.pending.is_none() {
                slot.launch = None;
                slot.launch_started = None;
            }
            slot.pinned || slot.activity() || mapped
        });
        if self.slots.len() == before {
            false
        } else {
            self.changed();
            true
        }
    }
}

/// Non-persistent policy for one verified external application's mapped
/// windows. Slot order is stable during activation; depth is live stacking
/// order (the most recent foreground document has the largest depth).
#[derive(Clone, Copy, Debug)]
pub(crate) struct FocusCandidate {
    pub depth: usize,
    pub visible: bool,
    pub current_space: bool,
    pub focused: bool,
}

pub(crate) fn activation_window(windows: &[FocusCandidate]) -> Option<usize> {
    let any_visible = windows.iter().any(|w| w.visible);
    let eligible = |w: &FocusCandidate| !any_visible || w.visible;
    if let Some(current) = windows.iter().position(|w| w.focused && eligible(w)) {
        return (1..=windows.len())
            .map(|step| (current + step) % windows.len())
            .find(|&i| eligible(&windows[i]));
    }
    windows
        .iter()
        .enumerate()
        .filter(|(_, w)| eligible(w))
        .max_by_key(|(_, w)| (w.current_space, w.depth))
        .map(|(index, _)| index)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Process {
    pub pid: u32,
    pub start: u64,
}

fn parse_stat(stat: &str) -> Option<(u32, u64)> {
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_ascii_whitespace();
    // Fields 3 (state), 4 (ppid), and 22 (process starttime).
    let parent = fields.nth(1)?.parse().ok()?;
    let start = fields.nth(17)?.parse().ok()?;
    Some((parent, start))
}

fn stat(pid: u32) -> Option<(u32, u64)> {
    if pid == 0 {
        return None;
    }
    let data = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&data)
}

fn executable_matches(pid: u32, uid: u32, launch: &LaunchRecord) -> bool {
    let process = format!("/proc/{pid}");
    if !fs::symlink_metadata(&process).is_ok_and(|info| info.is_dir() && info.uid() == uid) {
        return false;
    }
    let exe = format!("{process}/exe");
    fs::read_link(&exe).is_ok_and(|path| path == launch.executable)
        && fs::metadata(&exe)
            .is_ok_and(|meta| meta.dev() == launch.exe_dev && meta.ino() == launch.exe_ino)
}

/// Verify at binding time. A second start-time read guards against PID recycling
/// during the executable/lineage read. No unrelated window can claim a slot
/// by using the launcher's advertised app_id alone.
pub(crate) fn match_launch(pid: u32, uid: u32, launch: &LaunchRecord) -> Option<Process> {
    let (_, start) = stat(pid)?;
    if !executable_matches(pid, uid, launch) {
        return None;
    }
    let mut cursor = pid;
    for _ in 0..24 {
        let (parent, cursor_start) = stat(cursor)?;
        if cursor == launch.pid {
            return (cursor_start == launch.start_time && stat(pid)?.1 == start)
                .then_some(Process { pid, start });
        }
        if parent <= 1 || parent == cursor || cursor_start < launch.start_time {
            return None;
        }
        cursor = parent;
    }
    None
}

/// Recheck an established binding before focusing it or accepting lifecycle
/// changes. A verified child can survive its launcher; its start token does not.
pub(crate) fn still_matches(process: Process, uid: u32, launch: &LaunchRecord) -> bool {
    stat(process.pid).is_some_and(|(_, start)| start == process.start)
        && executable_matches(process.pid, uid, launch)
        && stat(process.pid).is_some_and(|(_, start)| start == process.start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spotlight_apps::test_pinnable_entry;
    use std::path::PathBuf;

    #[test]
    fn activation_uses_live_frontmost_then_cycles_only_visible_siblings() {
        let candidates = |data: &[(usize, bool, bool, bool)]| {
            data.iter()
                .map(|&(depth, visible, current_space, focused)| FocusCandidate {
                    depth,
                    visible,
                    current_space,
                    focused,
                })
                .collect::<Vec<_>>()
        };
        // The first bound document is minimized; a visible foreign-space
        // document can have a higher stacking depth than both local ones.
        let mut ws = candidates(&[
            (5, false, true, false),
            (3, true, true, false),
            (1, true, true, false),
            (6, true, false, false),
        ]);
        assert_eq!(activation_window(&[]), None);
        assert_eq!(activation_window(&ws), Some(1));
        for (focused, next) in [(1, 2), (2, 3), (3, 1)] {
            ws.iter_mut().for_each(|w| w.focused = false);
            ws[focused].focused = true;
            assert_eq!(activation_window(&ws), Some(next));
        }
        ws.iter_mut().for_each(|w| w.focused = false);
        ws[1].visible = false;
        ws[2].visible = false;
        assert_eq!(activation_window(&ws), Some(3));
        ws[3].visible = false;
        assert_eq!(activation_window(&ws), Some(0));
    }

    fn add(dock: &mut ExternalDock, id: &str, pinned: bool) -> bool {
        dock.insert(test_pinnable_entry(id, 1), None, pinned)
    }

    fn ids(dock: &ExternalDock) -> Vec<&str> {
        dock.slots.iter().map(|slot| slot.entry.id()).collect()
    }

    #[test]
    fn reorder_accepts_only_pins_preserves_recent_indices_and_invalidates_hit_revision() {
        let mut dock = ExternalDock::default();
        assert!(add(&mut dock, "Recent.One", false));
        assert!(add(&mut dock, "Pinned.One", true));
        assert!(add(&mut dock, "Recent.Two", false));
        assert!(add(&mut dock, "Pinned.Two", true));
        assert_eq!(
            ids(&dock),
            ["Pinned.One", "Pinned.Two", "Recent.One", "Recent.Two"]
        );
        assert!(!add(&mut dock, "Too.Many", true));
        let revision = dock.revision;

        assert!(!dock.reorder_pinned("Pinned.One", "Recent.Two"));
        assert!(!dock.reorder_pinned("Recent.One", "Pinned.Two"));
        assert!(!dock.reorder_pinned("Pinned.One", "Pinned.One"));
        assert!(!dock.reorder_pinned("Pinned.One", "pinned.Two"));
        assert!(!dock.reorder_pinned("Pinned.One.desktop", "Pinned.Two"));
        assert_eq!(dock.revision, revision);
        assert!(dock.reorder_pinned("Pinned.One", "Pinned.Two"));
        assert_eq!(
            dock.pinned_ids().collect::<Vec<_>>(),
            ["Pinned.Two", "Pinned.One"]
        );
        assert_eq!(
            ids(&dock),
            ["Pinned.Two", "Pinned.One", "Recent.One", "Recent.Two"]
        );
        assert_eq!(dock.revision, revision.wrapping_add(1));
        assert!(dock.reorder_pinned("Pinned.One", "Pinned.Two"));
        assert_eq!(
            dock.pinned_ids().collect::<Vec<_>>(),
            ["Pinned.One", "Pinned.Two"]
        );
        assert_eq!(dock.revision, revision.wrapping_add(2));
    }

    #[test]
    fn membership_moves_entire_slot_without_discarding_launches_or_recent_order() {
        let mut dock = ExternalDock::default();
        assert!(add(&mut dock, "Pinned.One", true));
        assert!(add(&mut dock, "Recent.One", false));
        assert!(add(&mut dock, "Pinned.Two", true));
        assert!(add(&mut dock, "Recent.Live", false));
        let live_i = dock.index("Recent.Live").unwrap();
        let launch = LaunchRecord {
            desktop_id: "Recent.Live".into(),
            pid: 91,
            start_time: 123,
            executable: PathBuf::from("/fixture-never-opened"),
            exe_dev: 12,
            exe_ino: 567,
        };
        let art = NotificationIcon::from_rgba8(1, 1, &[30, 60, 70, 255]).unwrap();
        dock.slots[live_i].launch = Some(launch.clone());
        dock.slots[live_i].icon = Some(art.clone());
        dock.slots[live_i].pending = Some(21);
        let revision = dock.revision;

        assert!(dock.set_pin("Recent.Live", true));
        assert!(!dock.set_pin("Recent.Live", true));
        assert!(!dock.set_pin("Missing", false));
        assert_eq!(
            ids(&dock),
            ["Pinned.One", "Pinned.Two", "Recent.Live", "Recent.One"]
        );
        assert_eq!(dock.revision, revision.wrapping_add(1));
        assert!(dock.reorder_pinned("Recent.Live", "Pinned.One"));
        let live = &dock.slots[0];
        assert_eq!(live.launch.as_ref(), Some(&launch));
        assert_eq!(live.pending, Some(21));
        assert!(live.icon.as_ref() == Some(&art));
        assert!(!dock.insert(test_pinnable_entry("Recent.Live", 2), None, true));
        assert_eq!(dock.revision, revision.wrapping_add(2));

        assert!(dock.set_pin("Recent.Live", false));
        assert_eq!(
            ids(&dock),
            ["Pinned.One", "Pinned.Two", "Recent.Live", "Recent.One"]
        );
        assert!(dock.prune(|_| false));
        assert_eq!(ids(&dock), ["Pinned.One", "Pinned.Two", "Recent.Live"]);
        assert_eq!(dock.slots[2].launch.as_ref(), Some(&launch));
        assert_eq!(dock.slots[2].pending, Some(21));
        assert!(!dock.prune(|_| false));
    }

    #[test]
    fn running_indicator_distinguishes_launch_request_live_process_and_verified_child() {
        let mut dock = ExternalDock::default();
        assert!(add(&mut dock, "Pinned.Running", true));
        let slot = &mut dock.slots[0];
        assert!(!slot.running(false));
        slot.pending = Some(1);
        assert!(slot.activity());
        assert!(!slot.running(false), "pending launch is not a running app");
        slot.pending = None;
        slot.launch = Some(LaunchRecord {
            desktop_id: "Pinned.Running".into(),
            pid: 91,
            start_time: 123,
            executable: PathBuf::from("/fixture-never-opened"),
            exe_dev: 12,
            exe_ino: 567,
        });
        assert!(slot.running(false), "a live app need not have a document");
        assert!(slot.running(true));
        slot.exited = true;
        assert!(slot.running(true), "an authenticated GUI child can outlive its launcher");
        assert!(!slot.running(false));
        assert!(!slot.activity());
    }

    #[test]
    fn retired_pinned_generation_allows_updated_entry_without_duplicate() {
        let mut dock = ExternalDock::default();
        assert!(add(&mut dock, "Pinned.Live", true));
        assert!(add(&mut dock, "Pinned.Other", true));
        let slot = &mut dock.slots[0];
        slot.launch = Some(LaunchRecord {
            desktop_id: "Pinned.Live".into(),
            pid: 91,
            start_time: 123,
            executable: PathBuf::from("/fixture-never-opened"),
            exe_dev: 12,
            exe_ino: 567,
        });
        slot.exited = true;
        slot.launch_started = Some(std::time::Instant::now());
        let updated = test_pinnable_entry("Pinned.Live", 2);
        let revision = dock.revision;

        // The launcher is gone, but a verified GUI child still owns a window.
        assert!(!dock.prune(|id| id == "Pinned.Live"));
        assert!(dock.slots[0].launch.is_some());
        assert!(!dock.insert(updated.clone(), None, false));
        assert_eq!(dock.revision, revision);

        // Once its last verified window is gone, the same pinned identity can
        // adopt new desktop metadata and a future launch generation in place.
        assert!(!dock.prune(|_| false));
        assert!(dock.slots[0].launch.is_none());
        assert!(dock.slots[0].launch_started.is_none());
        assert!(dock.insert(updated.clone(), None, false));
        assert_eq!(dock.slots[0].entry, updated);
        assert_eq!(ids(&dock), ["Pinned.Live", "Pinned.Other"]);
        assert!(dock.slots[0].pinned);
        assert_eq!(dock.revision, revision.wrapping_add(1));
    }

    #[test]
    fn verified_reinsertion_pins_once_and_restores_in_supplied_order() {
        let mut dock = ExternalDock::default();
        assert!(add(&mut dock, "Recent", false));
        for id in ["Pin.Zed", "Pin.Alpha"] {
            assert!(add(&mut dock, id, true));
        }
        assert_eq!(
            dock.pinned_ids().collect::<Vec<_>>(),
            ["Pin.Zed", "Pin.Alpha"]
        );
        let revision = dock.revision;
        assert!(add(&mut dock, "Pin.Zed", true));
        assert_eq!(dock.revision, revision);
        assert!(add(&mut dock, "Recent", true));
        assert_eq!(
            dock.pinned_ids().collect::<Vec<_>>(),
            ["Pin.Zed", "Pin.Alpha", "Recent"]
        );
        assert_eq!(dock.revision, revision.wrapping_add(1));
        assert!(dock.insert(test_pinnable_entry("Pin.Zed", 2), None, false));
        assert_eq!(
            dock.pinned_ids().collect::<Vec<_>>(),
            ["Pin.Zed", "Pin.Alpha", "Recent"]
        );
        assert_eq!(dock.revision, revision.wrapping_add(2));
    }

    #[test]
    fn launch_binding_checks_pid_start_uid_and_executable_inode() {
        let pid = std::process::id();
        let process = format!("/proc/{pid}");
        let uid = fs::metadata(&process).unwrap().uid();
        let executable = fs::read_link(format!("{process}/exe")).unwrap();
        let info = fs::metadata(format!("{process}/exe")).unwrap();
        let (_, start) = stat(pid).unwrap();
        let mut record = LaunchRecord {
            desktop_id: "org.veyra.qa.VerifiedIdentity".into(),
            pid,
            start_time: start,
            executable,
            exe_dev: info.dev(),
            exe_ino: info.ino(),
        };
        let verified = match_launch(pid, uid, &record).unwrap();
        assert_eq!(verified, Process { pid, start });
        assert!(still_matches(verified, uid, &record));
        assert!(match_launch(pid, uid.wrapping_add(1), &record).is_none());
        record.start_time = start.wrapping_add(1);
        assert!(
            match_launch(pid, uid, &record).is_none(),
            "reused PID must not bind"
        );
        record.start_time = start;
        record.exe_ino = record.exe_ino.wrapping_add(1);
        assert!(!still_matches(verified, uid, &record));
        assert!(
            match_launch(pid, uid, &record).is_none(),
            "the same path alone is insufficient"
        );
    }

    #[test]
    fn proc_stat_uses_the_final_close_paren_and_exact_field_numbers() {
        let middle = "0 ".repeat(17);
        let stat = format!("123 (name ) has ) chars) S 456 {middle}789 99 22");
        assert_eq!(parse_stat(&stat), Some((456, 789)));
        assert!(parse_stat("123 (short) S 1 2").is_none());
        assert!(parse_stat("123 missing fields").is_none());
    }
}
