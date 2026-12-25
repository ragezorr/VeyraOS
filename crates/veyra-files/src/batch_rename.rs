//! Finder-style batch rename with an immutable preview and verified,
//! no-replace publication. No temporary-name shuffle, overwrite, or rollback.
use super::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_ROWS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    Before,
    After,
}

/// Literal UTF-8 transforms on the filename stem; folders have no stem split.
/// Existing file extension is kept byte-for-byte. Prefix can include a
/// separator, e.g. "Photo "; Number produces "Photo 001.jpg".
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Pattern {
    Replace { find: String, replacement: String },
    Add { text: String, placement: Placement },
    Number { prefix: String, start: u64, width: u8 },
}
impl Pattern {
    fn validate(&self) -> Result<(), Outcome> {
        match self {
            Self::Replace { find, replacement } if !find.is_empty() && find.len() <= 255 && replacement.len() <= 255 => Ok(()),
            Self::Add { text, .. } if text.len() <= 255 => Ok(()),
            Self::Number { prefix, width, .. } if prefix.len() <= 255 && *width <= 20 => Ok(()),
            _ => Err(Outcome::InvalidName),
        }
    }
    fn proposed(&self, source: &Source, index: usize) -> Result<String, Outcome> {
        let old = source.key().to_str().ok_or(Outcome::InvalidName)?;
        // Don't invent a lossy input string or overwrite the extension.
        let (stem, extension) = if source.can_copy_folder() {
            (old, "")
        } else if let Some((stem, ext)) = old.rsplit_once('.') {
            if !stem.is_empty() && !ext.is_empty() {
                (stem, &old[stem.len()..])
            } else {
                (old, "")
            }
        } else {
            (old, "")
        };
        let transformed = match self {
            Self::Replace { find, replacement } => stem.replace(find, replacement),
            Self::Add { text, placement: Placement::Before } => format!("{text}{stem}"),
            Self::Add { text, placement: Placement::After } => format!("{stem}{text}"),
            Self::Number { prefix, start, width } => {
                let n = start.checked_add(index as u64).ok_or(Outcome::InvalidName)?;
                format!("{prefix}{n:0width$}", width = usize::from(*width))
            }
        };
        let result = format!("{transformed}{extension}");
        // Keep the original model's naming/shell-safety rules. An empty stem
        // must not turn into a hidden .extension file.
        entered_name(&result)?;
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowState {
    Ready,
    Unchanged,
    Blocked(Outcome),
}
#[derive(Clone, Debug)]
pub struct PreviewRow {
    source: Source,
    pub new_name: Option<String>,
    pub state: RowState,
}
impl PreviewRow {
    pub fn old_name(&self) -> &OsStr { self.source.key() }
}

/// The only executable plan is the exact preview returned by this module.
/// Rows can be viewed, not edited. Re-preview when the pattern changes.
#[derive(Clone, Debug)]
pub struct Plan {
    directory: Directory,
    mount: u64,
    rows: Vec<PreviewRow>,
}
impl Plan {
    pub fn rows(&self) -> &[PreviewRow] { &self.rows }
    pub fn directory(&self) -> &Directory { &self.directory }
    pub fn can_execute(&self) -> bool {
        self.rows.iter().all(|r| !matches!(r.state, RowState::Blocked(_)))
            && self.rows.iter().any(|r| r.state == RowState::Ready)
    }
}

fn mount_id(pin: &File) -> Result<u64, Outcome> {
    crate::storage::mount_id(pin, libc::STATX_MNT_ID_UNIQUE).map_err(|_| Outcome::Unsupported)
}
fn parent_pin(directory: &Directory, expected_mount: u64) -> Result<File, Outcome> {
    let parent = directory.verified_fd()?;
    if mount_id(&parent)? != expected_mount {
        return Err(Outcome::DirectoryChanged);
    }
    Ok(parent)
}

/// Require a single raw component, no aliases/symlink traversal and no
/// child mount crossing. A missing path is represented separately for
/// destination availability checks; other errors remain errors.
fn lookup(parent: &File, name: &OsStr) -> Result<Option<File>, Outcome> {
    let name = component(name)?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS
        | libc::RESOLVE_NO_MAGICLINKS | libc::RESOLVE_NO_XDEV;
    let raw = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            parent.as_raw_fd(),
            name.as_ptr(),
            &how,
            std::mem::size_of::<libc::open_how>(),
        )
    };
    if raw < 0 {
        let err = io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENOENT) => Ok(None),
            Some(libc::EXDEV) => Err(Outcome::CrossDevice),
            Some(libc::ENOSYS | libc::EINVAL) => Err(Outcome::Unsupported),
            _ => Err(status(&err)),
        };
    }
    Ok(Some(unsafe { File::from_raw_fd(raw as i32) }))
}
fn source_pin(parent: &File, directory: &Directory, source: &Source) -> Result<File, Outcome> {
    if source.parent != directory.identity || !source.can_drag() {
        return Err(Outcome::Refused);
    }
    let pinned = lookup(parent, source.key())?.ok_or(Outcome::SourceChanged)?;
    let meta = pinned.metadata().map_err(|e| status(&e))?;
    if FileStamp::regular_or_folder(&meta)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    Ok(pinned)
}
fn free_name(parent: &File, name: &OsStr) -> Result<(), Outcome> {
    if lookup(parent, name)?.is_some() { Err(Outcome::AlreadyExists) } else { Ok(()) }
}

/// Build the exact preview from the selection's caller-supplied order.
/// Invalid transforms/stale sources/collisions are explicit per-row states.
/// A changed target may not already be occupied, *even by another selected
/// source*. This intentionally rejects chains, swaps and case-only aliases
/// on case-insensitive filesystems; no hidden intermediate names.
pub fn preview(directory: &Directory, sources: &[Source], pattern: &Pattern) -> Result<Plan, Outcome> {
    pattern.validate()?;
    if sources.is_empty() || sources.len() > MAX_ROWS {
        return Err(Outcome::Refused);
    }
    let parent = directory.verified_fd()?;
    let mount = mount_id(&parent)?;
    let mut rows = Vec::with_capacity(sources.len());
    let mut old_names = HashSet::new();
    // Multiple aliases of one inode are conservatively refused: renaming one
    // changes ctime of all and invalidates the frozen sibling observation.
    let mut identities = HashSet::new();
    for (index, source) in sources.iter().enumerate() {
        if !old_names.insert(source.key()) || !identities.insert((source.stamp.identity.dev, source.stamp.identity.ino)) {
            return Err(Outcome::Refused);
        }
        let name = pattern.proposed(source, index);
        let state = match &name {
            Err(error) => RowState::Blocked(*error),
            Ok(name) => match source_pin(&parent, directory, source) {
                Err(error) => RowState::Blocked(error),
                Ok(_) if OsStr::new(name) == source.key() => RowState::Unchanged,
                Ok(_) => match free_name(&parent, OsStr::new(name)) {
                    Ok(()) => RowState::Ready,
                    Err(error) => RowState::Blocked(error),
                },
            },
        };
        rows.push(PreviewRow { source: source.clone(), new_name: name.ok(), state });
    }
    // Detect exact duplicate proposed names, including unchanged rows.
    let mut counts: HashMap<String, usize> = HashMap::new();
    for row in &rows {
        if let Some(name) = &row.new_name { *counts.entry(name.clone()).or_default() += 1; }
    }
    for row in &mut rows {
        if row.new_name.as_ref().is_some_and(|name| counts.get(name).copied().unwrap_or(0) > 1) {
            row.state = RowState::Blocked(Outcome::AlreadyExists);
        }
    }
    parent_pin(directory, mount)?;
    Ok(Plan { directory: directory.clone(), mount, rows })
}

#[derive(Clone, Debug)]
pub struct Renamed {
    pub old_name: OsString,
    pub new_name: OsString,
    /// Newly observed destination, for model information only. Refresh the
    /// listing even on a fully successful batch.
    pub source: Source,
}
#[derive(Clone, Debug)]
pub struct Report {
    pub outcome: Outcome,
    pub renamed: Vec<Renamed>,
    pub unchanged: usize,
    pub total: usize,
    /// Index of first blocked, failed or uncertain row, or None on success.
    /// NeedsVerification means the syscall may have committed this row; do
    /// not blindly retry, undo, or delete anything. Re-list the directory.
    pub stopped_at: Option<usize>,
}
impl Report {
    fn new(total: usize) -> Self {
        Self { outcome: Outcome::Unchanged, renamed: Vec::new(), unchanged: 0, total, stopped_at: None }
    }
    fn stop(mut self, index: usize, error: Outcome) -> Self {
        self.outcome = error;
        self.stopped_at = Some(index);
        self
    }
}

fn check_row(parent: &File, plan: &Plan, row: &PreviewRow) -> Result<(), Outcome> {
    if let RowState::Blocked(reason) = row.state { return Err(reason); }
    let proposed = row.new_name.as_deref().ok_or(Outcome::InvalidName)?;
    // Keep validation at execution too, regardless of caller UI behavior.
    entered_name(proposed)?;
    source_pin(parent, &plan.directory, &row.source)?;
    if OsStr::new(proposed) != row.source.key() {
        free_name(parent, OsStr::new(proposed))?;
    }
    Ok(())
}
fn same_renamed_inode(before: FileStamp, after: FileStamp) -> bool {
    // ctime changes when renaming. All other recorded fields still match.
    before.identity == after.identity && before.mode_type == after.mode_type
        && before.mode == after.mode && before.len == after.len
        && before.mtime == after.mtime && before.mtime_ns == after.mtime_ns
}
fn sync_parent(parent: &File, directory: &Directory, mount: u64) -> Result<(), Outcome> {
    let fd = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(format!("/proc/self/fd/{}", parent.as_raw_fd())).map_err(|e| status(&e))?;
    if Identity::of(&fd.metadata().map_err(|e| status(&e))?) != directory.identity || mount_id(&fd)? != mount {
        return Err(Outcome::DirectoryChanged);
    }
    fd.sync_all().map_err(|e| status(&e))
}
pub fn execute(plan: &Plan) -> Report { execute_inner(plan, |_| {}) }

fn execute_inner(plan: &Plan, mut before_row: impl FnMut(usize)) -> Report {
    let mut report = Report::new(plan.rows.len());
    let parent = match parent_pin(&plan.directory, plan.mount) {
        Ok(parent) => parent,
        Err(error) => return report.stop(0, error),
    };
    // Repeat full preflight *before the first rename*. A stale later row
    // must not make an earlier row commit unnecessarily.
    for (i, row) in plan.rows.iter().enumerate() {
        if let Err(error) = check_row(&parent, plan, row) { return report.stop(i, error); }
    }
    for (i, row) in plan.rows.iter().enumerate() {
        before_row(i);
        let parent = match parent_pin(&plan.directory, plan.mount) {
            Ok(parent) => parent,
            Err(error) => return report.stop(i, error),
        };
        if let Err(error) = check_row(&parent, plan, row) { return report.stop(i, error); }
        let new_name = OsStr::new(row.new_name.as_deref().expect("validated row"));
        if new_name == row.source.key() {
            report.unchanged += 1;
            continue;
        }
        let captured = match source_pin(&parent, &plan.directory, &row.source) {
            Ok(pin) => pin,
            Err(error) => return report.stop(i, error),
        };
        let old = match component(row.source.key()) { Ok(name) => name, Err(e) => return report.stop(i, e) };
        let new = match component(new_name) { Ok(name) => name, Err(e) => return report.stop(i, e) };
        // Linux offers no rename-by-source-fd. A last-moment competing
        // rename can still change the raw name after the inode check.
        // RENAME_NOREPLACE guarantees no overwritten destination; confirm
        // the captured inode at the new name after any successful syscall.
        if let Err(error) = rename_no_replace_between(&parent, &old, &parent, &new) {
            return report.stop(i, error);
        }
        let verified = (|| -> Result<Source, Outcome> {
            let parent = parent_pin(&plan.directory, plan.mount)?;
            let output = lookup(&parent, new_name)?.ok_or(Outcome::NeedsVerification)?;
            let captured_meta = captured.metadata().map_err(|e| status(&e))?;
            let meta = output.metadata().map_err(|e| status(&e))?;
            let captured_stamp = FileStamp::regular_or_folder(&captured_meta)?;
            let output_stamp = FileStamp::regular_or_folder(&meta)?;
            if !same_renamed_inode(row.source.stamp, output_stamp) || captured_stamp != output_stamp {
                return Err(Outcome::NeedsVerification);
            }
            sync_parent(&parent, &plan.directory, plan.mount)?;
            // Recheck after syncing so the UI does not receive a substituted
            // destination as a verified rename.
            let parent = parent_pin(&plan.directory, plan.mount)?;
            let final_pin = lookup(&parent, new_name)?.ok_or(Outcome::NeedsVerification)?;
            let final_meta = final_pin.metadata().map_err(|e| status(&e))?;
            if FileStamp::regular_or_folder(&final_meta)? != output_stamp {
                return Err(Outcome::NeedsVerification);
            }
            Source::in_directory(&plan.directory, new_name.to_owned(), &final_meta)
        })();
        match verified {
            Ok(source) => {
                report.renamed.push(Renamed { old_name: row.source.key().to_owned(), new_name: new_name.to_owned(), source });
                report.outcome = Outcome::Renamed;
            }
            Err(_) => return report.stop(i, Outcome::NeedsVerification),
        }
    }
    report
}

/// Asynchronous preview and explicit apply. No IO on the UI paint loop.
/// Exactly one request may be outstanding until its tokened result is read.
pub enum Request {
    Preview { token: u64, directory: Directory, sources: Vec<Source>, pattern: Pattern },
    Execute { token: u64, plan: Plan },
}
pub enum Reply {
    Preview { token: u64, result: Result<Plan, Outcome> },
    Executed { token: u64, report: Report },
}
pub struct Worker {
    door: UnixStream,
    requests: mpsc::SyncSender<Request>,
    results: mpsc::Receiver<Reply>,
    busy: AtomicBool,
}
impl Worker {
    pub fn start() -> io::Result<Self> {
        let (door, mut bell) = UnixStream::pair()?;
        door.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let (send, receive) = mpsc::sync_channel::<Request>(1);
        let (reply, results) = mpsc::sync_channel(1);
        thread::Builder::new().name("veyra-batch-rename".into()).spawn(move || {
            while let Ok(request) = receive.recv() {
                let result = match request {
                    Request::Preview { token, directory, sources, pattern } => Reply::Preview { token, result: preview(&directory, &sources, &pattern) },
                    Request::Execute { token, plan } => Reply::Executed { token, report: execute(&plan) },
                };
                if reply.send(result).is_err() { break; }
                let _ = bell.write(&[1]);
            }
        })?;
        Ok(Self { door, requests: send, results, busy: AtomicBool::new(false) })
    }
    pub fn fd(&self) -> i32 { self.door.as_raw_fd() }
    pub fn request(&self, request: Request) -> bool {
        if self.busy.swap(true, Ordering::AcqRel) { return false; }
        if self.requests.try_send(request).is_err() {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        true
    }
    pub fn pending(&self) -> bool { self.busy.load(Ordering::Acquire) }
    pub fn take(&mut self) -> Option<Reply> {
        let mut buf = [0u8; 16];
        while self.door.read(&mut buf).is_ok_and(|n| n > 0) {}
        let result = self.results.try_recv().ok();
        if result.is_some() { self.busy.store(false, Ordering::Release); }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::symlink;

    fn sources(root: &Path, names: &[&OsStr]) -> (Directory, Vec<Source>) {
        let dir = Directory::inspect(root.to_path_buf(), vec![]).unwrap();
        let src = names.iter().map(|name| Source::in_directory(
            &dir, name.to_os_string(), &std::fs::symlink_metadata(root.join(name)).unwrap()
        ).unwrap()).collect();
        (dir, src)
    }
    fn names<'a>(raw: &[&'a str]) -> Vec<&'a OsStr> { raw.iter().map(|name| OsStr::new(*name)).collect() }
    #[test]
    fn real_numbered_rename_keeps_file_extension_folder_and_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("photo.old"), b"photo").unwrap();
        std::fs::create_dir(tmp.path().join("Documents.v1")).unwrap();
        std::fs::write(tmp.path().join("Documents.v1/data"), b"tree").unwrap();
        let (dir, src) = sources(tmp.path(), &names(&["photo.old", "Documents.v1"]));
        let p = preview(&dir, &src, &Pattern::Number { prefix: "Item ".into(), start: 7, width: 3 }).unwrap();
        assert!(p.can_execute());
        assert_eq!(p.rows()[0].new_name.as_deref(), Some("Item 007.old"));
        assert_eq!(p.rows()[1].new_name.as_deref(), Some("Item 008"));
        let report = execute(&p);
        assert_eq!(report.outcome, Outcome::Renamed);
        assert_eq!(report.renamed.len(), 2);
        assert_eq!(std::fs::read(tmp.path().join("Item 007.old")).unwrap(), b"photo");
        assert_eq!(std::fs::read(tmp.path().join("Item 008/data")).unwrap(), b"tree");
        assert!(!tmp.path().join("photo.old").exists());
        assert!(!tmp.path().join("Documents.v1").exists());
    }
    #[test]
    fn literal_replace_add_unchanged_and_invalid_names() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("old old.txt"), b"data").unwrap();
        let (dir, src) = sources(tmp.path(), &names(&["old old.txt"]));
        let replace = preview(&dir, &src, &Pattern::Replace { find: "old".into(), replacement: "new".into() }).unwrap();
        assert_eq!(replace.rows()[0].new_name.as_deref(), Some("new new.txt"));
        let add = preview(&dir, &src, &Pattern::Add { text: "!".into(), placement: Placement::After }).unwrap();
        assert_eq!(add.rows()[0].new_name.as_deref(), Some("old old!.txt"));
        let unchanged = preview(&dir, &src, &Pattern::Replace { find: "missing".into(), replacement: "new".into() }).unwrap();
        assert!(!unchanged.can_execute());
        assert_eq!(execute(&unchanged).outcome, Outcome::Unchanged);
        let invalid = preview(&dir, &src, &Pattern::Add { text: "/".into(), placement: Placement::Before }).unwrap();
        assert_eq!(invalid.rows()[0].state, RowState::Blocked(Outcome::InvalidName));
        assert_eq!(execute(&invalid).outcome, Outcome::InvalidName);
        let raw = OsString::from_vec(b"data\xff.txt".to_vec());
        std::fs::write(tmp.path().join(&raw), b"raw").unwrap();
        let (_, raw_src) = sources(tmp.path(), &[&raw]);
        let invalid_raw = preview(&dir, &raw_src, &Pattern::Add { text: "x".into(), placement: Placement::After }).unwrap();
        assert_eq!(invalid_raw.rows()[0].state, RowState::Blocked(Outcome::InvalidName));
        assert_eq!(std::fs::read(tmp.path().join(&raw)).unwrap(), b"raw");
    }
    #[test]
    fn occupied_and_duplicate_targets_never_rename_first_row() {
        let tmp = tempfile::tempdir().unwrap();
        for (name, content) in [("a", b"a"), ("aa", b"b"), ("aaa", b"c")] {
            std::fs::write(tmp.path().join(name), content).unwrap();
        }
        let (dir, src) = sources(tmp.path(), &names(&["a", "aa"]));
        let occupied = preview(&dir, &src, &Pattern::Add { text: "a".into(), placement: Placement::After }).unwrap();
        assert!(!occupied.can_execute());
        assert!(occupied.rows().iter().all(|r| r.state == RowState::Blocked(Outcome::AlreadyExists)));
        assert_eq!(execute(&occupied).renamed.len(), 0);
        let duplicate = preview(&dir, &src, &Pattern::Replace { find: "a".into(), replacement: "".into() }).unwrap();
        assert!(!duplicate.can_execute()); // invalid empty outputs
        for name in ["a", "aa", "aaa"] { assert!(tmp.path().join(name).exists()); }
        // Replacing x -> empty yields the same valid target in both cases.
        std::fs::write(tmp.path().join("bx"), b"1").unwrap();
        std::fs::write(tmp.path().join("bxx"), b"2").unwrap();
        let (_, src) = sources(tmp.path(), &names(&["bx", "bxx"]));
        let p = preview(&dir, &src, &Pattern::Replace { find: "x".into(), replacement: "".into() }).unwrap();
        assert!(p.rows().iter().all(|r| r.state == RowState::Blocked(Outcome::AlreadyExists)));
        assert!(execute(&p).renamed.is_empty());
        assert!(!tmp.path().join("b").exists());
    }
    #[test]
    fn dynamic_collision_commits_only_prior_verified_row() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a"), b"first").unwrap();
        std::fs::write(tmp.path().join("b"), b"second").unwrap();
        let (dir, src) = sources(tmp.path(), &names(&["a", "b"]));
        let p = preview(&dir, &src, &Pattern::Add { text: "_new".into(), placement: Placement::After }).unwrap();
        let report = execute_inner(&p, |i| if i == 1 {
            std::fs::write(tmp.path().join("b_new"), b"competing").unwrap();
        });
        assert_eq!(report.outcome, Outcome::AlreadyExists);
        assert_eq!(report.stopped_at, Some(1));
        assert_eq!(report.renamed.len(), 1);
        assert_eq!(std::fs::read(tmp.path().join("a_new")).unwrap(), b"first");
        assert_eq!(std::fs::read(tmp.path().join("b")).unwrap(), b"second");
        assert_eq!(std::fs::read(tmp.path().join("b_new")).unwrap(), b"competing");
        assert!(!tmp.path().join("a").exists());
    }
    #[test]
    fn stale_later_source_blocks_entire_batch_before_first_rename() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a"), b"first").unwrap();
        std::fs::write(tmp.path().join("b"), b"second").unwrap();
        let (dir, src) = sources(tmp.path(), &names(&["a", "b"]));
        let p = preview(&dir, &src, &Pattern::Add { text: "new_".into(), placement: Placement::Before }).unwrap();
        std::fs::rename(tmp.path().join("b"), tmp.path().join("saved-b")).unwrap();
        symlink(tmp.path().join("a"), tmp.path().join("b")).unwrap();
        let report = execute(&p);
        assert!(report.renamed.is_empty());
        assert!(report.stopped_at == Some(1));
        assert_eq!(std::fs::read(tmp.path().join("a")).unwrap(), b"first");
        assert_eq!(std::fs::read(tmp.path().join("saved-b")).unwrap(), b"second");
        assert!(!tmp.path().join("new_a").exists());
    }
    #[test]
    fn duplicate_source_alias_and_parent_replacement_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("current");
        std::fs::create_dir(&current).unwrap();
        std::fs::write(current.join("a"), b"data").unwrap();
        std::fs::hard_link(current.join("a"), current.join("b")).unwrap();
        let (dir, src) = sources(&current, &names(&["a", "b"]));
        let pattern = Pattern::Add { text: "new_".into(), placement: Placement::Before };
        assert_eq!(preview(&dir, &src, &pattern).unwrap_err(), Outcome::Refused);
        let p = preview(&dir, &src[..1], &pattern).unwrap();
        std::fs::rename(&current, tmp.path().join("old")).unwrap();
        std::fs::create_dir(&current).unwrap();
        std::fs::write(current.join("a"), b"replacement").unwrap();
        let report = execute(&p);
        assert_eq!(report.outcome, Outcome::DirectoryChanged);
        assert_eq!(std::fs::read(current.join("a")).unwrap(), b"replacement");
        assert_eq!(std::fs::read(tmp.path().join("old/a")).unwrap(), b"data");
        assert!(!current.join("new_a").exists());
    }
    #[test]
    fn worker_preview_then_explicit_execute() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a"), b"data").unwrap();
        let (dir, src) = sources(tmp.path(), &names(&["a"]));
        let mut worker = Worker::start().unwrap();
        assert!(worker.request(Request::Preview { token: 11, directory: dir, sources: src, pattern: Pattern::Add { text: "new_".into(), placement: Placement::Before } }));
        assert!(worker.pending());
        let deadline = Instant::now() + Duration::from_secs(2);
        let plan = loop {
            if let Some(Reply::Preview { token, result }) = worker.take() {
                assert_eq!(token, 11);
                break result.unwrap();
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        assert!(tmp.path().join("a").exists());
        assert!(!tmp.path().join("new_a").exists());
        assert!(worker.request(Request::Execute { token: 12, plan }));
        loop {
            if let Some(Reply::Executed { token, report }) = worker.take() {
                assert_eq!(token, 12);
                assert_eq!(report.outcome, Outcome::Renamed);
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(std::fs::read(tmp.path().join("new_a")).unwrap(), b"data");
    }
}
