//! Read-only home Trash occupancy. The Dock never creates or empties the
//! trash and never opens a payload. Its watcher follows directory events,
//! including missing-directory creation and atomic directory replacement.
use std::{
    collections::BTreeMap,
    ffi::{CString, OsString},
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, PathBuf},
};
use veyra_shell::TrashAvailability;

const WATCH_MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_ATTRIB
    | libc::IN_ONLYDIR;

pub(crate) struct Monitor {
    fd: File,
    path: PathBuf,
    watches: BTreeMap<i32, Option<OsString>>,
    state: TrashAvailability,
}

fn dir_at(parent: &File, name: &std::ffi::OsStr) -> io::Result<File> {
    let name=CString::new(name.as_bytes())?;
    // SAFETY: path is a single validated component, parent descriptor live.
    let fd=unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(),
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: newly returned owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

impl Monitor {
    pub(crate) fn from_env() -> io::Result<Self> {
        let home=std::env::var_os("HOME").map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("missing absolute HOME"))?;
        let data=std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        Self::new(data.join("Trash").join("files"))
    }

    fn new(path: PathBuf) -> io::Result<Self> {
        // SAFETY: inotify returns one new descriptor on success.
        let raw=unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if raw < 0 { return Err(io::Error::last_os_error()); }
        let fd=unsafe { File::from_raw_fd(raw) };
        let mut monitor=Self { fd, path, watches:BTreeMap::new(),
            state: TrashAvailability::Unknown };
        monitor.rebuild();
        Ok(monitor)
    }

    pub(crate) fn fd(&self) -> BorrowedFd<'_> { self.fd.as_fd() }
    pub(crate) fn state(&self) -> TrashAvailability { self.state }

    fn watch(&self, dir:&File) -> io::Result<i32> {
        // Inotify must refer to the exact pinned open directory, not a late
        // pathname resolution. No symlink was followed when opening it.
        let path=CString::new(format!("/proc/self/fd/{}",dir.as_raw_fd()))?;
        let wd=unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(),path.as_ptr(),WATCH_MASK) };
        if wd < 0 { Err(io::Error::last_os_error()) } else { Ok(wd) }
    }

    fn inspect(&self, watches:&mut BTreeMap<i32,Option<OsString>>) -> io::Result<TrashAvailability> {
        let mut parts=Vec::new();
        if !self.path.is_absolute() { return Err(io::Error::other("nonabsolute Trash")); }
        for component in self.path.components() {
            match component {
                Component::RootDir => (),
                Component::Normal(n) => parts.push(n),
                _ => return Err(io::Error::other("unsafe Trash component")),
            }
        }
        if parts.len()<2 || parts.len()>64 { return Err(io::Error::other("invalid Trash depth")); }
        let mut dir=File::open("/")?;
        for (index, name) in parts.iter().enumerate() {
            // Observe only the specific next component; unrelated changes
            // to an ancestor are ignored and do not trigger a rescan.
            watches.insert(self.watch(&dir)?,Some((*name).to_os_string()));
            match dir_at(&dir,name) {
                Ok(next) => {
                    if index+2>=parts.len() {
                        let meta=next.metadata()?;
                        if meta.uid()!=unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
                            return Err(io::Error::other("untrusted Trash directory"));
                        }
                    }
                    dir=next;
                },
                Err(err) if err.kind()==io::ErrorKind::NotFound => return Ok(TrashAvailability::Empty),
                Err(err) => return Err(err),
            }
        }
        watches.insert(self.watch(&dir)?,None);
        // Do not enumerate/retain filenames or read metadata of payloads.
        // One successful directory entry means the bin is nonempty.
        Ok(match fs::read_dir(format!("/proc/self/fd/{}",dir.as_raw_fd()))?.next().transpose()? {
            Some(_) => TrashAvailability::Full,
            None => TrashAvailability::Empty,
        })
    }

    fn rebuild(&mut self) {
        let mut watches=BTreeMap::new();
        self.state=self.inspect(&mut watches).unwrap_or(TrashAvailability::Unknown);
        for &old in self.watches.keys() {
            if !watches.contains_key(&old) {
                // An old deleted wd can already be retired. IN_IGNORED
                // from explicit removal does not trigger another rebuild.
                unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(),old); }
            }
        }
        self.watches=watches;
    }

    fn pertinent(&self, event:&libc::inotify_event, name:&[u8]) -> bool {
        if event.mask & libc::IN_Q_OVERFLOW != 0 { return true; }
        let Some(component)=self.watches.get(&event.wd) else { return false; };
        if event.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT) != 0 {
            return true;
        }
        if event.mask & libc::IN_IGNORED != 0 { return false; }
        if event.mask & libc::IN_ATTRIB != 0 && name.is_empty() { return true; }
        component.as_ref().is_none_or(|component| {
            let end=name.iter().position(|b| *b==0).unwrap_or(name.len());
            &name[..end]==component.as_bytes()
        })
    }

    /// Called only on a readable inotify descriptor. Coalesce the entire
    /// burst and emit a value only if real occupancy changes.
    pub(crate) fn drain(&mut self) -> io::Result<Option<TrashAvailability>> {
        let before=self.state;
        let mut changed=false;
        let mut buffer=[0u8;16384];
        for _ in 0..32 {
            match self.fd.read(&mut buffer) {
                Ok(0) => return Err(io::Error::other("Trash watch closed")),
                Ok(n) => {
                    let head=std::mem::size_of::<libc::inotify_event>();
                    let mut i=0;
                    while i+head<=n {
                        // SAFETY: header within bytes read, kernel record may
                        // be unaligned in the ordinary byte buffer.
                        let event=unsafe { buffer.as_ptr().add(i).cast::<libc::inotify_event>().read_unaligned() };
                        let end=i+head+event.len as usize;
                        if end>n { changed=true; break; }
                        changed |= self.pertinent(&event,&buffer[i+head..end]);
                        i=end;
                    }
                }
                Err(err) if err.kind()==io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind()==io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        if changed { self.rebuild(); }
        Ok((before!=self.state).then_some(self.state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn missing_created_full_restored_and_replaced_without_polling() -> io::Result<()> {
        let fixture=tempfile::tempdir()?;
        let path=fixture.path().join("data/Trash/files");
        let mut watch=Monitor::new(path.clone())?;
        assert_eq!(watch.state(),TrashAvailability::Empty);
        assert!(!path.exists());
        fs::create_dir_all(&path)?;
        fs::write(path.join("disposable"),b"a")?;
        assert_eq!(watch.drain()?,Some(TrashAvailability::Full));
        fs::write(fixture.path().join("unrelated"),b"unrelated")?;
        assert_eq!(watch.drain()?,None);
        fs::remove_file(path.join("disposable"))?;
        assert_eq!(watch.drain()?,Some(TrashAvailability::Empty));
        fs::rename(&path, path.with_file_name("retired"))?;
        fs::create_dir(&path)?;
        fs::write(path.join("second"),b"b")?;
        assert_eq!(watch.drain()?,Some(TrashAvailability::Full));
        fs::remove_file(path.join("second"))?;
        assert_eq!(watch.drain()?,Some(TrashAvailability::Empty));
        fs::remove_dir(&path)?;
        symlink(fixture.path(),&path)?;
        assert_eq!(watch.drain()?,Some(TrashAvailability::Unknown));
        assert!(fixture.path().join("unrelated").exists());
        Ok(())
    }
}
