//! Real, read-only Get Info. The exact listed (Directory, Source) pair is
//! the authority. Metadata is kept raw; display/formatting belongs to UI.
use super::*;
use std::{
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Directory,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timestamp {
    pub seconds: i64,
    pub nanos: u32,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    Allowed,
    Denied,
    Unknown,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EffectiveAccess {
    pub read: Access,
    pub write: Access,
    pub execute: Access,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileInfo {
    /// Actual observed path. Do not use its lossy display as an operation target.
    pub path: PathBuf,
    pub name: OsString,
    pub kind: Kind,
    /// Files: logical length. Directories: inode's own st_size, NOT tree size.
    pub byte_size: u64,
    /// Linux st_blocks units are 512 bytes. Not a unique/deduplicated size.
    pub allocated_bytes: Option<u64>,
    /// Permission and set-ID/sticky bits, not type bits.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub device: u64,
    pub inode: u64,
    pub hard_links: u64,
    pub accessed: Option<Timestamp>,
    pub modified: Option<Timestamp>,
    pub changed: Option<Timestamp>,
    pub created: Option<Timestamp>,
    /// Actual kernel access of effective credentials at observation time.
    /// This is not authorization to mutate through Files' own policy.
    pub access: EffectiveAccess,
    pub filesystem_read_only: Option<bool>,
}

impl FileInfo {
    pub fn permission_string(&self) -> String {
        let mut s = String::with_capacity(10);
        s.push(if self.kind == Kind::Directory { 'd' } else { '-' });
        for (shift, special) in [(6, 0o4000), (3, 0o2000), (0, 0o1000)] {
            let bits = (self.mode >> shift) & 7;
            s.push(if bits & 4 != 0 { 'r' } else { '-' });
            s.push(if bits & 2 != 0 { 'w' } else { '-' });
            s.push(match (bits & 1 != 0, self.mode & special != 0, shift == 0) {
                (true, true, true) => 't',
                (false, true, true) => 'T',
                (true, true, false) => 's',
                (false, true, false) => 'S',
                (true, false, _) => 'x',
                (false, false, _) => '-',
            });
        }
        s
    }
}

fn timestamp(seconds: i64, nanos: i64) -> Option<Timestamp> {
    (0..1_000_000_000).contains(&nanos).then(|| Timestamp {
        seconds,
        nanos: nanos as u32,
    })
}

fn system_timestamp(value: SystemTime) -> Option<Timestamp> {
    use std::time::UNIX_EPOCH;
    match value.duration_since(UNIX_EPOCH) {
        Ok(d) => Some(Timestamp {
            seconds: i64::try_from(d.as_secs()).ok()?,
            nanos: d.subsec_nanos(),
        }),
        Err(e) => {
            let d = e.duration();
            let seconds = i64::try_from(d.as_secs()).ok()?.checked_neg()?;
            if d.subsec_nanos() == 0 {
                Some(Timestamp { seconds, nanos: 0 })
            } else {
                Some(Timestamp {
                    seconds: seconds.checked_sub(1)?,
                    nanos: 1_000_000_000 - d.subsec_nanos(),
                })
            }
        }
    }
}

/// Linux effective-access check on the pinned inode: includes DAC, ACLs and
/// read-only filesystem checks. Unsupported kernels yield Unknown, not an
/// inferred permission from owner bits.
fn effective(fd: &File, mode: libc::c_int) -> Access {
    let result = unsafe {
        libc::syscall(
            libc::SYS_faccessat2,
            fd.as_raw_fd(),
            c"".as_ptr(),
            mode,
            libc::AT_EMPTY_PATH | libc::AT_EACCESS,
        )
    };
    if result == 0 {
        Access::Allowed
    } else {
        match io::Error::last_os_error().raw_os_error() {
            Some(libc::EACCES | libc::EROFS) => Access::Denied,
            _ => Access::Unknown,
        }
    }
}

fn readonly(fd: &File) -> Option<bool> {
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::fstatvfs(fd.as_raw_fd(), value.as_mut_ptr()) } == 0 {
        Some(unsafe { value.assume_init() }.f_flag & libc::ST_RDONLY as libc::c_ulong != 0)
    } else {
        None
    }
}

/// A single raw component under an already observed descriptor. Refuse
/// traversal, nonregular files, symlinks (including the last component), and
/// mount transitions; never substitute a weaker syscall on failure.
fn confined(parent: &File, name: &OsStr) -> Result<File, Outcome> {
    let name = component(name)?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_BENEATH
        | libc::RESOLVE_NO_SYMLINKS
        | libc::RESOLVE_NO_MAGICLINKS
        | libc::RESOLVE_NO_XDEV;
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            parent.as_raw_fd(),
            name.as_ptr(),
            &how,
            std::mem::size_of::<libc::open_how>(),
        )
    };
    if fd < 0 {
        return Err(match io::Error::last_os_error().raw_os_error() {
            Some(libc::ENOENT) => Outcome::SourceChanged,
            Some(libc::EXDEV) => Outcome::CrossDevice,
            Some(libc::ENOSYS | libc::EINVAL) => Outcome::Unsupported,
            _ => status(&io::Error::last_os_error()),
        });
    }
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}
fn observed(directory: &Directory, source: &Source) -> Result<(File, Metadata, u64), Outcome> {
    if source.parent != directory.identity {
        return Err(Outcome::SourceChanged);
    }
    let parent = directory.verified_fd()?;
    let mount = crate::storage::mount_id(&parent, libc::STATX_MNT_ID_UNIQUE)
        .map_err(|_| Outcome::Unsupported)?;
    let pinned = confined(&parent, source.key())?;
    let meta = pinned.metadata().map_err(|e| status(&e))?;
    if FileStamp::regular_or_folder(&meta)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    Ok((pinned, meta, mount))
}

pub fn inspect(directory: &Directory, source: &Source) -> Result<FileInfo, Outcome> {
    let (pinned, meta, mount) = observed(directory, source)?;
    let path = directory.clipboard_path(source).ok_or(Outcome::SourceChanged)?;
    let info = FileInfo {
        path,
        name: source.key().to_os_string(),
        kind: if meta.is_dir() { Kind::Directory } else { Kind::File },
        byte_size: meta.len(),
        allocated_bytes: meta.blocks().checked_mul(512),
        mode: meta.permissions().mode() & 0o7777,
        uid: meta.uid(),
        gid: meta.gid(),
        device: meta.dev(),
        inode: meta.ino(),
        hard_links: meta.nlink(),
        accessed: timestamp(meta.atime(), meta.atime_nsec()),
        modified: timestamp(meta.mtime(), meta.mtime_nsec()),
        changed: timestamp(meta.ctime(), meta.ctime_nsec()),
        created: meta.created().ok().and_then(system_timestamp),
        access: EffectiveAccess {
            read: effective(&pinned, libc::R_OK),
            write: effective(&pinned, libc::W_OK),
            execute: effective(&pinned, libc::X_OK),
        },
        filesystem_read_only: readonly(&pinned),
    };
    if observed(directory, source)?.2 != mount {
        return Err(Outcome::DirectoryChanged);
    }
    Ok(info)
}

const MAX_ENTRIES: usize = 8192;
const MAX_DEPTH: usize = 24;
const MAX_TIME: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Incomplete {
    Cancelled,
    Budget,
    UnsupportedEntry,
    Changed,
    Unreadable,
    Overflow,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DirectoryTotal {
    /// Sum of logical regular-file lengths, including separate hard-link names.
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    /// None only if every supported descendant was traversed within budget.
    pub incomplete: Option<Incomplete>,
}
impl DirectoryTotal {
    pub fn complete(&self) -> bool { self.incomplete.is_none() }
}

struct Walk<'a> {
    total: DirectoryTotal,
    count: usize,
    deadline: Instant,
    cancelled: &'a AtomicBool,
}
impl Walk<'_> {
    fn interrupted(&self, depth: usize) -> Option<Incomplete> {
        if self.cancelled.load(Ordering::Acquire) {
            Some(Incomplete::Cancelled)
        } else if self.count >= MAX_ENTRIES || depth > MAX_DEPTH || Instant::now() >= self.deadline {
            Some(Incomplete::Budget)
        } else {
            None
        }
    }
    fn visit(&mut self, fd: &File, depth: usize) -> Result<(), Incomplete> {
        if let Some(reason) = self.interrupted(depth) { return Err(reason); }
        self.count += 1;
        let before = fd.metadata().map_err(|_| Incomplete::Unreadable)?;
        let before_stamp = FileStamp::regular_or_folder(&before).map_err(|_| Incomplete::UnsupportedEntry)?;
        if before.is_file() {
            self.total.files = self.total.files.checked_add(1).ok_or(Incomplete::Overflow)?;
            self.total.bytes = self.total.bytes.checked_add(before.len()).ok_or(Incomplete::Overflow)?;
        } else {
            // Do not count the inspected directory itself.
            if depth != 0 {
                self.total.folders = self.total.folders.checked_add(1).ok_or(Incomplete::Overflow)?;
            }
            // This is an already pinned O_PATH directory, not a mutable user path.
            let mut list = std::fs::read_dir(format!("/proc/self/fd/{}", fd.as_raw_fd()))
                .map_err(|_| Incomplete::Unreadable)?;
            loop {
                if let Some(reason) = self.interrupted(depth) { return Err(reason); }
                let Some(entry) = list.next() else { break; };
                let entry = entry.map_err(|_| Incomplete::Unreadable)?;
                // Internal transaction/recovery artifacts are not user data.
                // Mark incomplete rather than pretending they do not exist.
                let name = entry.file_name();
                if name.as_bytes().starts_with(b".veyra-") {
                    self.count += 1;
                    self.total.incomplete.get_or_insert(Incomplete::UnsupportedEntry);
                    continue;
                }
                let child = match confined(fd, &name) {
                    Ok(child) => child,
                    Err(o) => {
                        self.count += 1;
                        let reason = match o {
                            Outcome::SourceChanged | Outcome::DirectoryChanged => Incomplete::Changed,
                            Outcome::Refused | Outcome::CrossDevice | Outcome::Unsupported => Incomplete::UnsupportedEntry,
                            _ => Incomplete::Unreadable,
                        };
                        self.total.incomplete.get_or_insert(reason);
                        continue;
                    }
                };
                match self.visit(&child, depth + 1) {
                    Ok(()) => (),
                    Err(reason @ (Incomplete::Budget | Incomplete::Cancelled | Incomplete::Overflow)) => return Err(reason),
                    Err(reason) => { self.total.incomplete.get_or_insert(reason); },
                }
            }
        }
        let after = fd.metadata().map_err(|_| Incomplete::Changed)?;
        if FileStamp::regular_or_folder(&after).ok() != Some(before_stamp) {
            return Err(Incomplete::Changed);
        }
        Ok(())
    }
}

/// Optional tree total for an explicit user request; call from a background
/// thread (Worker), never from painting. A partial count is labelled as such.
/// No recursive contents are opened/read, only pinned metadata.
fn directory_total(directory: &Directory, source: &Source, cancelled: &AtomicBool) -> Result<DirectoryTotal, Outcome> {
    if !source.can_copy_folder() { return Err(Outcome::Refused); }
    let (pinned, _, mount) = observed(directory, source)?;
    let mut walk = Walk {
        total: DirectoryTotal::default(), count: 0,
        deadline: Instant::now() + MAX_TIME, cancelled,
    };
    if let Err(reason) = walk.visit(&pinned, 0) {
        walk.total.incomplete = Some(reason);
    }
    if observed(directory, source).ok().map(|v| v.2) != Some(mount) {
        walk.total.incomplete = Some(Incomplete::Changed);
    }
    Ok(walk.total)
}

#[derive(Debug)]
pub struct Reply {
    pub token: u64,
    pub info: Result<FileInfo, Outcome>,
    pub directory_total: Option<Result<DirectoryTotal, Outcome>>,
}
struct Request {
    token: u64,
    directory: Directory,
    source: Source,
    total: bool,
}

/// One pending observation per worker; wake fd is pollable by Files. All IO,
/// including the optional bounded directory traversal, lives on the worker.
pub struct Worker {
    door: UnixStream,
    requests: mpsc::SyncSender<Request>,
    results: mpsc::Receiver<Reply>,
    busy: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}
impl Worker {
    pub fn start() -> io::Result<Self> {
        let (door, mut bell) = UnixStream::pair()?;
        door.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let (send, receive) = mpsc::sync_channel::<Request>(1);
        let (reply, results) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let background = cancel.clone();
        thread::Builder::new().name("veyra-file-info".into()).spawn(move || {
            while let Ok(request) = receive.recv() {
                let info = inspect(&request.directory, &request.source);
                let total = if request.total && info.is_ok() && request.source.can_copy_folder() {
                    Some(directory_total(&request.directory, &request.source, &background))
                } else { None };
                if reply.send(Reply { token: request.token, info, directory_total: total }).is_err() {
                    break;
                }
                let _ = bell.write(&[1]);
            }
        })?;
        Ok(Self { door, requests: send, results, busy: Arc::new(AtomicBool::new(false)), cancel })
    }
    pub fn fd(&self) -> i32 { self.door.as_raw_fd() }
    pub fn request(&self, token: u64, directory: Directory, source: Source, total: bool) -> bool {
        if self.busy.swap(true, Ordering::AcqRel) { return false; }
        self.cancel.store(false, Ordering::Release);
        if self.requests.try_send(Request { token, directory, source, total }).is_err() {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        true
    }
    pub fn cancel(&self) { self.cancel.store(true, Ordering::Release); }
    pub fn pending(&self) -> bool { self.busy.load(Ordering::Acquire) }
    pub fn take(&mut self) -> Option<Reply> {
        let mut buf = [0u8; 16];
        while self.door.read(&mut buf).is_ok_and(|n| n > 0) {}
        let result = self.results.try_recv().ok();
        if result.is_some() { self.busy.store(false, Ordering::Release); }
        result
    }
}
impl Drop for Worker {
    fn drop(&mut self) { self.cancel(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::symlink;

    fn fixture_source(root: &Path, name: &OsStr) -> (Directory, Source) {
        let directory = Directory::inspect(root.to_path_buf(), vec![]).unwrap();
        let meta = std::fs::symlink_metadata(root.join(name)).unwrap();
        let source = Source::in_directory(&directory, name.to_owned(), &meta).unwrap();
        (directory, source)
    }
    #[test]
    fn actual_metadata_preserves_raw_name_and_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let name = OsString::from_vec(b"data\xff.txt".to_vec());
        let path = tmp.path().join(&name);
        std::fs::write(&path, b"source bytes").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let (dir, src) = fixture_source(tmp.path(), &name);
        let info = inspect(&dir, &src).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(info.name, name);
        assert_eq!(info.path, path);
        assert_eq!(info.byte_size, 12);
        assert_eq!(info.allocated_bytes, meta.blocks().checked_mul(512));
        assert_eq!(info.kind, Kind::File);
        assert_eq!(info.mode, 0o640);
        assert_eq!(info.permission_string(), "-rw-r-----");
        assert_eq!((info.uid, info.gid, info.inode), (meta.uid(), meta.gid(), meta.ino()));
        assert_eq!(info.modified, timestamp(meta.mtime(), meta.mtime_nsec()));
        assert_eq!(info.changed, timestamp(meta.ctime(), meta.ctime_nsec()));
        assert_eq!(info.access.read, Access::Allowed);
        assert_eq!(info.access.execute, Access::Denied);
        assert_eq!(info.filesystem_read_only, Some(false));
    }
    #[test]
    fn stale_source_and_symlink_not_observed() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("target"), b"outside").unwrap();
        std::fs::write(tmp.path().join("entry"), b"original").unwrap();
        let (dir, src) = fixture_source(tmp.path(), OsStr::new("entry"));
        std::fs::rename(tmp.path().join("entry"), tmp.path().join("original")).unwrap();
        symlink(tmp.path().join("target"), tmp.path().join("entry")).unwrap();
        assert!(inspect(&dir, &src).is_err());
        assert_eq!(std::fs::read(tmp.path().join("target")).unwrap(), b"outside");
    }
    #[test]
    fn directory_total_exact_or_explicit_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path().join("tree");
        std::fs::create_dir_all(tree.join("nested")).unwrap();
        std::fs::write(tree.join("a"), b"123").unwrap();
        std::fs::write(tree.join("nested/b"), b"4567").unwrap();
        let (dir, src) = fixture_source(tmp.path(), OsStr::new("tree"));
        let cancel = AtomicBool::new(false);
        let total = directory_total(&dir, &src, &cancel).unwrap();
        assert_eq!((total.bytes, total.files, total.folders), (7, 2, 1));
        assert!(total.complete());
        cancel.store(true, Ordering::Release);
        assert_eq!(directory_total(&dir, &src, &cancel).unwrap().incomplete, Some(Incomplete::Cancelled));
        cancel.store(false, Ordering::Release);
        symlink("/etc/passwd", tree.join("link")).unwrap();
        let (_, src) = fixture_source(tmp.path(), OsStr::new("tree"));
        let partial = directory_total(&dir, &src, &cancel).unwrap();
        assert!(!partial.complete());
        assert_eq!(partial.incomplete, Some(Incomplete::UnsupportedEntry));
        assert!(partial.bytes <= 7);
    }
    #[test]
    fn worker_token_and_busy_protocol() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("file"), b"hello").unwrap();
        let (dir, src) = fixture_source(tmp.path(), OsStr::new("file"));
        let mut worker = Worker::start().unwrap();
        assert!(worker.request(91, dir.clone(), src.clone(), false));
        assert!(!worker.request(92, dir, src, false));
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(reply) = worker.take() {
                assert_eq!(reply.token, 91);
                assert_eq!(reply.info.unwrap().byte_size, 5);
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
    }
}
