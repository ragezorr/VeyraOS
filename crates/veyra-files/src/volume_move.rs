//! Recoverable, explicitly requested cross-volume moves.
//!
//! A durable verified publication is always made first. The original is then
//! atomically renamed into a *visible* private directory with a durable
//! human-readable recovery record. Only its exact, reverified inode may be
//! unlinked, and only after another digest check of the published destination.
//! There is no automatic cleanup of a quarantined original on panic or crash.
//! Never replace either the destination or the original pathname on rollback.
use super::*;

#[path = "volume_folder_move.rs"]
mod folder_move;

pub(super) struct MoveItem {
    pub(super) copied: bool,
    pub(super) moved: bool,
    pub(super) failure: Option<Failure>,
    pub(super) recovery: Option<PathBuf>,
}
impl MoveItem {
    fn new() -> Self {
        Self { copied: false, moved: false, failure: None, recovery: None }
    }
}

#[derive(Clone, Copy)]
struct OrdinaryMetadata {
    uid: u32,
    gid: u32,
    mode: u32,
    atime: i64,
    atime_ns: i64,
    mtime: i64,
    mtime_ns: i64,
}
impl OrdinaryMetadata {
    fn inspect(file: &File) -> Result<Self, Outcome> {
        Self::inspect_kind(file, false)
    }
    fn inspect_kind(file: &File, folder: bool) -> Result<Self, Outcome> {
        let meta = file.metadata().map_err(|e| status(&e))?;
        if (if folder { !meta.is_dir() } else { !meta.is_file() || meta.nlink() != 1 })
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o7000 != 0
        {
            return Err(Outcome::Refused);
        }
        // The copy engine deliberately does not copy arbitrary xattrs, ACLs,
        // capability labels, or hard-link graphs. Do not destroy an original
        // containing any of those until support is fully transactional.
        let count = unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) };
        if count > 0 {
            return Err(Outcome::Unsupported);
        }
        if count < 0 {
            let e = io::Error::last_os_error();
            if !matches!(e.raw_os_error(), Some(libc::EOPNOTSUPP)) {
                return Err(status(&e));
            }
        }
        Ok(Self {
            uid: meta.uid(), gid: meta.gid(), mode: meta.mode() & 0o777,
            atime: meta.atime(), atime_ns: meta.atime_nsec(),
            mtime: meta.mtime(), mtime_ns: meta.mtime_nsec(),
        })
    }
    fn matches(&self, file: &File) -> Result<bool, Outcome> {
        let other = Self::inspect(file)?;
        // Reading may update atime on filesystems without O_NOATIME. For the
        // move, preserve the captured atime where the target supports it.
        Ok(other.uid == self.uid && other.gid == self.gid && other.mode == self.mode
            && other.mtime == self.mtime && other.mtime_ns == self.mtime_ns)
    }
    fn preserve(&self, file: &File) -> Result<(), Outcome> {
        self.preserve_kind(file, false)
    }
    fn preserve_kind(&self, file: &File, folder: bool) -> Result<(), Outcome> {
        let meta = file.metadata().map_err(|e| status(&e))?;
        if (if folder { !meta.is_dir() } else { !meta.is_file() || meta.nlink() != 1 }) || meta.uid() != self.uid {
            return Err(Outcome::NeedsVerification);
        }
        if meta.gid() != self.gid {
            // Never try to change owner or elevate privileges.
            if unsafe { libc::fchown(file.as_raw_fd(), u32::MAX, self.gid) } != 0 {
                return Err(Outcome::Unsupported);
            }
        }
        if meta.mode() & 0o7777 != self.mode
            && unsafe { libc::fchmod(file.as_raw_fd(), self.mode) } != 0
        {
            return Err(Outcome::Unsupported);
        }
        let times = [
            libc::timespec { tv_sec: self.atime, tv_nsec: self.atime_ns },
            libc::timespec { tv_sec: self.mtime, tv_nsec: self.mtime_ns },
        ];
        if unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) } != 0 {
            return Err(Outcome::Unsupported);
        }
        let now = file.metadata().map_err(|e| status(&e))?;
        // Refuse destructive completion on a filesystem whose permission or
        // timestamp granularity cannot represent the source metadata.
        if now.uid() != self.uid || now.gid() != self.gid || now.mode() & 0o7777 != self.mode
            || now.mtime() != self.mtime || now.mtime_nsec() != self.mtime_ns
        {
            return Err(Outcome::Unsupported);
        }
        file.sync_all().map_err(|e| status(&e))?;
        Ok(())
    }
}

struct AdvisoryLock<'a>(&'a File);
impl Drop for AdvisoryLock<'_> {
    fn drop(&mut self) {
        // Explicit unlock of this open file description. Merely closing it
        // could leave a transient inherited descriptor locked until exec.
        unsafe { libc::flock(self.0.as_raw_fd(),libc::LOCK_UN); }
    }
}
fn lock_file(fd: &File) -> Result<AdvisoryLock<'_>, Outcome> {
    // Advisory only: cooperating applications cannot modify during commit.
    // Linux has no cross-filesystem transaction against arbitrary same-UID
    // writers; stamps and SHA-256 are also checked at the deletion boundary.
    // A concurrent process spawn can briefly inherit the same open file
    // description before CLOEXEC takes effect; permit a tiny bounded retry.
    // A genuinely busy cooperating writer still fails closed in the worker.
    for attempt in 0..5 {
        if unsafe { libc::flock(fd.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(AdvisoryLock(fd));
        }
        let error=io::Error::last_os_error();
        if error.raw_os_error()!=Some(libc::EWOULDBLOCK){return Err(status(&error));}
        if attempt<4 {std::thread::sleep(std::time::Duration::from_millis(5));}
    }
    Err(Outcome::Busy)
}

fn digest_exact(pin: &File, expected: FileStamp, progress: &Progress) -> Result<[u8; 32], Failure> {
    if expected.mode_type != libc::S_IFREG || stamp(pin)? != expected {
        return Err(Outcome::SourceChanged.into());
    }
    // A fresh descriptor means its offset is independent of prior reads.
    let mut reader = read_pin(pin)?;
    if stamp(&reader)? != expected { return Err(Outcome::SourceChanged.into()); }
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut left = expected.len;
    while left > 0 {
        progress.check()?;
        let n = left.min(buf.len() as u64) as usize;
        reader.read_exact(&mut buf[..n]).map_err(|e| {
            if e.kind() == io::ErrorKind::UnexpectedEof { Outcome::SourceChanged }
            else { status(&e) }
        })?;
        hash.update(&buf[..n]);
        left -= n as u64;
    }
    let mut extra = [0u8; 1];
    if reader.read(&mut extra).map_err(|e| status(&e))? != 0
        || stamp(&reader)? != expected || stamp(pin)? != expected
    {
        return Err(Outcome::SourceChanged.into());
    }
    Ok(hash.finalize().into())
}

fn same_after_rename(before: FileStamp, after: FileStamp) -> bool {
    // Rename itself updates ctime; all other observable source content/version
    // fields must stay identical. A fresh content digest is also required.
    before.identity == after.identity && before.mode_type == after.mode_type
        && before.mode == after.mode && before.len == after.len
        && before.mtime == after.mtime && before.mtime_ns == after.mtime_ns
}
fn expected_at(parent: &File, name: &OsStr, expected: FileStamp) -> Result<File, Outcome> {
    let pin = confined(parent, name, libc::O_PATH, 0).map_err(|_| Outcome::SourceChanged)?;
    if stamp(&pin)? != expected { return Err(Outcome::SourceChanged); }
    Ok(pin)
}

fn check_directory_access(dir: &File) -> Result<(), Outcome> {
    // Test effective-UID write/search permissions on the actual pinned
    // directory, never create a probe in somebody else's location.
    let rc = unsafe { libc::syscall(libc::SYS_faccessat2, dir.as_raw_fd(),
        c"".as_ptr(), libc::W_OK | libc::X_OK, libc::AT_EMPTY_PATH | libc::AT_EACCESS) };
    if rc != 0 { return Err(status(&io::Error::last_os_error())); }
    Ok(())
}

pub(super) fn preflight(from: &Endpoint, to: &Endpoint, sources: &[Source],
                         p: &Progress) -> Result<(), Failure> {
    p.check()?;
    let source_parent = from.pin(true)?;
    check_directory_access(&source_parent)?;
    check_directory_access(&to.pin(true)?)?;
    for source in sources {
        p.check()?;
        if !source.can_drag() || source.parent != from.directory.identity {
            return Err(Outcome::Refused.into());
        }
        let pin = expected_at(&source_parent, source.key(), source.stamp)?;
        if source.can_copy_folder() {
            if source.key().as_bytes().starts_with(b"Veyra Move Recovery-"){return Err(Outcome::Refused.into());}
            folder_move::preflight(from,to,&pin,p)?;
        } else {
            let file = read_pin(&pin)?;
            OrdinaryMetadata::inspect(&file)?;
            let _lock=lock_file(&file)?;
        }
    }
    Ok(())
}

fn fresh_name() -> Result<OsString, Outcome> {
    let mut random = [0u8; 16];
    if unsafe { libc::getrandom(random.as_mut_ptr().cast(), random.len(), 0) }
        != random.len() as isize {
        return Err(Outcome::Failed);
    }
    Ok(format!("Veyra Move Recovery-{:032x}", u128::from_ne_bytes(random)).into())
}
fn private_directory(fd: &File) -> Result<Identity, Outcome> {
    let meta = fd.metadata().map_err(|e| status(&e))?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o7777 != 0o700
    {
        // FAT or another destination may not honor private directory modes.
        // Do not put a deletable original into a publicly writable directory.
        return Err(Outcome::Unsupported);
    }
    Ok(Identity::of(&meta))
}
fn identity_at(parent: &File, name: &OsStr, expected: Identity,
               is_folder: bool) -> Result<File, Outcome> {
    let pin = confined(parent, name, libc::O_PATH, 0)?;
    let meta = pin.metadata().map_err(|e| status(&e))?;
    if Identity::of(&meta) != expected
        || if is_folder { !meta.is_dir() } else { !meta.is_file() }
    {
        return Err(Outcome::DirectoryChanged);
    }
    Ok(pin)
}
fn unlink_exact(parent: &File, name: &OsStr, expected: Identity,
                folder: bool) -> Result<(), Outcome> {
    let _held = identity_at(parent, name, expected, folder)?;
    let name = component(name)?;
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(),
        if folder { libc::AT_REMOVEDIR } else { 0 }) } != 0
    {
        return Err(status(&io::Error::last_os_error()));
    }
    Ok(())
}

const ORIGINAL: &str = "original";
const JOURNAL: &str = "RECOVERY.txt";
struct Recovery {
    // These File handles keep the observed directories pinned.
    parent: File,
    dir: File,
    name: OsString,
    id: Identity,
    original: Option<File>,
    original_id: Option<Identity>,
    journal_id: Option<Identity>,
    journal_stamp: Option<FileStamp>,
    path: PathBuf,
}
impl Recovery {
    fn create(from: &Endpoint, to: &Endpoint, source: &Source, destination:&OsStr,
              digest: [u8;32]) -> Result<Self, (Failure, Option<PathBuf>)> {
        let parent = from.pin(true).map_err(|e| (e.into(), None))?;
        for _ in 0..12 {
            let name = fresh_name().map_err(|e| (e.into(), None))?;
            match mkdir_at(&parent, &name) {
                Err(Outcome::AlreadyExists) => continue,
                Err(e) => return Err((e.into(), None)),
                Ok(()) => {},
            }
            let path = from.path().join(&name);
            let dir = match confined(&parent, &name, libc::O_PATH | libc::O_DIRECTORY, 0) {
                Ok(fd) => fd,
                Err(e) => return Err((e.into(), Some(path))),
            };
            let id = match dir.metadata() {
                Ok(m) => Identity::of(&m),
                Err(e) => return Err((status(&e).into(), Some(path))),
            };
            let mut recovery = Self {
                parent, dir, name, id, original: None, original_id: None,
                journal_id: None, journal_stamp: None, path
            };
            let initialized = recovery.initialize(from, to, source, destination, digest);
            match initialized {
                Ok(()) => return Ok(recovery),
                Err(e) => {
                    let leftover = if recovery.cleanup_empty() { None } else { Some(recovery.path.clone()) };
                    return Err((e, leftover));
                }
            }
        }
        Err((Outcome::NameExhausted.into(), None))
    }
    fn initialize(&mut self, from: &Endpoint, to: &Endpoint, source: &Source, destination:&OsStr,
                  digest: [u8;32]) -> Result<(), Failure> {
        if private_directory(&self.dir)? != self.id { return Err(Outcome::DirectoryChanged.into()); }
        mkdir_at(&self.dir, OsStr::new(ORIGINAL))?;
        let original = confined(&self.dir, OsStr::new(ORIGINAL), libc::O_PATH | libc::O_DIRECTORY, 0)?;
        self.original_id = Some(Identity::of(&original.metadata().map_err(|e| status(&e))?));
        self.original = Some(original);
        let original = self.original()?;
        if private_directory(original)? != self.original_id.ok_or(Outcome::Failed)? {
            return Err(Outcome::DirectoryChanged.into());
        }
        let mut journal = confined(&self.dir, OsStr::new(JOURNAL),
            libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600)?;
        self.journal_id = Some(Identity::of(&journal.metadata().map_err(|e| status(&e))?));
        use std::fmt::Write as _;
        let mut hexname = String::new();
        for byte in source.key().as_bytes() { let _ = write!(hexname, "{byte:02x}"); }
        let mut hexdestination = String::new();
        for byte in destination.as_bytes() { let _ = write!(hexdestination, "{byte:02x}"); }
        let mut hexhash = String::new();
        for byte in digest { let _ = write!(hexhash, "{byte:02x}"); }
        // Debug escaping protects newlines, control characters, and raw names.
        // The exact raw filename is also retained physically in original/.
        let record = format!(
            "VEYRA-MOVE-RECOVERY-1\n\n\
            Восстановление прерванного переноса Veyra / Interrupted move recovery.\n\
            Не удаляйте original, пока не проверите обе копии.\n\
            После сбоя во время удаления original может содержать часть папки.\n\
            Сравните с полной опубликованной копией и восстановите необходимые\n\
            элементы без замены существующих имён.\n\
            Keep original until both locations are verified. During folder cleanup\n\
            the quarantined tree may be partial; verify the full published copy.\n\
            Restore needed data without replacing existing names.\n\
            If original is empty, the move may have finished or never isolated the source.\n\n\
            Source directory: {:?}\n\
            Destination directory: {:?}\n\
            Original filename (hex bytes): {}\n\
            Destination filename (hex bytes): {}\n\
            Destination filename: {:?}\n\
            SHA-256 of the verified published copy (tree manifest for folders): {}\n\
            Source device/inode: {:?}\n\
            Source size: {}\n",
            from.path(), to.path(), hexname, hexdestination, destination, hexhash, source.stamp.identity, source.stamp.len);
        journal.write_all(record.as_bytes()).map_err(write_failure)?;
        journal.sync_all().map_err(write_failure)?;
        self.journal_stamp = Some(stamp(&journal)?);
        // Ensure the recovery record and both directory names exist durably
        // before there is ever a payload in original/.
        sync_dir(self.original()?)?;
        sync_dir(&self.dir)?;
        sync_dir(&self.parent)?;
        self.verified()?;
        Ok(())
    }
    fn original(&self) -> Result<&File, Outcome> { self.original.as_ref().ok_or(Outcome::Failed) }
    fn verified(&self) -> Result<(), Outcome> {
        let root = identity_at(&self.parent, &self.name, self.id, true)?;
        if private_directory(&root)? != self.id { return Err(Outcome::DirectoryChanged); }
        let id = self.original_id.ok_or(Outcome::Failed)?;
        let inner = identity_at(&self.dir, OsStr::new(ORIGINAL), id, true)?;
        if private_directory(&inner)? != id { return Err(Outcome::DirectoryChanged); }
        let journal = identity_at(&self.dir, OsStr::new(JOURNAL), self.journal_id.ok_or(Outcome::Failed)?, false)?;
        if stamp(&journal)? != self.journal_stamp.ok_or(Outcome::Failed)? { return Err(Outcome::NeedsVerification); }
        Ok(())
    }
    fn visible_path(&self) -> PathBuf {
        // When a directory was renamed while the operation ran, use the
        // kernel's current path when available. An unplugged volume may only
        // have the last known path; the durable record survives on that volume.
        let parent = std::fs::read_link(format!("/proc/self/fd/{}", self.parent.as_raw_fd())).ok();
        parent.filter(|p| p.is_absolute() && !p.as_os_str().as_bytes().ends_with(b" (deleted)"))
            .map(|p| p.join(&self.name)).unwrap_or_else(|| self.path.clone())
    }
    fn cleanup_empty(&self) -> bool {
        // Crucially: this never removes files inside original/. If a
        // payload or any unknown entry is present, rmdir fails and the
        // journal is kept. No recursive recovery cleanup is automatic.
        if identity_at(&self.parent, &self.name, self.id, true).is_err() { return false; }
        if let Some(id) = self.original_id {
            if unlink_exact(&self.dir, OsStr::new(ORIGINAL), id, true).is_err() { return false; }
        }
        if let Some(id) = self.journal_id {
            // Do not unlink a recovery record edited by someone else.
            let Ok(record) = identity_at(&self.dir, OsStr::new(JOURNAL), id, false) else {return false};
            if stamp(&record).ok() != self.journal_stamp { return false; }
            if unlink_exact(&self.dir, OsStr::new(JOURNAL), id, false).is_err() { return false; }
        }
        if sync_dir(&self.dir).is_err() { return false; }
        unlink_exact(&self.parent, &self.name, self.id, true).is_ok() && sync_dir(&self.parent).is_ok()
    }
    fn restore_expected(&self, from: &Endpoint, source: &Source) -> Result<(), Outcome> {
        self.verified()?;
        let dir = self.original()?;
        let expected = source.stamp.identity;
        let _payload = identity_at(dir, source.key(), expected, source.can_copy_folder())?;
        let parent = from.pin(true)?;
        // Never replace a new occupant, including a replacement symlink.
        let name = component(source.key())?;
        rename_no_replace_between(dir, &name, &parent, &name)?;
        let _restored = identity_at(&parent, source.key(), expected, source.can_copy_folder())?;
        sync_dir(dir)?;
        sync_dir(&parent)?;
        Ok(())
    }
}

pub(super) fn move_one(from: &Endpoint, source: &Source, to: &Endpoint, p: &Progress) -> MoveItem {
    move_one_named(from,source,to,source.key(),p)
}
pub(super) fn move_one_named(from:&Endpoint,source:&Source,to:&Endpoint,destination:&OsStr,p:&Progress)->MoveItem{
    if source.can_copy_folder() {folder_move::move_folder_named(from,source,to,destination,p,||{},||{},||{})}
    else {move_one_named_with_hooks(from,source,to,destination,p,||{},||{})}
}
fn move_one_with_hooks(from: &Endpoint, source: &Source, to: &Endpoint, p: &Progress,
                       after_copy: impl FnOnce(), after_quarantine: impl FnOnce()) -> MoveItem {
    move_one_named_with_hooks(from,source,to,source.key(),p,after_copy,after_quarantine)
}
fn move_one_named_with_hooks(from:&Endpoint,source:&Source,to:&Endpoint,destination:&OsStr,p:&Progress,
    after_copy:impl FnOnce(),after_quarantine:impl FnOnce())->MoveItem {
    let mut item = MoveItem::new();
    if let Err(e) = move_inner(from, source, to, destination, p, &mut item, after_copy, after_quarantine) {
        item.failure = Some(e);
    }
    item
}
fn move_inner(from: &Endpoint, source: &Source, to: &Endpoint, destination:&OsStr,p: &Progress, item: &mut MoveItem,
              after_copy: impl FnOnce(), after_quarantine: impl FnOnce()) -> Result<(), Failure> {
    p.check()?;
    if !source.can_copy_file() || !source.can_drag() || source.parent != from.directory.identity
        || from.directory.identity == to.directory.identity {
        return Err(Outcome::Refused.into());
    }
    let initial_parent = from.pin(true)?;
    check_directory_access(&initial_parent)?;
    check_directory_access(&to.pin(true)?)?;
    let source_pin = expected_at(&initial_parent, source.key(), source.stamp)?;
    let source_lock = read_pin(&source_pin)?;
    let metadata = OrdinaryMetadata::inspect(&source_lock)?;
    let _source_guard=lock_file(&source_lock)?;
    let mut receipt = copy_one_receipt(from, source, to, destination, p, || {})?;
    item.copied = true;
    let digest = receipt.digest.ok_or(Outcome::NeedsVerification)?;
    after_copy();
    p.check()?;
    // Before adjusting published metadata, prove the exact source still
    // agrees with the bytes copied and the published destination still exists.
    let current_source = expected_at(&from.pin(true)?, source.key(), source.stamp)?;
    if !metadata.matches(&source_lock)? || digest_exact(&current_source, source.stamp, p)? != digest {
        return Err(Outcome::SourceChanged.into());
    }
    let destination_parent = to.pin(true)?;
    let dest = expected_at(&destination_parent, destination, receipt.published)?;
    let dest_lock = read_pin(&dest)?;
    let _dest_guard=lock_file(&dest_lock)?;
    if digest_exact(&dest, receipt.published, p)? != digest {
        return Err(Outcome::NeedsVerification.into());
    }
    // A normal file move must not discard mode and modification time just
    // because cross-volume copy intentionally creates private-mode files.
    // If representation is incompatible, keep the original and the copy.
    metadata.preserve(&dest_lock)?;
    sync_dir(&destination_parent)?;
    receipt.published = stamp(&dest_lock)?;
    if digest_exact(&dest, receipt.published, p)? != digest {
        return Err(Outcome::NeedsVerification.into());
    }
    p.check()?;
    // The original will be recoverable even if the process dies between the
    // atomic quarantine rename and the final source removal.
    let recovery = match Recovery::create(from, to, source, destination, digest) {
        Ok(r) => r,
        Err((failure, path)) => { item.recovery = path; return Err(failure); }
    };
    // Revalidate after the journal fsync and before changing any source name.
    let quarantine = (|| -> Result<(), Failure> {
        p.check()?;
        recovery.verified()?;
        let parent = from.pin(true)?;
        let _ = expected_at(&parent, source.key(), source.stamp)?;
        if !metadata.matches(&source_lock)? { return Err(Outcome::SourceChanged.into()); }
        let _ = expected_at(&to.pin(true)?, destination, receipt.published)?;
        let name = component(source.key())?;
        p.check()?;
        rename_no_replace_between(&parent, &name, recovery.original()?, &name)?;
        Ok(())
    })();
    if let Err(e) = quarantine {
        if !recovery.cleanup_empty() { item.recovery = Some(recovery.visible_path()); }
        return Err(e);
    }
    item.recovery = Some(recovery.visible_path());
    // No intermediate error after a successful quarantine rename may silently
    // abandon the original. Rollback is no-replace and identity checked.
    let ready = (|| -> Result<FileStamp, Failure> {
        let original = recovery.original()?;
        let saved = confined(original, source.key(), libc::O_PATH, 0)?;
        let saved_stamp = stamp(&saved)?;
        if !same_after_rename(source.stamp, saved_stamp) || stamp(&source_lock)? != saved_stamp
            || !metadata.matches(&source_lock)?
        {
            return Err(Outcome::SourceChanged.into());
        }
        sync_dir(original)?;
        sync_dir(&from.pin(true)?)?;
        // Fault-injection hook after the quarantine and its parent are
        // synchronized; a process abort here leaves a recoverable record.
        after_quarantine();
        if digest_exact(&saved, saved_stamp, p)? != digest {
            return Err(Outcome::SourceChanged.into());
        }
        let dest = expected_at(&to.pin(true)?, destination, receipt.published)?;
        if digest_exact(&dest, receipt.published, p)? != digest {
            return Err(Outcome::NeedsVerification.into());
        }
        // This is the deletion boundary. Re-open all names immediately
        // before it, verify the private owner-only recovery directory,
        // the exact quarantined source stamp, and the exact destination.
        recovery.verified()?;
        let _ = from.pin(true)?;
        let _ = expected_at(&to.pin(true)?, destination, receipt.published)?;
        let _ = expected_at(original, source.key(), saved_stamp)?;
        p.check()?;
        Ok(saved_stamp)
    })();
    let saved_stamp = match ready {
        Ok(stamp) => stamp,
        Err(e) => {
            if recovery.restore_expected(from, source).is_ok() {
                if recovery.cleanup_empty() { item.recovery = None; }
                return Err(e);
            }
            item.recovery = Some(recovery.visible_path());
            return Err(Failure::RecoveryRequired);
        }
    };
    let original = recovery.original()?;
    // The only destructive operation on source data in this module. The
    // quarantined exact inode sits in a directory private to the user.
    let remove = (|| -> Result<(), Failure> {
        // Recheck all version fields, not just inode identity, immediately
        // before deleting the quarantined name. The inode is held open and
        // the recovery directory remains private. No absolute atomicity
        // against arbitrary same-UID writers is possible on Linux.
        recovery.verified()?;
        let held = expected_at(original, source.key(), saved_stamp)?;
        if held.metadata().map_err(|e| status(&e))?.nlink() != 1 { return Err(Outcome::SourceChanged.into()); }
        let _dest = expected_at(&to.pin(true)?, destination, receipt.published)?;
        let key = component(source.key())?;
        p.check()?;
        if unsafe { libc::unlinkat(original.as_raw_fd(), key.as_ptr(), 0) } != 0 {
            return Err(status(&io::Error::last_os_error()).into());
        }
        Ok(())
    })();
    if let Err(e) = remove {
        if recovery.restore_expected(from, source).is_ok() {
            if recovery.cleanup_empty() { item.recovery = None; }
            return Err(e);
        }
        return Err(Failure::RecoveryRequired);
    }
    // Once unlink succeeds the copy is already durable. On uncertain source
    // fsync keep the journal and report only the confirmed copy, not a move.
    sync_dir(original).map_err(|_| Outcome::NeedsVerification)?;
    sync_dir(&from.pin(true).map_err(|_| Outcome::NeedsVerification)?)
        .map_err(|_| Outcome::NeedsVerification)?;
    item.moved = true;
    if recovery.cleanup_empty() { item.recovery = None; }
    else { item.recovery = Some(recovery.visible_path()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn endpoints() -> (tempfile::TempDir, tempfile::TempDir, Endpoint, Endpoint) {
        let from = tempfile::tempdir_in("/tmp").unwrap();
        let to = tempfile::tempdir_in("/dev/shm").unwrap();
        assert_ne!(from.path().metadata().unwrap().dev(), to.path().metadata().unwrap().dev());
        let ep = |dir: &tempfile::TempDir| Endpoint::observe(
            Directory::inspect(dir.path().to_path_buf(), vec![]).unwrap(), None).unwrap();
        let a = ep(&from); let b = ep(&to);
        (from, to, a, b)
    }
    fn source(ep: &Endpoint, name: &OsStr) -> Source {
        Source::in_directory(ep.directory(), name.to_owned(),
            &std::fs::symlink_metadata(ep.path().join(name)).unwrap()).unwrap()
    }
    fn make(ep: &Endpoint, name: &OsStr, bytes: &[u8]) -> Source {
        std::fs::write(ep.path().join(name), bytes).unwrap();
        std::fs::set_permissions(ep.path().join(name), std::fs::Permissions::from_mode(0o640)).unwrap();
        source(ep, name)
    }

    #[test]
    fn real_cross_device_file_move_preserves_bytes_and_metadata() {
        let (a,b,from,to) = endpoints();
        let name = OsStr::new("ordinary.txt");
        let selected = make(&from,name,b"data crossing two filesystems");
        let before = std::fs::metadata(a.path().join(name)).unwrap();
        let p=Progress::default();
        let report=copy_batch(&Clipboard{endpoint:from,sources:vec![selected],cut:true},&to,&p);
        assert!(report.failure.is_none(), "{report:?}");
        assert_eq!((report.copied,report.moved,report.total),(1,1,1));
        assert!(report.moving && report.recovery.is_none());
        assert!(!a.path().join(name).exists());
        assert_eq!(std::fs::read(b.path().join(name)).unwrap(),b"data crossing two filesystems");
        let after=std::fs::metadata(b.path().join(name)).unwrap();
        assert_eq!(before.mode() & 0o7777,after.mode() & 0o7777);
        assert_eq!((before.mtime(),before.mtime_nsec()),(after.mtime(),after.mtime_nsec()));
        assert_eq!(std::fs::read_dir(a.path()).unwrap().count(),0);
    }

    #[test]
    fn real_collision_and_unsafe_mixed_folder_move_preflight_do_not_remove_sources() {
        let (a,b,from,to)=endpoints();
        let selected=make(&from,OsStr::new("a"),b"source");
        std::fs::write(b.path().join("a"),b"other data").unwrap();
        let report=copy_batch(&Clipboard{endpoint:from.clone(),sources:vec![selected.clone()],cut:true},&to,&Progress::default());
        assert_eq!(report.failure,Some(Outcome::AlreadyExists.into()));
        assert_eq!((report.copied,report.moved),(0,0));
        assert_eq!(std::fs::read(a.path().join("a")).unwrap(),b"source");
        assert_eq!(std::fs::read(b.path().join("a")).unwrap(),b"other data");
        std::fs::remove_file(b.path().join("a")).unwrap();
        std::fs::create_dir(a.path().join("folder")).unwrap();
        std::os::unix::fs::symlink("../a",a.path().join("folder/link")).unwrap();
        let folder=source(&from,OsStr::new("folder"));
        let report=copy_batch(&Clipboard{endpoint:from,sources:vec![selected,folder],cut:true},&to,&Progress::default());
        assert!(report.failure.is_some());
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        assert!(a.path().join("a").exists() && a.path().join("folder").exists());
    }

    #[test]
    fn changed_destination_after_copy_keeps_source_and_reports_copy_only() {
        let (_a,b,from,to)=endpoints();
        let selected=make(&from,OsStr::new("a"),b"source");
        let p=Progress::default();
        let report=move_one_with_hooks(&from,&selected,&to,&p,||{
            std::fs::write(b.path().join("a"),b"modified destination").unwrap();
        },||{});
        assert!(report.copied && !report.moved && report.failure.is_some());
        assert_eq!(std::fs::read(from.path().join("a")).unwrap(),b"source");
        assert!(report.recovery.is_none());
    }

    #[test]
    fn cancellation_after_quarantine_restores_original_no_overwrite() {
        let (a,b,from,to)=endpoints();
        let selected=make(&from,OsStr::new("a"),b"source");
        let p=Progress::default();
        let report=move_one_with_hooks(&from,&selected,&to,&p,||{},||{
            assert!(!a.path().join("a").exists());
            p.cancel.store(true,Ordering::Release);
        });
        assert!(report.copied && !report.moved);
        assert_eq!(report.failure,Some(Failure::Cancelled));
        assert!(report.recovery.is_none());
        assert_eq!(std::fs::read(a.path().join("a")).unwrap(),b"source");
        assert_eq!(std::fs::read(b.path().join("a")).unwrap(),b"source");
        assert_eq!(std::fs::read_dir(a.path()).unwrap().count(),1);
    }

    #[test]
    fn occupied_original_name_on_failure_preserves_visible_recovery() {
        let (a,b,from,to)=endpoints();
        let selected=make(&from,OsStr::new("a"),b"source");
        let p=Progress::default();
        let report=move_one_with_hooks(&from,&selected,&to,&p,||{},||{
            assert!(!a.path().join("a").exists());
            std::fs::write(a.path().join("a"),b"new occupant").unwrap();
            std::fs::remove_file(b.path().join("a")).unwrap();
        });
        assert!(report.copied && !report.moved);
        assert_eq!(report.failure,Some(Failure::RecoveryRequired));
        let recovery=report.recovery.expect("visible recovery");
        assert!(recovery.file_name().unwrap().as_bytes().starts_with(b"Veyra Move Recovery-"));
        assert_eq!(std::fs::read(a.path().join("a")).unwrap(),b"new occupant");
        assert_eq!(std::fs::read(recovery.join("original/a")).unwrap(),b"source");
        assert!(std::fs::read_to_string(recovery.join("RECOVERY.txt")).unwrap().contains("VEYRA-MOVE-RECOVERY-1"));
        assert_eq!(std::fs::metadata(&recovery).unwrap().mode()&0o777,0o700);
    }

    #[test]
    fn hardlinks_in_batch_fail_before_publication() {
        let (a,b,from,to)=endpoints();
        let first=make(&from,OsStr::new("first"),b"source");
        let _=make(&from,OsStr::new("linked"),b"other");
        std::fs::hard_link(a.path().join("linked"),a.path().join("alias")).unwrap();
        let linked=source(&from,OsStr::new("linked"));
        let report=copy_batch(&Clipboard{endpoint:from,sources:vec![first,linked],cut:true},&to,&Progress::default());
        assert!(report.failure.is_some());
        assert_eq!((report.copied,report.moved),(0,0));
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        assert!(a.path().join("first").exists() && a.path().join("alias").exists());
    }

    #[test]
    fn cooperatively_locked_source_is_not_moved_or_copied() {
        let (a,b,from,to)=endpoints();
        let selected=make(&from,OsStr::new("locked"),b"busy file");
        let held=std::fs::File::open(a.path().join("locked")).unwrap();
        assert_eq!(unsafe{libc::flock(held.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)},0);
        let report=copy_batch(&Clipboard{endpoint:from,sources:vec![selected],cut:true},&to,&Progress::default());
        assert_eq!(report.failure,Some(Outcome::Busy.into()));
        assert_eq!((report.copied,report.moved),(0,0));
        assert!(a.path().join("locked").exists());
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
    }

    #[test]
    fn extended_metadata_is_not_silently_lost_during_move() {
        let (a,b,from,to)=endpoints();
        let _=make(&from,OsStr::new("annotated"),b"data with metadata");
        let f=std::fs::File::open(a.path().join("annotated")).unwrap();
        let value=b"must survive";
        let rc=unsafe{libc::fsetxattr(f.as_raw_fd(),c"user.veyra_test".as_ptr(),
            value.as_ptr().cast(),value.len(),0)};
        if rc!=0 && io::Error::last_os_error().raw_os_error()==Some(libc::EOPNOTSUPP) {return;}
        assert_eq!(rc,0);
        let selected=source(&from,OsStr::new("annotated"));
        let report=copy_batch(&Clipboard{endpoint:from,sources:vec![selected],cut:true},&to,&Progress::default());
        assert_eq!(report.failure,Some(Outcome::Unsupported.into()));
        assert_eq!((report.copied,report.moved),(0,0));
        assert!(a.path().join("annotated").exists());
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        let mut actual=[0u8;12];
        let n=unsafe{libc::fgetxattr(f.as_raw_fd(),c"user.veyra_test".as_ptr(),
            actual.as_mut_ptr().cast(),actual.len())};
        assert_eq!(n,value.len() as isize);
        assert_eq!(&actual,value);
    }

    #[test]
    fn read_only_source_parent_is_rejected_before_any_copy() {
        if unsafe {libc::geteuid()} == 0 { return; }
        let (a,b,from,to)=endpoints();
        let selected=make(&from,OsStr::new("a"),b"source");
        std::fs::set_permissions(a.path(),std::fs::Permissions::from_mode(0o500)).unwrap();
        let report=copy_batch(&Clipboard{endpoint:from,sources:vec![selected],cut:true},&to,&Progress::default());
        std::fs::set_permissions(a.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(report.failure.is_some());
        assert_eq!((report.copied,report.moved),(0,0));
        assert_eq!(std::fs::read_dir(b.path()).unwrap().count(),0);
        assert_eq!(std::fs::read(a.path().join("a")).unwrap(),b"source");
    }

    #[test]
    fn process_exit_after_synchronized_quarantine_preserves_recovery() {
        // Fresh test process, not fork in the multithreaded harness.
        let (a,b,from,_to)=endpoints();
        let _=make(&from,OsStr::new("a"),b"crash recovery fixture");
        let command = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("file_operations::volume_transfer::volume_move::tests::crash_child")
            .arg("--ignored").arg("--nocapture")
            .env("VEYRA_TEST_MOVE_CRASH_FROM",a.path())
            .env("VEYRA_TEST_MOVE_CRASH_TO",b.path())
            .output().unwrap();
        assert_eq!(command.status.code(),Some(77),
            "{}",String::from_utf8_lossy(&command.stderr));
        assert!(!a.path().join("a").exists());
        assert_eq!(std::fs::read(b.path().join("a")).unwrap(),b"crash recovery fixture");
        let entries:Vec<_>=std::fs::read_dir(a.path()).unwrap().collect::<Result<_,_>>().unwrap();
        assert_eq!(entries.len(),1);
        let recovery=entries[0].path();
        assert!(recovery.file_name().unwrap().as_bytes().starts_with(b"Veyra Move Recovery-"));
        assert_eq!(std::fs::read(recovery.join("original/a")).unwrap(),b"crash recovery fixture");
        assert!(std::fs::read_to_string(recovery.join("RECOVERY.txt")).unwrap().contains("VEYRA-MOVE-RECOVERY-1"));
        // Nothing is automatically purged after restart. The user can restore
        // the exact raw file using the visible original directory.
        std::fs::rename(recovery.join("original/a"),a.path().join("a")).unwrap();
        assert_eq!(std::fs::read(a.path().join("a")).unwrap(),b"crash recovery fixture");
    }

    #[test]
    fn renamed_move_crash_journal_records_exact_destination_and_original_name(){
        let (a,b,from,_to)=endpoints();
        let _=make(&from,OsStr::new("a"),b"crash recovery fixture");
        std::fs::write(b.path().join("a"),b"occupied target").unwrap();
        let command=std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact").arg("file_operations::volume_transfer::volume_move::tests::crash_child")
            .arg("--ignored").arg("--nocapture")
            .env("VEYRA_TEST_MOVE_CRASH_FROM",a.path())
            .env("VEYRA_TEST_MOVE_CRASH_TO",b.path())
            .env("VEYRA_TEST_MOVE_CRASH_ALT","1").output().unwrap();
        assert_eq!(command.status.code(),Some(77),"{}",String::from_utf8_lossy(&command.stderr));
        assert_eq!(std::fs::read(b.path().join("a")).unwrap(),b"occupied target");
        assert_eq!(std::fs::read(b.path().join("a copy")).unwrap(),b"crash recovery fixture");
        assert!(!a.path().join("a").exists());
        let entries:Vec<_>=std::fs::read_dir(a.path()).unwrap().collect::<Result<_,_>>().unwrap();
        assert_eq!(entries.len(),1);
        let recovery=entries[0].path();
        assert_eq!(std::fs::read(recovery.join("original/a")).unwrap(),b"crash recovery fixture");
        let journal=std::fs::read_to_string(recovery.join("RECOVERY.txt")).unwrap();
        assert!(journal.contains("Original filename (hex bytes): 61"));
        assert!(journal.contains("Destination filename (hex bytes): 6120636f7079"));
        assert!(journal.contains("Destination filename: \"a copy\""));
        std::fs::rename(recovery.join("original/a"),a.path().join("a")).unwrap();
        assert_eq!(std::fs::read(a.path().join("a")).unwrap(),b"crash recovery fixture");
    }

    #[test]
    #[ignore = "only invoked by the isolated process-exit recovery test"]
    fn crash_child() {
        let Some(a)=std::env::var_os("VEYRA_TEST_MOVE_CRASH_FROM").map(PathBuf::from) else { return; };
        let Some(b)=std::env::var_os("VEYRA_TEST_MOVE_CRASH_TO").map(PathBuf::from) else { return; };
        // Restrict helper activation to the tempfile paths created above and
        // the exact fixed fixture payload; never interpret arbitrary homes.
        if a.parent()!=Some(Path::new("/tmp")) || b.parent()!=Some(Path::new("/dev/shm"))
            || !a.file_name().is_some_and(|n|n.as_bytes().starts_with(b".tmp"))
            || !b.file_name().is_some_and(|n|n.as_bytes().starts_with(b".tmp"))
            || std::fs::read(a.join("a")).ok().as_deref()!=Some(b"crash recovery fixture")
        { return; }
        let from=Endpoint::observe(Directory::inspect(a,vec![]).unwrap(),None).unwrap();
        let to=Endpoint::observe(Directory::inspect(b,vec![]).unwrap(),None).unwrap();
        let selected=source(&from,OsStr::new("a"));
        let destination=if std::env::var_os("VEYRA_TEST_MOVE_CRASH_ALT").as_deref()==Some(OsStr::new("1")){
            OsStr::new("a copy")
        }else{selected.key()};
        let _=move_one_named_with_hooks(&from,&selected,&to,destination,&Progress::default(),||{},|| {
            // Deliberate process termination without running destructors.
            std::process::exit(77);
        });
    }

    #[test]
    fn raw_non_utf8_name_is_preserved_on_move() {
        use std::os::unix::ffi::OsStringExt;
        let (a,b,from,to)=endpoints();
        let name=OsString::from_vec(vec![b'a',0xff,b'z']);
        let src=make(&from,&name,b"raw filename");
        let result=copy_batch(&Clipboard{endpoint:from,sources:vec![src],cut:true},&to,&Progress::default());
        assert_eq!((result.copied,result.moved),(1,1),"{result:?}");
        assert_eq!(std::fs::read(b.path().join(&name)).unwrap(),b"raw filename");
        assert!(!a.path().join(&name).exists());
    }
}
