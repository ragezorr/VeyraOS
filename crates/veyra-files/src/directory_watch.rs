//! Event-driven, scoped directory observation. No periodic polling when idle.
//! Linux inotify follows the verified directory FD, never an unchecked user path.
use super::file_operations::Directory;
use std::{
    ffi::CString,
    fs::File,
    io::{self, Read},
    os::fd::{AsRawFd, FromRawFd, RawFd},
    time::{Duration, Instant},
};
const DEBOUNCE: Duration = Duration::from_millis(120);
const MASK: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO | libc::IN_ATTRIB | libc::IN_CLOSE_WRITE
    | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT | libc::IN_ONLYDIR;

#[derive(Default)]
pub(super) struct DirectoryWatch {
    target: Option<Directory>,
    fd: Option<File>,
    due: Option<Instant>,
}

impl DirectoryWatch {
    pub(super) fn fd(&self) -> RawFd {
        self.fd.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }

    pub(super) fn sync(&mut self, current: Option<&Directory>) {
        if self.target.as_ref() == current { return; }
        self.target = current.cloned();
        self.fd = None;
        self.due = None;
        if let Some(target) = current {
            self.fd = Self::register(target).ok();
            // Close the listing-to-watch gap with one coalesced rescan.
            // No repeated timer on unsupported filesystems.
            if self.fd.is_some() { self.request(false); }
        }
    }

    fn register(target: &Directory) -> io::Result<File> {
        let pin = target.watch_pin().map_err(|_| io::Error::other("directory changed"))?;
        let path = CString::new(format!("/proc/self/fd/{}", pin.as_raw_fd()))?;
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 { return Err(io::Error::last_os_error()); }
        let fd = unsafe { File::from_raw_fd(raw) };
        if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), MASK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }

    pub(super) fn request(&mut self, immediate: bool) {
        let when = Instant::now() + if immediate { Duration::ZERO } else { DEBOUNCE };
        self.due = Some(self.due.map_or(when, |old| old.min(when)));
    }

    /// The first event sets the deadline; bursts are drained in bounded chunks.
    /// On invalidation, trigger a single re-read, then rearm if appropriate.
    pub(super) fn ready(&mut self, broken: bool) {
        if broken {
            self.fd = None;
            self.request(false);
            return;
        }
        let Some(fd) = self.fd.as_mut() else { return; };
        let mut block = [0u8; 8192];
        let mut changed = false;
        let mut invalid = false;
        for _ in 0..8 {
            match fd.read(&mut block) {
                Ok(0) => { invalid = true; break; }
                Ok(n) => {
                    let mut rest = &block[..n];
                    while rest.len() >= 16 {
                        let mask = u32::from_ne_bytes(rest[4..8].try_into().unwrap());
                        let size = u32::from_ne_bytes(rest[12..16].try_into().unwrap()) as usize;
                        let Some(name) = rest.get(16..).and_then(|b| b.get(..size)) else {
                            invalid = true;
                            break;
                        };
                        let name = name.split(|&b| b == 0).next().unwrap_or_default();
                        // The app owns transaction files; hidden items are not
                        // listed. Ignore private staging-only churn.
                        let self_event = mask & (libc::IN_IGNORED | libc::IN_DELETE_SELF
                            | libc::IN_MOVE_SELF | libc::IN_UNMOUNT) != 0;
                        invalid |= self_event;
                        changed |= self_event || mask & libc::IN_Q_OVERFLOW != 0
                            || !name.starts_with(b".");
                        rest = &rest[16+size..];
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => { invalid = true; break; }
            }
        }
        if invalid { self.fd = None; }
        if changed || invalid { self.request(false); }
    }

    /// A deferred update waits for a user gesture/mutation to finish. No
    /// zero-timeout busy loop while an editor, menu or drag is active.
    pub(super) fn timeout(&self, allowed: bool) -> i32 {
        if !allowed { return -1; }
        self.due.map_or(-1, |when| {
            let left = when.saturating_duration_since(Instant::now());
            if left.is_zero() { 0 } else { left.as_millis().max(1).min(i32::MAX as u128) as i32 }
        })
    }

    pub(super) fn take_due(&mut self, allowed: bool) -> bool {
        if self.timeout(allowed) != 0 { return false; }
        self.due = None;
        true
    }

    pub(super) fn rearm_after_refresh(&mut self, current: Option<&Directory>) {
        if self.target.as_ref() != current { self.sync(current); }
        else if self.fd.is_none() {
            self.fd = current.and_then(|t| Self::register(t).ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, thread};

    fn observed(path: &std::path::Path) -> Directory {
        Directory::observed(path.to_path_buf(), vec![], &fs::metadata(path).unwrap()).unwrap()
    }

    #[test]
    fn creation_removal_rename_and_change_wake_without_idle_timer() {
        let tmp = tempfile::tempdir().unwrap();
        let d = observed(tmp.path());
        let mut w = DirectoryWatch::default();
        w.sync(Some(&d));
        assert!(w.fd() >= 0);
        w.request(true);
        assert!(w.take_due(true));
        assert_eq!(w.timeout(true), -1);
        let file = tmp.path().join("item");
        fs::write(&file, b"test").unwrap();
        w.ready(false);
        assert_eq!(w.timeout(false), -1);
        thread::sleep(DEBOUNCE);
        assert!(!w.take_due(false));
        assert!(w.take_due(true));
        assert_eq!(w.timeout(true), -1);
        fs::rename(&file, tmp.path().join("other")).unwrap();
        w.ready(false);
        w.request(true);
        assert!(w.take_due(true));
        fs::remove_file(tmp.path().join("other")).unwrap();
        w.ready(false);
        assert!(w.timeout(true) >= 0);
        w.sync(None);
        assert_eq!(w.fd(), -1);
        assert_eq!(w.timeout(true), -1);
    }

    #[test]
    fn switched_scope_never_reuses_old_pending_event() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut w = DirectoryWatch::default();
        w.sync(Some(&observed(a.path())));
        fs::write(a.path().join("old"), b"fixture").unwrap();
        w.ready(false);
        w.sync(Some(&observed(b.path())));
        w.request(true);
        assert!(w.take_due(true));
        fs::write(a.path().join("old"), b"different").unwrap();
        w.ready(false);
        assert_eq!(w.timeout(true), -1);
    }
}
