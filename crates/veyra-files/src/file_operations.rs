//! Isolated backend for explicit Files mutations, including one-file copy.
//! The Files UI sends only user-initiated commands to a bounded worker.
//! No guessing paths from display labels, shell commands or replace fallback.

#[path = "batch_mutation.rs"]
mod batch_mutation;
pub use batch_mutation::{FileBatch, Published};
#[path = "drag_lease.rs"]
mod drag_lease;
pub(crate) use drag_lease::{LEASE_MIME, open_drag, seal_drag};
#[path = "drop_mutation.rs"]
mod drop_mutation;
pub use drop_mutation::{DropDestination, DropFavorite, DropRequest};
#[path = "folder_copy.rs"]
mod folder_copy;
#[path = "trash.rs"]
mod trash;
pub use trash::{EmptyTrashReport, TrashEntry, TrashListing};

#[path = "volume_transfer.rs"]
pub(super) mod volume_transfer;
#[path = "recursive_search.rs"]
pub(super) mod recursive_search;
#[path = "file_info.rs"]
pub(super) mod file_info;
#[path = "batch_rename.rs"]
pub(super) mod batch_rename;
#[path = "favorites.rs"]
pub(super) mod favorites;
#[path = "tags.rs"]
pub(super) mod tags;
#[path = "smart_folders.rs"]
pub(super) mod smart_folders;

use std::{
    collections::HashSet,
    ffi::{CString, OsStr, OsString},
    fs::{File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Renamed,
    Copied,
    Moved,
    Trashed,
    TrashListed,
    Restored,
    NeedsVerification,
    Unchanged,
    InvalidName,
    AlreadyExists,
    NameExhausted,
    SourceChanged,
    DirectoryChanged,
    CrossDevice,
    Refused,
    PermissionDenied,
    Unsupported,
    Failed,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
}
impl Identity {
    fn of(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }
}

/// Snapshot from the authorized directory that was actually displayed.
/// The ordinary constructor does not do I/O; pass existing listing metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Directory {
    root: PathBuf,
    parts: Vec<OsString>,
    identity: Identity,
}

impl Directory {
    pub fn observed(root: PathBuf, parts: Vec<OsString>, meta: &Metadata) -> Result<Self, Outcome> {
        if !meta.is_dir() {
            return Err(Outcome::Refused);
        }
        validate_path(&root, &parts)?;
        Ok(Self {
            root,
            parts,
            identity: Identity::of(meta),
        })
    }

    /// Read-only observation helper for fixtures.
    #[cfg(test)]
    pub fn inspect(root: PathBuf, parts: Vec<OsString>) -> Result<Self, Outcome> {
        let fd = open_directory(&root, &parts)?;
        let meta = fd.metadata().map_err(|err| status(&err))?;
        Self::observed(root, parts, &meta)
    }

    /// A read/watch-only descriptor pinned to the directory seen by Files.
    pub(super) fn watch_pin(&self) -> Result<File, Outcome> {
        self.verified_fd()
    }

    fn verified_fd(&self) -> Result<File, Outcome> {
        let fd = open_directory(&self.root, &self.parts)?;
        let meta = fd.metadata().map_err(|err| status(&err))?;
        if Identity::of(&meta) != self.identity {
            return Err(Outcome::DirectoryChanged);
        }
        Ok(fd)
    }
}

impl Directory {
    /// Serialize only a source that was observed inside this pinned directory.
    pub(super) fn clipboard_path(&self, source: &Source) -> Option<PathBuf> {
        if self.identity != source.parent {
            return None;
        }
        let mut path = self.root.clone();
        path.extend(&self.parts);
        path.push(source.key());
        Some(path)
    }
}

/// Observe an external URI list on a worker; do not acquire write access. The
/// eventual copy worker reopens these same pinned identities before publishing.
pub(super) fn clipboard_sources(
    root: &Path,
    paths: &[PathBuf],
) -> Result<(Directory, Vec<Source>), Outcome> {
    if !(1..=64).contains(&paths.len()) {
        return Err(Outcome::Refused);
    }
    let parent = paths[0].parent().ok_or(Outcome::Refused)?;
    let rel = parent.strip_prefix(root).map_err(|_| Outcome::Refused)?;
    let parts: Option<Vec<_>> = rel
        .components()
        .map(|part| match part {
            Component::Normal(c) => Some(c.to_os_string()),
            _ => None,
        })
        .collect();
    let parts = parts.ok_or(Outcome::Refused)?;
    if parts.len() > 24 {
        return Err(Outcome::Refused);
    }
    let fd = open_directory(root, &parts)?;
    let directory = Directory::observed(
        root.to_path_buf(),
        parts,
        &fd.metadata().map_err(|e| status(&e))?,
    )?;
    let mut seen = HashSet::new();
    let mut sources = Vec::with_capacity(paths.len());
    let mut bytes = 0u64;
    for path in paths {
        if path.parent() != Some(parent) {
            return Err(Outcome::Refused);
        }
        let name = path.file_name().ok_or(Outcome::Refused)?;
        if !seen.insert(name) {
            return Err(Outcome::Refused);
        }
        let pin = open_child(&fd, &component(name)?, libc::O_PATH).map_err(|e| status(&e))?;
        let meta = pin.metadata().map_err(|e| status(&e))?;
        let source = Source::in_directory(&directory, name.to_os_string(), &meta)?;
        if paths.len() > 1 && !source.can_copy_file() {
            return Err(Outcome::Refused);
        }
        bytes = bytes
            .checked_add(source.size())
            .filter(|n| *n <= 256 * 1024 * 1024)
            .ok_or(Outcome::Refused)?;
        sources.push(source);
    }
    Ok((directory, sources))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    identity: Identity,
    mode_type: u32,
    mode: u32,
    len: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}
impl FileStamp {
    fn regular_or_folder(meta: &Metadata) -> Result<Self, Outcome> {
        if !meta.is_file() && !meta.is_dir() {
            return Err(Outcome::Refused);
        }
        Ok(Self {
            identity: Identity::of(meta),
            mode_type: meta.mode() & libc::S_IFMT,
            mode: meta.mode(),
            len: meta.len(),
            mtime: meta.mtime(),
            mtime_ns: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_ns: meta.ctime_nsec(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Source {
    parent: Identity,
    name: OsString,
    stamp: FileStamp,
}

impl Source {
    pub fn key(&self) -> &OsStr {
        &self.name
    }

    pub fn open_identity(&self)->veyra_files::open_file::ScopedIdentity{
        veyra_files::open_file::ScopedIdentity::from_snapshot(self.stamp.identity.dev,self.stamp.identity.ino,self.stamp.mode,self.stamp.len,
            (self.stamp.mtime,self.stamp.mtime_ns),(self.stamp.ctime,self.stamp.ctime_ns))
    }
    pub fn size(&self) -> u64 {
        self.stamp.len
    }

    pub fn modified(&self) -> (i64, i64) {
        (self.stamp.mtime, self.stamp.mtime_ns)
    }

    /// Cheap model-only precheck, not a filesystem access. The worker
    /// revalidates the inode. Copy preserves bytes, never executable bits.
    pub fn can_copy_file(&self) -> bool {
        self.stamp.mode_type == libc::S_IFREG
    }

    pub fn can_copy_folder(&self) -> bool {
        self.stamp.mode_type == libc::S_IFDIR
    }

    /// Drag is allowed for observed ordinary files and non-hidden folders.
    /// The worker still verifies the raw name, parent, and exact stamp.
    pub fn can_drag(&self) -> bool {
        (self.can_copy_file() || self.can_copy_folder())
            && !self.name.as_bytes().starts_with(b".")
    }

    /// Artwork-only interpretation of the already observed snapshot.
    /// Not permission to launch, chmod, or revisit a filesystem path.
    pub fn has_executable_mode(&self) -> bool {
        self.can_copy_file() && self.stamp.mode & 0o111 != 0
    }

    /// Preserve the original directory entry bytes; the displayed label may
    /// be escaped, truncated or not reversible from UTF-8.
    pub fn in_directory(
        directory: &Directory,
        name: OsString,
        meta: &Metadata,
    ) -> Result<Self, Outcome> {
        component(&name)?;
        Ok(Self {
            parent: directory.identity,
            name,
            stamp: FileStamp::regular_or_folder(meta)?,
        })
    }
}

#[derive(Debug)]
pub enum Operation {
    ExtractZip {
        directory: Directory,
        source: Source,
    },
    FileBatch(Box<FileBatch>),
    DropFiles(Box<DropRequest>),
    NewDefaultFolder {
        directory: Directory,
    },
    #[cfg(test)]
    NewFolder {
        directory: Directory,
        name: String,
    },
    Rename {
        directory: Directory,
        source: Source,
        name: String,
    },
    CopyFile {
        from: Directory,
        source: Source,
        to: Directory,
    },
    StartCopyGroup {
        from: Directory,
        sources: Vec<Source>,
        to: Directory,
    },
    ContinueCopyGroup {
        group: CopyGroup,
        choice: CopyGroupChoice,
    },
    #[cfg(test)]
    CopyFiles {
        from: Directory,
        sources: Vec<Source>,
        to: Directory,
    },
    CopyFolder {
        from: Directory,
        source: Source,
        to: Directory,
    },
    MoveFile {
        from: Directory,
        source: Source,
        to: Directory,
    },
    TrashFile {
        from: Directory,
        source: Source,
    },
    ListTrash {
        root: PathBuf,
    },
    RestoreTrash {
        root: PathBuf,
        entry: TrashEntry,
    },
    EmptyTrash {
        root: PathBuf,
        confirmed: Vec<TrashEntry>,
    },
}

/// The entered value is UTF-8. Do not trim, normalize, or alter valid names.
/// Leading dots are excluded because the current Files model hides them.
fn entered_name(name: &str) -> Result<CString, Outcome> {
    if name.is_empty()
        || name.starts_with('.')
        || name.len() > 255
        || name.trim().is_empty()
        || name.chars().any(|c| c == '/' || c.is_control())
    {
        return Err(Outcome::InvalidName);
    }
    CString::new(name).map_err(|_| Outcome::InvalidName)
}

fn component(part: &OsStr) -> Result<CString, Outcome> {
    let mut iter = Path::new(part).components();
    if !matches!(iter.next(), Some(Component::Normal(s)) if s == part) || iter.next().is_some() {
        return Err(Outcome::Refused);
    }
    CString::new(part.as_bytes()).map_err(|_| Outcome::Refused)
}

fn validate_path(root: &Path, parts: &[OsString]) -> Result<(), Outcome> {
    let mut iter = root.components();
    if !matches!(iter.next(), Some(Component::RootDir)) {
        return Err(Outcome::Refused);
    }
    for piece in iter {
        let Component::Normal(part) = piece else {
            return Err(Outcome::Refused);
        };
        component(part)?;
    }
    for part in parts {
        component(part)?;
    }
    Ok(())
}

fn open_child(parent: &File, name: &CString, flags: i32) -> io::Result<File> {
    // SAFETY: valid directory descriptor and a validated NUL-terminated
    // component; no O_CREAT flags are accepted by callers here.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: this is a newly allocated descriptor, owned once.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn open_directory(root: &Path, parts: &[OsString]) -> Result<File, Outcome> {
    validate_path(root, parts)?;
    let mut fd = File::open("/").map_err(|err| status(&err))?;
    for piece in root
        .components()
        .skip(1)
        .map(|p| p.as_os_str())
        .chain(parts.iter().map(OsString::as_os_str))
    {
        fd = open_child(&fd, &component(piece)?, libc::O_PATH | libc::O_DIRECTORY).map_err(
            |err| match err.raw_os_error() {
                Some(libc::ENOENT) => Outcome::DirectoryChanged,
                _ => status(&err),
            },
        )?;
    }
    Ok(fd)
}

fn status(err: &io::Error) -> Outcome {
    match err.raw_os_error() {
        Some(libc::EACCES | libc::EPERM | libc::EROFS) => Outcome::PermissionDenied,
        Some(libc::EEXIST | libc::ENOTEMPTY) => Outcome::AlreadyExists,
        Some(libc::ELOOP | libc::ENOTDIR) => Outcome::Refused,
        Some(libc::ENOSYS | libc::EOPNOTSUPP) => Outcome::Unsupported,
        _ => Outcome::Failed,
    }
}

fn create_at(fd: &File, name: &CString) -> Result<(), Outcome> {
    // SAFETY: valid pinned parent and single component. No replacement is
    // possible, and mkdirat uses the process umask.
    let result = unsafe { libc::mkdirat(fd.as_raw_fd(), name.as_ptr(), 0o777) };
    if result == 0 {
        Ok(())
    } else {
        Err(status(&io::Error::last_os_error()))
    }
}

const DEFAULT_FOLDER_NAME: &str = "папка без названия";

fn create_default(directory: &Directory) -> Result<ChangedEntry, Outcome> {
    let fd = directory.verified_fd()?;
    // Even when the listing is stale, mkdirat is the atomic availability
    // check. Bound the list of alternatives; never overwrite anything.
    for number in 1..=1024 {
        let name = if number == 1 {
            DEFAULT_FOLDER_NAME.to_owned()
        } else {
            format!("{DEFAULT_FOLDER_NAME} {number}")
        };
        let key = entered_name(&name)?;
        match create_at(&fd, &key) {
            Ok(()) => return Ok(changed_entry(directory, &fd, name, true, None)),
            Err(Outcome::AlreadyExists) => continue,
            Err(error) => return Err(error),
        }
    }
    Err(Outcome::AlreadyExists)
}

fn rename(directory: &Directory, source: &Source, name: &str) -> Result<Outcome, Outcome> {
    let new = entered_name(name)?;
    let old = component(&source.name)?;
    let fd = directory.verified_fd()?;
    if directory.identity != source.parent {
        return Err(Outcome::SourceChanged);
    }
    let captured = open_child(&fd, &old, libc::O_PATH).map_err(|err| {
        if err.raw_os_error() == Some(libc::ENOENT) {
            Outcome::SourceChanged
        } else {
            status(&err)
        }
    })?;
    let meta = captured.metadata().map_err(|err| status(&err))?;
    // fd metadata on Linux describes the link itself (if a malicious
    // substitution occurred); it is never followed into another directory.
    if FileStamp::regular_or_folder(&meta)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    if old == new {
        return Ok(Outcome::Unchanged);
    }
    rename_no_replace_between(&fd, &old, &fd, &new)?;
    Ok(Outcome::Renamed)
}

const COPY_CHUNK: usize = 64 * 1024;

fn verify_copy_source(pin: &File, source: &Source) -> Result<(), Outcome> {
    let current = pin.metadata().map_err(|e| status(&e))?;
    if !current.is_file() {
        return Err(Outcome::Refused);
    }
    if FileStamp::regular_or_folder(&current)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    Ok(())
}

fn copy_source_at(parent: &File, key: &CString, source: &Source) -> Result<File, Outcome> {
    let pin = open_child(parent, key, libc::O_PATH).map_err(|error| {
        if error.raw_os_error() == Some(libc::ENOENT) {
            Outcome::SourceChanged
        } else {
            status(&error)
        }
    })?;
    verify_copy_source(&pin, source)?;
    Ok(pin)
}

// Thumbnail reads share the same exact listing identity checks as file copy.
// These helpers only open the authorized, observed regular inode read-only.
fn pin_thumbnail_source(directory: &Directory, source: &Source) -> Result<File, Outcome> {
    if directory.identity != source.parent || !source.can_copy_file() {
        return Err(Outcome::Refused);
    }
    let parent = directory.verified_fd()?;
    copy_source_at(&parent, &component(&source.name)?, source)
}

pub(crate) fn verify_thumbnail_source(
    directory: &Directory,
    source: &Source,
) -> Result<(), Outcome> {
    // The pathname must still resolve to the exact observed inode/stamp.
    pin_thumbnail_source(directory, source).map(|_| ())
}

/// The optional PDF/video workers receive only this already authorized,
/// read-only regular inode, not a pathname or its parent directory.
pub(crate) fn open_thumbnail_input(
    directory: &Directory,
    source: &Source,
    limit: u64,
) -> Result<File, Outcome> {
    if source.size() == 0 || source.size() > limit {
        return Err(Outcome::Refused);
    }
    let pin = pin_thumbnail_source(directory, source)?;
    // The pinned fd cannot be replaced by a symlink or special device between
    // the type check and read. Prefer read-only access that also avoids atime
    // changes where the filesystem and owner permit it.
    let path = format!("/proc/self/fd/{}", pin.as_raw_fd());
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOATIME)
        .open(&path)
    {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::EPERM | libc::EINVAL | libc::EOPNOTSUPP)
            ) =>
        {
            File::open(&path).map_err(|e| status(&e))?
        }
        Err(error) => return Err(status(&error)),
    };
    verify_copy_source(&file, source)?;
    Ok(file)
}

pub(crate) fn read_thumbnail_bytes(
    directory: &Directory,
    source: &Source,
    limit: usize,
) -> Result<Vec<u8>, Outcome> {
    const HARD_CAP: usize = 8 * 1024 * 1024;
    if limit > HARD_CAP || source.size() > limit as u64 {
        return Err(Outcome::Refused);
    }
    let mut file = open_thumbnail_input(directory, source, limit as u64)?;
    let mut data = Vec::with_capacity(source.size() as usize);
    (&mut file)
        .take((limit + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|e| status(&e))?;
    if data.len() > limit || data.len() as u64 != source.size() {
        return Err(Outcome::SourceChanged);
    }
    verify_copy_source(&file, source)?;
    verify_thumbnail_source(directory, source)?;
    Ok(data)
}

fn unnamed_copy_stage(parent: &File) -> Result<File, Outcome> {
    // Unnamed staging avoids hidden leftovers and the possibility of some
    // other process replacing a temporary pathname before publication.
    // SAFETY: the pinned directory fd is valid; the only relative path is
    // the literal dot; openat creates a new privately writable file.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            c".".as_ptr(),
            libc::O_TMPFILE | libc::O_WRONLY | libc::O_CLOEXEC,
            0o600 as libc::mode_t,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::EISDIR | libc::EINVAL | libc::ENOENT) => Err(Outcome::Unsupported),
            _ => Err(status(&error)),
        };
    }
    // SAFETY: sole owner of the newly allocated descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn publish_copy(stage: &File, parent: &File, name: &CString) -> Result<(), Outcome> {
    // The proc fd variant of linkat works without CAP_DAC_READ_SEARCH.
    // The source path is derived only from the owned unnamed file descriptor,
    // never from user input. The target name is one raw validated component
    // under the pinned parent. linkat never replaces any existing entry.
    let source = CString::new(format!("/proc/self/fd/{}", stage.as_raw_fd()))
        .map_err(|_| Outcome::Failed)?;
    // SAFETY: both C strings and the target directory fd remain valid.
    let result = unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            source.as_ptr(),
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(status(&io::Error::last_os_error()))
    }
}

fn copy_file(from: &Directory, source: &Source, to: &Directory) -> Result<ChangedEntry, Outcome> {
    copy_file_with_names(
        from,
        source,
        to,
        std::iter::once(Ok(source.name.clone())),
        || {},
        |_| {},
    )
}

fn copy_file_with_names(
    from: &Directory,
    source: &Source,
    to: &Directory,
    mut names: impl Iterator<Item = Result<OsString, Outcome>>,
    before_publish: impl FnOnce(),
    mut staged_bytes: impl FnMut(u64),
) -> Result<ChangedEntry, Outcome> {
    if from.root != to.root || from.identity != source.parent || !source.can_copy_file() {
        return Err(Outcome::Refused);
    }
    let name = component(&source.name)?;
    let input_parent = from.verified_fd()?;
    let pin = copy_source_at(&input_parent, &name, source)?;
    let proc_fd = format!("/proc/self/fd/{}", pin.as_raw_fd());
    // Ordinary read-only copy. Prefer no atime updates where supported and
    // permitted, but never request write access to restore metadata.
    let mut input = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOATIME)
        .open(&proc_fd)
    {
        Ok(f) => f,
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EPERM | libc::EINVAL | libc::EOPNOTSUPP)
            ) =>
        {
            File::open(&proc_fd).map_err(|e| status(&e))?
        }
        Err(e) => return Err(status(&e)),
    };
    verify_copy_source(&input, source)?;
    let target = to.verified_fd()?;
    let mut output = loop {
        let candidate = names.next().ok_or(Outcome::AlreadyExists)??;
        match open_child(&target, &component(&candidate)?, libc::O_PATH) {
            Ok(_) => continue,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => break candidate,
            Err(e) => return Err(status(&e)),
        }
    };
    let read_error = |e: io::Error| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Outcome::SourceChanged
        } else {
            status(&e)
        }
    };
    let mut buf = [0u8; COPY_CHUNK];
    let mut staging = unnamed_copy_stage(&target)?;
    let mut remaining = source.size();
    staged_bytes(0);
    while remaining > 0 {
        let chunk = remaining.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..chunk]).map_err(read_error)?;
        staging.write_all(&buf[..chunk]).map_err(|e| status(&e))?;
        remaining -= chunk as u64;
        staged_bytes(source.size() - remaining);
    }
    // Ensure the only directory entry we add points to a complete file.
    staging.sync_all().map_err(|e| status(&e))?;
    before_publish();
    loop {
        verify_copy_source(&input, source)?;
        let source_parent_now = from.verified_fd()?;
        copy_source_at(&source_parent_now, &name, source)?;
        let destination_now = to.verified_fd()?;
        match publish_copy(&staging, &destination_now, &component(&output)?) {
            Ok(()) => break,
            Err(Outcome::AlreadyExists) => {
                output = names.next().ok_or(Outcome::AlreadyExists)??
            }
            Err(error) => return Err(error),
        }
    }
    // Linking changes ctime. Observe the staged inode, not a path that could
    // be replaced by another process; retain the exact published raw name.
    let observed = staging
        .metadata()
        .ok()
        .and_then(|meta| Source::in_directory(to, output.clone(), &meta).ok());
    Ok(ChangedEntry {
        name: output.to_string_lossy().into_owned(),
        source: observed,
    })
}

fn move_file(
    from: &Directory,
    source: &Source,
    to: &Directory,
) -> Result<(Outcome, Option<ChangedEntry>), Outcome> {
    if from.root != to.root || source.parent != from.identity || !source.can_copy_file() {
        return Err(Outcome::Refused);
    }
    let name = component(&source.name)?;
    let source_parent = from.verified_fd()?;
    let captured = copy_source_at(&source_parent, &name, source)?;
    to.verified_fd()?;
    if from.identity == to.identity {
        return Ok((Outcome::Unchanged, None));
    }
    if from.identity.dev != to.identity.dev || source.stamp.identity.dev != to.identity.dev {
        return Err(Outcome::CrossDevice);
    }

    // Pin the intended inode, then revalidate the displayed parent identities
    // and recheck the source entry immediately before the path-based syscall.
    // Linux has no rename-by-source-fd primitive: another process can still
    // swap the source name in the tiny gap after the final check. This does
    // not permit overwriting any destination. Do not report a replacement
    // as the captured object in the model, or attempt a destructive rollback.
    let destination = to.verified_fd()?;
    let source_parent = from.verified_fd()?;
    copy_source_at(&source_parent, &name, source)?;
    rename_no_replace_between(&source_parent, &name, &destination, &name)?;

    // A bind mount can report the same device but return EXDEV (handled by
    // the syscall wrapper); we never fall back to copy+unlink. Rename changes
    // ctime, so observe the new inode stamp and exact OS name for the model.
    let observed = (|| {
        let known = captured.metadata().ok()?;
        let target = open_child(&destination, &name, libc::O_PATH).ok()?;
        let meta = target.metadata().ok()?;
        if !meta.is_file()
            || Identity::of(&meta) != Identity::of(&known)
            || Identity::of(&known) != source.stamp.identity
        {
            return None;
        }
        Source::in_directory(to, source.name.clone(), &meta).ok()
    })();
    let changed = ChangedEntry {
        name: source.name.to_string_lossy().into_owned(),
        source: observed,
    };
    Ok((Outcome::Moved, Some(changed)))
}

fn rename_no_replace_between(
    from: &File,
    old: &CString,
    to: &File,
    new: &CString,
) -> Result<(), Outcome> {
    // No destination is ever overwritten, including on a filesystem that
    // does not implement RENAME_NOREPLACE (then we decline the operation).
    // SAFETY: valid pinned directory descriptors and single NUL-terminated
    // components. Source-path identity is checked by the caller.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            from.as_raw_fd(),
            old.as_ptr(),
            to.as_raw_fd(),
            new.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::ENOENT) => Err(Outcome::SourceChanged),
            Some(libc::EXDEV) => Err(Outcome::CrossDevice),
            Some(libc::EINVAL) => Err(Outcome::Unsupported),
            _ => Err(status(&err)),
        }
    }
}

#[derive(Debug)]
pub struct ChangedEntry {
    pub name: String,
    pub source: Option<Source>,
}

fn changed_entry(
    directory: &Directory,
    fd: &File,
    name: String,
    is_folder: bool,
    constraint: Option<Identity>,
) -> ChangedEntry {
    let source = (|| {
        let key = entered_name(&name).ok()?;
        let pin = open_child(fd, &key, libc::O_PATH).ok()?;
        let meta = pin.metadata().ok()?;
        if meta.is_dir() != is_folder || constraint.is_some_and(|id| Identity::of(&meta) != id) {
            return None;
        }
        Source::in_directory(directory, name.clone().into(), &meta).ok()
    })();
    ChangedEntry { name, source }
}

pub const MAX_COPY_FILES: usize = 64;
pub const MAX_COPY_FILES_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug)]
pub struct CopyFileResult {
    pub name: OsString,
    pub outcome: Outcome,
    pub changed: Option<ChangedEntry>,
}

fn validate_copy_group(
    from: &Directory,
    sources: &[Source],
    to: &Directory,
) -> Result<u64, Outcome> {
    if from.root != to.root
        || from.identity == to.identity
        || !(2..=MAX_COPY_FILES).contains(&sources.len())
    {
        return Err(Outcome::Refused);
    }
    let mut total = 0_u64;
    let mut seen = HashSet::with_capacity(sources.len());
    for source in sources {
        if source.parent != from.identity
            || !source.can_copy_file()
            || component(source.key()).is_err()
            || !seen.insert(source.key())
        {
            return Err(Outcome::Refused);
        }
        total = total.checked_add(source.size()).ok_or(Outcome::Refused)?;
        if total > MAX_COPY_FILES_BYTES {
            return Err(Outcome::Refused);
        }
    }
    Ok(total)
}

#[cfg(test)]
fn copy_files(
    from: &Directory,
    sources: Vec<Source>,
    to: &Directory,
    mut before_file: impl FnMut(usize),
) -> Result<Vec<CopyFileResult>, Outcome> {
    validate_copy_group(from, &sources, to)?;
    Ok(sources
        .into_iter()
        .enumerate()
        .map(|(index, source)| {
            before_file(index);
            let (outcome, changed) = match copy_file(from, &source, to) {
                Ok(entry) => (Outcome::Copied, Some(entry)),
                Err(outcome) => (outcome, None),
            };
            CopyFileResult {
                name: source.name,
                outcome,
                changed,
            }
        })
        .collect())
}

/// A single-use continuation, returned by exactly one worker reply and
/// moved into exactly one subsequent request. It does not hold file FDs.
#[derive(Debug)]
pub struct CopyGroup {
    from: Directory,
    sources: Vec<Source>,
    to: Directory,
    completed: usize,
    conflict: bool,
    committed_bytes: u64,
    total_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyGroupChoice {
    Next,
    Skip,
    KeepBoth,
    Stop,
}

const MAX_KEEP_BOTH: usize = 32;
const MAX_FILENAME_BYTES: usize = 255;

fn keep_both_name(raw: &OsStr, attempt: usize) -> Result<OsString, Outcome> {
    use std::os::unix::ffi::OsStringExt;
    let bytes = raw.as_bytes();
    let split = bytes
        .iter()
        .rposition(|&c| c == b'.')
        .filter(|&at| at > 0 && at + 1 < bytes.len())
        .unwrap_or(bytes.len());
    let (base, extension) = bytes.split_at(split);
    let suffix = if attempt == 1 {
        " copy".to_owned()
    } else {
        format!(" copy {attempt}")
    };
    let available = MAX_FILENAME_BYTES
        .checked_sub(extension.len() + suffix.len())
        .filter(|&n| n != 0)
        .ok_or(Outcome::InvalidName)?;
    let mut base_len = available.min(base.len());
    if let Ok(base) = std::str::from_utf8(base) {
        while !base.is_char_boundary(base_len) {
            base_len -= 1;
        }
    }
    if base_len == 0 {
        return Err(Outcome::InvalidName);
    }
    let mut output = base[..base_len].to_vec();
    output.extend(suffix.as_bytes());
    output.extend(extension);
    let output = OsString::from_vec(output);
    component(&output)?;
    Ok(output)
}

/// Worker-owned sample. Bytes measured in the private staging inode are
/// provisional until the atomic publication completes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CopyByteProgress {
    pub token: u64,
    pub file_name: OsString,
    pub file_bytes: u64,
    pub file_total: u64,
    pub group_bytes: u64,
    pub group_total: u64,
}

struct ByteSample<'a> {
    name: &'a OsStr,
    file_bytes: u64,
    file_total: u64,
    group_bytes: u64,
    group_total: u64,
}

impl CopyGroup {
    fn step(mut self, choice: CopyGroupChoice, progress: &mut dyn FnMut(ByteSample<'_>)) -> Reply {
        let mut reply = Reply::plain(Outcome::Copied);
        reply.copy_total = self.sources.len();
        reply.copy_completed = self.completed;
        reply.copy_group_bytes = self.committed_bytes;
        reply.copy_group_total_bytes = self.total_bytes;
        if choice == CopyGroupChoice::Stop {
            reply.copy_stopped = true;
            return reply;
        }
        let source = &self.sources[self.completed];
        let mut publish_bytes = |file_bytes| {
            progress(ByteSample {
                name: source.key(),
                file_bytes,
                file_total: source.size(),
                group_bytes: self.committed_bytes + file_bytes,
                group_total: self.total_bytes,
            })
        };
        let attempt = match (self.conflict, choice) {
            (false, CopyGroupChoice::Next) => copy_file_with_names(
                &self.from,
                source,
                &self.to,
                std::iter::once(Ok(source.name.clone())),
                || {},
                &mut publish_bytes,
            ),
            (true, CopyGroupChoice::KeepBoth) => copy_file_with_names(
                &self.from,
                source,
                &self.to,
                (1..=MAX_KEEP_BOTH)
                    .map(|attempt| keep_both_name(source.key(), attempt))
                    .filter(|candidate| match candidate {
                        Ok(candidate) => !self.sources[self.completed + 1..]
                            .iter()
                            .any(|future| future.key() == candidate),
                        Err(_) => true,
                    }),
                || {},
                &mut publish_bytes,
            )
            .map_err(|error| {
                if error == Outcome::AlreadyExists {
                    Outcome::NameExhausted
                } else {
                    error
                }
            }),
            (true, CopyGroupChoice::Skip) => Err(Outcome::AlreadyExists),
            _ => {
                reply.outcome = Outcome::Refused;
                if self.conflict {
                    reply.copy_conflict = Some(source.name.clone());
                }
                reply.copy_group = Some(self);
                return reply;
            }
        };
        if matches!(attempt, Err(Outcome::AlreadyExists)) && choice == CopyGroupChoice::Next {
            self.conflict = true;
            reply.copy_conflict = Some(source.name.clone());
            reply.copy_group = Some(self);
            return reply;
        }
        let (outcome, changed) = match attempt {
            Ok(entry) => (Outcome::Copied, Some(entry)),
            Err(error) => (error, None),
        };
        if outcome == Outcome::Copied {
            self.committed_bytes += source.size();
            reply.copy_group_bytes = self.committed_bytes;
        }
        reply.copy_results.push(CopyFileResult {
            name: source.name.clone(),
            outcome,
            changed,
        });
        self.completed += 1;
        self.conflict = false;
        reply.copy_completed = self.completed;
        if self.completed < reply.copy_total {
            reply.copy_group = Some(self);
        }
        reply
    }
}

#[derive(Debug)]
pub struct Reply {
    pub batch_done: usize,
    pub batch_published: Vec<Published>,
    pub outcome: Outcome,
    pub changed: Option<ChangedEntry>,
    /// Authoritative item results when the operation accepted a CopyFiles job.
    pub copy_results: Vec<CopyFileResult>,
    pub copy_group: Option<CopyGroup>,
    pub copy_conflict: Option<OsString>,
    pub copy_completed: usize,
    pub copy_total: usize,
    pub copy_group_bytes: u64,
    pub copy_group_total_bytes: u64,
    pub copy_stopped: bool,
    pub trash: Option<TrashListing>,
    pub trash_empty: Option<EmptyTrashReport>,
    pub restored_to: Option<Directory>,
}

impl Reply {
    fn plain(outcome: Outcome) -> Self {
        Self {
            batch_done: 0,
            batch_published: Vec::new(),
            outcome,
            changed: None,
            copy_results: Vec::new(),
            copy_group: None,
            copy_conflict: None,
            copy_completed: 0,
            copy_total: 0,
            copy_group_bytes: 0,
            copy_group_total_bytes: 0,
            copy_stopped: false,
            trash: None,
            trash_empty: None,
            restored_to: None,
        }
    }
}

#[cfg(test)]
fn run_operation(operation: Operation) -> Reply {
    run_operation_with_progress(operation, &mut |_| {})
}

fn run_operation_with_progress(
    operation: Operation,
    progress: &mut dyn FnMut(ByteSample<'_>),
) -> Reply {
    let mut trash = None;
    #[cfg(test)]
    let mut copy_results = Vec::new();
    let mut restored_to = None;
    let result = match operation {
        Operation::ExtractZip { directory, source } => {
            folder_copy::extract_archive(&directory, &source)
                .map(|(status, entry)| (status, Some(entry)))
        }
        Operation::FileBatch(batch) => return batch.execute(),
        Operation::DropFiles(request) => return request.execute(),
        Operation::TrashFile { from, source } => {
            trash::move_to_trash(&from, &source).map(|()| (Outcome::Trashed, None))
        }
        Operation::EmptyTrash { root, confirmed } => {
            let report = trash::empty(&root, &confirmed);
            let mut reply = Reply::plain(report.failure.unwrap_or(Outcome::Trashed));
            reply.trash_empty = Some(report);
            return reply;
        }
        Operation::RestoreTrash { root, entry } => {
            trash::restore(&root, &entry).map(|(directory, entry)| {
                restored_to = Some(directory);
                (Outcome::Restored, Some(entry))
            })
        }
        Operation::ListTrash { root } => trash::list(&root).map(|listing| {
            trash = Some(listing);
            (Outcome::TrashListed, None)
        }),
        Operation::MoveFile { from, source, to } => move_file(&from, &source, &to),
        Operation::StartCopyGroup { from, sources, to } => {
            return match validate_copy_group(&from, &sources, &to) {
                Ok(total_bytes) => CopyGroup {
                    from,
                    sources,
                    to,
                    completed: 0,
                    conflict: false,
                    committed_bytes: 0,
                    total_bytes,
                }
                .step(CopyGroupChoice::Next, progress),
                Err(error) => Reply::plain(error),
            };
        }
        Operation::ContinueCopyGroup { group, choice } => return group.step(choice, progress),
        #[cfg(test)]
        Operation::CopyFiles { from, sources, to } => {
            copy_files(&from, sources, &to, |_| {}).map(|results| {
                copy_results = results;
                (Outcome::Copied, None)
            })
        }
        Operation::CopyFolder { from, source, to } => folder_copy::copy_folder(&from, &source, &to)
            .map(|entry| (Outcome::Copied, Some(entry))),
        Operation::CopyFile { from, source, to } => {
            copy_file(&from, &source, &to).map(|entry| (Outcome::Copied, Some(entry)))
        }
        Operation::NewDefaultFolder { directory } => {
            create_default(&directory).map(|created| (Outcome::Created, Some(created)))
        }
        #[cfg(test)]
        Operation::NewFolder { directory, name } => (|| {
            let key = entered_name(&name)?;
            let fd = directory.verified_fd()?;
            create_at(&fd, &key)?;
            Ok((
                Outcome::Created,
                Some(changed_entry(&directory, &fd, name, true, None)),
            ))
        })(),
        Operation::Rename {
            directory,
            source,
            name,
        } => rename(&directory, &source, &name).map(|outcome| {
            let entry = if outcome == Outcome::Renamed {
                directory.verified_fd().ok().map(|fd| {
                    changed_entry(
                        &directory,
                        &fd,
                        name,
                        source.stamp.mode_type == libc::S_IFDIR,
                        Some(source.stamp.identity),
                    )
                })
            } else {
                None
            };
            (outcome, entry)
        }),
    };
    let (outcome, changed) = result.unwrap_or_else(|error| (error, None));
    Reply {
        outcome,
        changed,
        #[cfg(test)]
        copy_results,
        trash,
        restored_to,
        ..Reply::plain(outcome)
    }
}

/// Synchronous fixture interface. The live event loop calls the worker.
#[cfg(test)]
pub fn execute(operation: Operation) -> Outcome {
    run_operation(operation).outcome
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct FolderCopyRecovery {
    pub removed: usize,
    pub busy: bool,
}

/// Run only on a background worker for an authorized observed location.
pub fn recover_folder_copies(directory: &Directory) -> Result<FolderCopyRecovery, Outcome> {
    folder_copy::recover(directory)
}

/// A single outstanding operation with a pollable reply; no launch until
/// the consumer explicitly sends its approved mutation.
pub struct Worker {
    incoming: mpsc::SyncSender<(u64, Operation)>,
    results: mpsc::Receiver<(u64, Reply)>,
    notify: UnixStream,
    progress: Arc<Mutex<Option<CopyByteProgress>>>,
    busy: bool,
}

const COPY_PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

fn progress_due(last: Option<Instant>, now: Instant, bytes: u64, total: u64) -> bool {
    bytes == total
        || last.is_none_or(|last| now.saturating_duration_since(last) >= COPY_PROGRESS_INTERVAL)
}

fn notify_worker(notify: &mut UnixStream) -> io::Result<()> {
    notify.write_all(&[1]).or_else(|err| {
        if err.kind() == io::ErrorKind::WouldBlock {
            Ok(())
        } else {
            Err(err)
        }
    })
}

impl Worker {
    pub fn start() -> io::Result<Self> {
        let (notify, mut notify_tx) = UnixStream::pair()?;
        notify.set_nonblocking(true)?;
        notify_tx.set_nonblocking(true)?;
        let (incoming, jobs) = mpsc::sync_channel(1);
        let (results_tx, results) = mpsc::sync_channel(1);
        let progress = Arc::new(Mutex::new(None));
        let latest = Arc::clone(&progress);
        thread::Builder::new()
            .name("veyra-file-operations".into())
            .spawn(move || {
                while let Ok((token, operation)) = jobs.recv() {
                    let mut last_update = None;
                    let outcome = run_operation_with_progress(operation, &mut |sample| {
                        let now = Instant::now();
                        if !progress_due(last_update, now, sample.file_bytes, sample.file_total) {
                            return;
                        }
                        {
                            let mut progress = latest.lock().unwrap_or_else(|e| e.into_inner());
                            *progress = Some(CopyByteProgress {
                                token,
                                file_name: sample.name.to_os_string(),
                                file_bytes: sample.file_bytes,
                                file_total: sample.file_total,
                                group_bytes: sample.group_bytes,
                                group_total: sample.group_total,
                            });
                        }
                        last_update = Some(now);
                        // WouldBlock already means the event loop has a
                        // pending wake. It isn't a failed delivery.
                        let _ = notify_worker(&mut notify_tx);
                    });
                    if results_tx.send((token, outcome)).is_err()
                        || notify_worker(&mut notify_tx).is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            incoming,
            results,
            notify,
            progress,
            busy: false,
        })
    }

    pub fn fd(&self) -> i32 {
        self.notify.as_raw_fd()
    }

    /// Latest coalesced progress for the current token, if staging started.
    pub fn copy_progress(&self) -> Option<CopyByteProgress> {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn request(&mut self, token: u64, operation: Operation) -> Result<(), Outcome> {
        if self.busy {
            return Err(Outcome::Busy);
        }
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.incoming
            .try_send((token, operation))
            .map_err(|err| match err {
                mpsc::TrySendError::Full(_) => Outcome::Busy,
                mpsc::TrySendError::Disconnected(_) => Outcome::Failed,
            })?;
        self.busy = true;
        Ok(())
    }

    #[cfg(test)]
    pub fn take(&mut self) -> Option<(u64, Outcome)> {
        self.take_reply()
            .map(|(token, reply)| (token, reply.outcome))
    }

    pub fn take_reply(&mut self) -> Option<(u64, Reply)> {
        let mut bytes = [0; 4];
        while self.notify.read(&mut bytes).is_ok_and(|n| n != 0) {}
        let result = self.results.try_recv().ok()?;
        self.busy = false;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, DirBuilder},
        os::unix::{
            ffi::OsStringExt,
            fs::{DirBuilderExt, symlink},
        },
        sync::{
            Arc, Barrier,
            atomic::{AtomicU64, Ordering},
        },
    };

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir()
                    .join(format!("veyra-file-ops-{}-{suffix}", std::process::id()));
                match DirBuilder::new().mode(0o700).create(&path) {
                    Ok(()) => return Self(path),
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("create isolated Veyra operation test fixture: {err}"),
                }
            }
        }
        fn directory(&self) -> Directory {
            Directory::inspect(self.0.clone(), vec![]).unwrap()
        }
        fn contents(&self, name: &OsStr) -> Vec<u8> {
            fs::read(self.0.join(name)).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn source(directory: &Directory, parent: &Path, name: &OsStr) -> Source {
        let metadata = fs::symlink_metadata(parent.join(name)).unwrap();
        Source::in_directory(directory, name.to_os_string(), &metadata).unwrap()
    }

    fn folder(directory: &Directory, name: &str) -> Operation {
        Operation::NewFolder {
            directory: directory.clone(),
            name: name.into(),
        }
    }

    fn move_to(directory: &Directory, source: Source, name: &str) -> Operation {
        Operation::Rename {
            directory: directory.clone(),
            source,
            name: name.into(),
        }
    }

    fn paste(from: &Directory, source: Source, to: &Directory) -> Operation {
        Operation::CopyFile {
            from: from.clone(),
            source,
            to: to.clone(),
        }
    }

    fn copy_scratch(workspace: &Scratch) -> (Scratch, Scratch, Directory, Directory) {
        let from = Scratch(workspace.0.join("source"));
        let to = Scratch(workspace.0.join("target"));
        fs::create_dir(&from.0).unwrap();
        fs::create_dir(&to.0).unwrap();
        let input = Directory::inspect(workspace.0.clone(), vec!["source".into()]).unwrap();
        let output = Directory::inspect(workspace.0.clone(), vec!["target".into()]).unwrap();
        (from, to, input, output)
    }

    #[test]
    fn copy_preserves_empty_and_odd_raw_names_and_publishes_private_complete_data() {
        use std::os::unix::fs::PermissionsExt;
        let workspace = Scratch::new();
        let (from, to, input, output) = copy_scratch(&workspace);
        let odd = OsString::from_vec(b"  odd-\xff name ; script.sh  ".to_vec());
        let mut data: Vec<u8> = (0..200_000).map(|x| (x % 251) as u8).collect();
        data[..9].copy_from_slice(b"#!/bin/sh");
        for (name, bytes) in [
            (odd, data.as_slice()),
            (OsString::from("empty"), b"".as_slice()),
        ] {
            let original = from.0.join(&name);
            let copy = to.0.join(&name);
            fs::write(&original, bytes).unwrap();
            fs::set_permissions(&original, fs::Permissions::from_mode(0o700)).unwrap();
            let before = fs::metadata(&original).unwrap();
            let observed = source(&input, &from.0, &name);
            assert!(observed.can_copy_file());
            assert!(
                !copy.exists(),
                "observing a clipboard source must not write at destination"
            );
            let reply = run_operation(paste(&input, observed, &output));
            assert_eq!(reply.outcome, Outcome::Copied);
            let pasted = reply.changed.and_then(|c| c.source).unwrap();
            assert_eq!(pasted.key(), &name);
            assert_eq!(pasted.size(), bytes.len() as u64);
            let copied_meta = fs::metadata(&copy).unwrap();
            assert_eq!(copied_meta.mode() & !0o600, libc::S_IFREG);
            assert_ne!(Identity::of(&copied_meta), Identity::of(&before));
            assert_eq!(fs::read(&copy).unwrap(), bytes);
            let after = fs::metadata(&original).unwrap();
            // atime is optional metadata managed by the kernel if the
            // best-effort O_NOATIME open is disallowed on a volume.
            assert_eq!(
                FileStamp::regular_or_folder(&after),
                FileStamp::regular_or_folder(&before)
            );
            assert_eq!(fs::read(&original).unwrap(), bytes);
        }
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 2);
    }

    #[test]
    fn copy_refuses_changed_source_target_links_and_replaced_destination() {
        let workspace = Scratch::new();
        let (from, to, input, output) = copy_scratch(&workspace);
        let name = OsStr::new("test.bin");
        fs::write(from.0.join(name), b"1234").unwrap();
        let observed = source(&input, &from.0, name);
        fs::write(from.0.join(name), b"4321").unwrap();
        assert_eq!(
            execute(paste(&input, observed, &output)),
            Outcome::SourceChanged
        );
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 0);
        let observed = source(&input, &from.0, name);
        symlink(to.0.join("nonexistent"), to.0.join(name)).unwrap();
        assert_eq!(
            execute(paste(&input, observed.clone(), &output)),
            Outcome::AlreadyExists
        );
        assert!(fs::symlink_metadata(to.0.join(name)).unwrap().is_symlink());
        assert!(!to.0.join("nonexistent").exists());
        fs::remove_file(to.0.join(name)).unwrap();
        fs::remove_file(from.0.join(name)).unwrap();
        symlink(to.0.join("nonexistent"), from.0.join(name)).unwrap();
        assert_eq!(execute(paste(&input, observed, &output)), Outcome::Refused);
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 0);

        let src_name = OsStr::new("ordinary");
        fs::write(from.0.join(src_name), b"cannot enter replacement dir").unwrap();
        fs::create_dir(to.0.join("target")).unwrap();
        let target_dir =
            Directory::inspect(workspace.0.clone(), vec!["target".into(), "target".into()])
                .unwrap();
        fs::rename(to.0.join("target"), to.0.join("moved")).unwrap();
        fs::create_dir(to.0.join("target")).unwrap();
        let observation = source(&input, &from.0, src_name);
        let separate = Scratch::new();
        assert_eq!(
            execute(paste(&input, observation.clone(), &separate.directory())),
            Outcome::Refused
        );
        assert_eq!(fs::read_dir(&separate.0).unwrap().count(), 0);
        let fifo_path = from.0.join("fifo");
        let fifo = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid argv and disposable fixture path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(
            Source::in_directory(
                &input,
                "fifo".into(),
                &fs::symlink_metadata(&fifo_path).unwrap()
            )
            .unwrap_err(),
            Outcome::Refused
        );
        assert_eq!(
            execute(paste(&input, observation, &target_dir)),
            Outcome::DirectoryChanged
        );
        assert_eq!(fs::read_dir(to.0.join("target")).unwrap().count(), 0);
        assert_eq!(fs::read_dir(to.0.join("moved")).unwrap().count(), 0);
    }

    #[test]
    fn competing_copies_publish_one_complete_file_and_leave_no_staging_names() {
        let workspace = Scratch::new();
        let (from, to, input, output) = copy_scratch(&workspace);
        let name = OsStr::new("race.bin");
        let data: Vec<u8> = (0..450_000).map(|x| (x % 211) as u8).collect();
        fs::write(from.0.join(name), &data).unwrap();
        let selected = source(&input, &from.0, name);
        assert_eq!(
            execute(paste(&input, selected.clone(), &input)),
            Outcome::AlreadyExists
        );
        let barrier = Barrier::new(3);
        let results = thread::scope(|scope| {
            let job = || {
                barrier.wait();
                execute(paste(&input, selected.clone(), &output))
            };
            let a = scope.spawn(job);
            let b = scope.spawn(job);
            barrier.wait();
            let target = to.0.join(name);
            // If a name appears before both workers return, it already refers
            // to the complete bytes, never to a partly written file.
            for _ in 0..256 {
                if let Ok(bytes) = fs::read(&target) {
                    assert_eq!(bytes, data);
                    break;
                }
                thread::yield_now();
            }
            [a.join().unwrap(), b.join().unwrap()]
        });
        assert!(results.contains(&Outcome::Copied));
        assert!(results.contains(&Outcome::AlreadyExists));
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 1);
        assert_eq!(to.contents(name), data);
        assert_eq!(from.contents(name), data);
    }

    fn relocate(from: &Directory, source: Source, to: &Directory) -> Operation {
        Operation::MoveFile {
            from: from.clone(),
            source,
            to: to.clone(),
        }
    }

    #[test]
    fn move_preserves_inode_exact_os_name_and_mode_and_does_nothing_in_same_directory() {
        use std::os::unix::fs::PermissionsExt;
        let workspace = Scratch::new();
        let (from, to, input, output) = copy_scratch(&workspace);
        let name = OsString::from_vec(b"  raw-\xff .bin".to_vec());
        let original = from.0.join(&name);
        fs::write(&original, b"same ordinary file, not a copy").unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o640)).unwrap();
        let before = fs::metadata(&original).unwrap();
        let selected = source(&input, &from.0, &name);
        let unchanged = run_operation(relocate(&input, selected.clone(), &input));
        assert_eq!(unchanged.outcome, Outcome::Unchanged);
        assert!(unchanged.changed.is_none());
        assert_eq!(selected, source(&input, &from.0, &name));
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 0);
        let moved = run_operation(relocate(&input, selected, &output));
        assert_eq!(moved.outcome, Outcome::Moved);
        let observed = moved.changed.and_then(|e| e.source).unwrap();
        assert_eq!(observed.key(), &name);
        assert_eq!(observed.size(), before.len());
        assert_eq!(observed, source(&output, &to.0, &name));
        assert!(!original.exists());
        let after = fs::metadata(to.0.join(&name)).unwrap();
        assert_eq!(Identity::of(&before), Identity::of(&after));
        assert_eq!(before.mode(), after.mode());
        assert_eq!(to.contents(&name), b"same ordinary file, not a copy");
    }

    #[test]
    fn move_refuses_collision_links_stale_source_and_directories() {
        let workspace = Scratch::new();
        let (from, to, input, output) = copy_scratch(&workspace);
        let name = OsStr::new("file");
        fs::write(from.0.join(name), b"original").unwrap();
        fs::write(to.0.join(name), b"existing").unwrap();
        let copied = source(&input, &from.0, name);
        assert_eq!(
            execute(relocate(&input, copied.clone(), &output)),
            Outcome::AlreadyExists
        );
        assert_eq!(to.contents(name), b"existing");
        assert_eq!(from.contents(name), b"original");
        fs::remove_file(to.0.join(name)).unwrap();
        symlink(to.0.join("missing"), to.0.join(name)).unwrap();
        assert_eq!(
            execute(relocate(&input, copied.clone(), &output)),
            Outcome::AlreadyExists
        );
        assert!(fs::symlink_metadata(to.0.join(name)).unwrap().is_symlink());
        fs::remove_file(to.0.join(name)).unwrap();
        fs::write(from.0.join(name), b"modified").unwrap();
        assert_eq!(
            execute(relocate(&input, copied, &output)),
            Outcome::SourceChanged
        );
        let fresh = source(&input, &from.0, name);
        fs::rename(from.0.join(name), from.0.join("saved")).unwrap();
        symlink(from.0.join("saved"), from.0.join(name)).unwrap();
        assert_eq!(execute(relocate(&input, fresh, &output)), Outcome::Refused);
        assert_eq!(from.contents("saved".as_ref()), b"modified");
        fs::create_dir(from.0.join("folder")).unwrap();
        let folder = source(&input, &from.0, "folder".as_ref());
        assert_eq!(execute(relocate(&input, folder, &output)), Outcome::Refused);
        assert!(from.0.join("folder").is_dir());
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 0);
    }

    #[test]
    fn competing_moves_only_move_one_inode_and_leave_the_loser_untouched() {
        let workspace = Scratch::new();
        let (from, to, input, output) = copy_scratch(&workspace);
        let other = workspace.0.join("other");
        fs::create_dir(&other).unwrap();
        let other_directory =
            Directory::inspect(workspace.0.clone(), vec!["other".into()]).unwrap();
        let name = OsStr::new("race.bin");
        fs::write(from.0.join(name), b"first").unwrap();
        fs::write(other.join(name), b"second").unwrap();
        let first = source(&input, &from.0, name);
        let second = source(&other_directory, &other, name);
        let barrier = Barrier::new(3);
        let outcomes = thread::scope(|scope| {
            let left = scope.spawn(|| {
                barrier.wait();
                execute(relocate(&input, first.clone(), &output))
            });
            let right = scope.spawn(|| {
                barrier.wait();
                execute(relocate(&other_directory, second.clone(), &output))
            });
            barrier.wait();
            [left.join().unwrap(), right.join().unwrap()]
        });
        let final_identity = Identity::of(&fs::metadata(to.0.join(name)).unwrap());
        if outcomes[0] == Outcome::Moved {
            assert_eq!(outcomes[1], Outcome::AlreadyExists);
            assert_eq!(final_identity, first.stamp.identity);
            assert_eq!(to.contents(name), b"first");
            assert_eq!(fs::read(other.join(name)).unwrap(), b"second");
            assert!(!from.0.join(name).exists());
        } else {
            assert_eq!(outcomes, [Outcome::AlreadyExists, Outcome::Moved]);
            assert_eq!(final_identity, second.stamp.identity);
            assert_eq!(to.contents(name), b"second");
            assert_eq!(from.contents(name), b"first");
            assert!(!other.join(name).exists());
        }
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 1);
    }

    #[test]
    fn move_refuses_cross_device_between_two_existing_scratch_mounts() {
        let Ok(from) = tempfile::Builder::new()
            .prefix("veyra-move-")
            .tempdir_in("/tmp")
        else {
            return;
        };
        let Ok(to) = tempfile::Builder::new()
            .prefix("veyra-move-")
            .tempdir_in("/var/tmp")
        else {
            return;
        };
        // Shared authorized root for this test, but both actual paths are
        // unique disposable subdirectories, never the mount roots themselves.
        let observed = |path: &Path| {
            Directory::inspect(
                PathBuf::from("/"),
                path.strip_prefix("/")
                    .unwrap()
                    .iter()
                    .map(OsStr::to_os_string)
                    .collect(),
            )
            .unwrap()
        };
        let input = observed(from.path());
        let output = observed(to.path());
        if input.identity.dev == output.identity.dev {
            eprintln!("cross-device fixture skipped: /tmp and /var/tmp share one device");
            return;
        }
        let name = OsStr::new("example");
        fs::write(from.path().join(name), b"no fallback copy").unwrap();
        let captured = source(&input, from.path(), name);
        assert_eq!(
            execute(relocate(&input, captured.clone(), &output)),
            Outcome::CrossDevice
        );
        assert_eq!(source(&input, from.path(), name), captured);
        assert_eq!(
            fs::read(from.path().join(name)).unwrap(),
            b"no fallback copy"
        );
        assert_eq!(fs::read_dir(to.path()).unwrap().count(), 0);
        eprintln!("cross-device refusal exercised on distinct temporary mounts");
    }

    #[test]
    fn creates_exact_entered_name_and_declines_existing_entries() {
        let temp = Scratch::new();
        let directory = temp.directory();
        let name = "  Моя папка  ";
        assert_eq!(execute(folder(&directory, name)), Outcome::Created);
        assert!(temp.0.join(name).is_dir());
        assert!(!temp.0.join("Моя папка").exists());
        assert_eq!(execute(folder(&directory, name)), Outcome::AlreadyExists);
        fs::write(temp.0.join("existing"), b"unchanged").unwrap();
        assert_eq!(
            execute(folder(&directory, "existing")),
            Outcome::AlreadyExists
        );
        assert_eq!(temp.contents(OsStr::new("existing")), b"unchanged");
    }

    #[test]
    fn names_are_single_visible_components_never_traversals_or_controls() {
        let temp = Scratch::new();
        let directory = temp.directory();
        for bad in [
            "",
            " ",
            ".",
            "..",
            ".hidden",
            "../child",
            "some/child",
            "/root",
            "x\0y",
            "x\ny",
            "x\u{7f}y",
            &"é".repeat(128),
        ] {
            assert_eq!(
                execute(folder(&directory, bad)),
                Outcome::InvalidName,
                "{bad:?}"
            );
        }
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
        assert_eq!(
            Directory::inspect(temp.0.clone(), vec![OsString::from("..")]).unwrap_err(),
            Outcome::Refused,
        );
    }

    #[test]
    fn renames_exact_model_bytes_and_keeps_existing_target_and_source_on_collision() {
        let temp = Scratch::new();
        let dir = temp.directory();
        let original = OsString::from_vec(b"report-\xff.txt".to_vec());
        fs::write(temp.0.join(&original), b"original data").unwrap();
        fs::write(temp.0.join("keep.txt"), b"do not replace").unwrap();
        let captured = source(&dir, &temp.0, &original);
        assert_eq!(
            execute(move_to(&dir, captured.clone(), "keep.txt")),
            Outcome::AlreadyExists
        );
        assert_eq!(
            execute(move_to(&dir, captured.clone(), "../keep.txt")),
            Outcome::InvalidName
        );
        assert_eq!(temp.contents(&original), b"original data");
        assert_eq!(temp.contents(OsStr::new("keep.txt")), b"do not replace");
        assert_eq!(
            execute(move_to(&dir, captured, "Отчёт 2026.txt")),
            Outcome::Renamed
        );
        assert!(!temp.0.join(original).exists());
        assert_eq!(
            temp.contents(OsStr::new("Отчёт 2026.txt")),
            b"original data"
        );
        assert_eq!(
            execute(move_to(
                &dir,
                source(&dir, &temp.0, OsStr::new("Отчёт 2026.txt")),
                "Отчёт 2026.txt"
            )),
            Outcome::Unchanged
        );
    }

    #[test]
    fn folder_move_keeps_children_and_declines_other_parent_and_symlinks() {
        let temp = Scratch::new();
        let outer = temp.directory();
        fs::create_dir(temp.0.join("A")).unwrap();
        fs::write(temp.0.join("A/content.txt"), b"child").unwrap();
        fs::create_dir(temp.0.join("B")).unwrap();
        let inner = Directory::inspect(temp.0.clone(), vec!["B".into()]).unwrap();
        let a = source(&outer, &temp.0, "A".as_ref());
        assert_eq!(
            execute(move_to(&inner, a.clone(), "C")),
            Outcome::SourceChanged
        );
        symlink(temp.0.join("A"), temp.0.join("link")).unwrap();
        let link_meta = fs::symlink_metadata(temp.0.join("link")).unwrap();
        assert_eq!(
            Source::in_directory(&outer, "link".into(), &link_meta).unwrap_err(),
            Outcome::Refused
        );
        assert_eq!(
            Directory::inspect(temp.0.clone(), vec!["link".into()]).unwrap_err(),
            Outcome::Refused
        );
        assert_eq!(execute(move_to(&outer, a, "link")), Outcome::AlreadyExists);
        assert_eq!(
            execute(move_to(
                &outer,
                source(&outer, &temp.0, "A".as_ref()),
                "Папка"
            )),
            Outcome::Renamed
        );
        assert_eq!(temp.contents(OsStr::new("Папка/content.txt")), b"child");
        assert!(
            fs::symlink_metadata(temp.0.join("link"))
                .unwrap()
                .is_symlink()
        );
    }

    #[test]
    fn replaced_source_and_replaced_directory_are_not_mutated() {
        let temp = Scratch::new();
        let root = temp.directory();
        fs::write(temp.0.join("old"), b"original").unwrap();
        let original = source(&root, &temp.0, "old".as_ref());
        fs::rename(temp.0.join("old"), temp.0.join("saved")).unwrap();
        fs::write(temp.0.join("old"), b"replacement").unwrap();
        assert_eq!(
            execute(move_to(&root, original, "wrong")),
            Outcome::SourceChanged
        );
        assert!(!temp.0.join("wrong").exists());
        assert_eq!(temp.contents("old".as_ref()), b"replacement");
        assert_eq!(temp.contents("saved".as_ref()), b"original");

        fs::create_dir(temp.0.join("pane")).unwrap();
        let pane = Directory::inspect(temp.0.clone(), vec!["pane".into()]).unwrap();
        fs::rename(temp.0.join("pane"), temp.0.join("other")).unwrap();
        fs::create_dir(temp.0.join("pane")).unwrap();
        assert_eq!(execute(folder(&pane, "wrong")), Outcome::DirectoryChanged);
        assert!(!temp.0.join("pane/wrong").exists());
        assert!(!temp.0.join("other/wrong").exists());
        fs::remove_dir(temp.0.join("pane")).unwrap();
        symlink(temp.0.join("other"), temp.0.join("pane")).unwrap();
        assert_eq!(execute(folder(&pane, "wrong")), Outcome::Refused);
        assert!(!temp.0.join("other/wrong").exists());
    }

    #[test]
    fn default_folder_uses_atomic_numbered_choice_and_returns_observed_entry() {
        let temp = Scratch::new();
        let directory = temp.directory();
        fs::write(temp.0.join(DEFAULT_FOLDER_NAME), b"keep file").unwrap();
        fs::create_dir(temp.0.join(format!("{DEFAULT_FOLDER_NAME} 2"))).unwrap();
        let reply = run_operation(Operation::NewDefaultFolder { directory });
        assert_eq!(reply.outcome, Outcome::Created);
        let result = reply.changed.unwrap();
        assert_eq!(result.name, format!("{DEFAULT_FOLDER_NAME} 3"));
        assert!(result.source.is_some());
        assert!(temp.0.join(result.name).is_dir());
        assert_eq!(temp.contents(DEFAULT_FOLDER_NAME.as_ref()), b"keep file");
    }

    #[test]
    fn concurrent_renames_cannot_replace_the_winner() {
        let temp = Scratch::new();
        let directory = temp.directory();
        let barrier = Arc::new(Barrier::new(8));
        let mut operations = Vec::new();
        for index in 0..8 {
            let name = format!("source-{index}");
            fs::write(temp.0.join(&name), name.as_bytes()).unwrap();
            let captured = source(&directory, &temp.0, name.as_ref());
            let op = move_to(&directory, captured, "shared-target");
            let ready = barrier.clone();
            operations.push((
                name,
                thread::spawn(move || {
                    ready.wait();
                    execute(op)
                }),
            ));
        }
        let mut winner = None;
        for (name, result) in operations {
            match result.join().unwrap() {
                Outcome::Renamed => {
                    assert!(winner.is_none(), "more than one writer replaced target");
                    assert!(!temp.0.join(&name).exists());
                    winner = Some(name);
                }
                Outcome::AlreadyExists => assert_eq!(temp.contents(name.as_ref()), name.as_bytes()),
                result => panic!("unexpected result {result:?}"),
            }
        }
        assert_eq!(
            temp.contents("shared-target".as_ref()),
            winner.unwrap().as_bytes()
        );
    }

    #[test]
    fn future_ui_can_queue_one_operation_and_poll_result_without_blocking() {
        let temp = Scratch::new();
        let directory = temp.directory();
        let mut worker = Worker::start().unwrap();
        worker.request(17, folder(&directory, "first")).unwrap();
        assert_eq!(
            worker.request(18, folder(&directory, "unexpected")),
            Err(Outcome::Busy)
        );
        let mut fd = libc::pollfd {
            fd: worker.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: valid owned descriptor, one pollfd on stack for duration of call.
        assert_eq!(unsafe { libc::poll(&mut fd, 1, 3000) }, 1);
        assert_eq!(worker.take(), Some((17, Outcome::Created)));
        assert!(temp.0.join("first").is_dir());
        assert!(!temp.0.join("unexpected").exists());
    }

    const COPY_NS: &str = ".veyra-folder-recovery-native-v1";

    fn assert_folder_copy_count(dir: &Path, visible: usize) {
        assert_eq!(
            fs::read_dir(dir)
                .unwrap()
                .filter(|e| e.as_ref().unwrap().file_name() != COPY_NS)
                .count(),
            visible
        );
        let ns = dir.join(COPY_NS);
        if ns.exists() {
            assert_eq!(
                fs::read_dir(ns)
                    .unwrap()
                    .filter(|e| e.as_ref().unwrap().file_name() != "owner")
                    .count(),
                0
            );
        }
    }

    #[test]
    fn copy_folder_publishes_byte_exact_tree_without_partials() {
        use std::os::unix::fs::PermissionsExt;
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        let name = OsString::from_vec(b"folder-\xff".to_vec());
        let raw = OsString::from_vec(b"file-\xff".to_vec());
        let tree = from.0.join(&name);
        fs::create_dir_all(tree.join("nested/empty")).unwrap();
        fs::write(tree.join("nested").join(&raw), b"payload").unwrap();
        fs::write(tree.join(".hidden"), b"hidden").unwrap();
        let observed = source(&input, &from.0, &name);
        assert!(observed.can_copy_folder());
        let result = folder_copy::copy_folder_inner(&input, &observed, &output, || {
            assert!(!to.0.join(&name).exists());
            Ok(())
        })
        .unwrap();
        assert!(result.source.unwrap().can_copy_folder());
        let dest = to.0.join(&name);
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(dest.join("nested/empty").is_dir());
        assert_eq!(fs::read(dest.join("nested").join(raw)).unwrap(), b"payload");
        assert_eq!(fs::read(dest.join(".hidden")).unwrap(), b"hidden");
        assert_folder_copy_count(&to.0, 1);
        let reply = execute(Operation::CopyFolder {
            from: input,
            source: observed,
            to: output,
        });
        assert_eq!(reply, Outcome::AlreadyExists);
    }

    #[test]
    fn copy_folder_rejects_descendants_symlinks_and_special_files() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        let d = from.0.join("folder");
        fs::create_dir_all(d.join("child")).unwrap();
        let observed = source(&input, &from.0, OsStr::new("folder"));
        let child = Directory::inspect(
            w.0.clone(),
            vec!["source".into(), "folder".into(), "child".into()],
        )
        .unwrap();
        assert_eq!(
            folder_copy::copy_folder(&input, &observed, &child).unwrap_err(),
            Outcome::Refused
        );
        let link = d.join("child/link");
        symlink(&d, &link).unwrap();
        assert_eq!(
            folder_copy::copy_folder(&input, &observed, &output).unwrap_err(),
            Outcome::Refused
        );
        fs::remove_file(link).unwrap();
        let fifo = CString::new(d.join("child/fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: fixture-local path, unique private owner.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(
            folder_copy::copy_folder(&input, &observed, &output).unwrap_err(),
            Outcome::Refused
        );
        assert_folder_copy_count(&to.0, 0);
    }

    #[test]
    fn copy_folder_cleans_staging_on_error_and_detects_nested_mutation() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        let d = from.0.join("folder");
        fs::create_dir_all(d.join("child")).unwrap();
        let file = d.join("child/file");
        fs::write(&file, b"old").unwrap();
        let observed = source(&input, &from.0, OsStr::new("folder"));
        assert_eq!(
            folder_copy::copy_folder_inner(&input, &observed, &output, || Err(Outcome::Failed))
                .unwrap_err(),
            Outcome::Failed
        );
        assert_folder_copy_count(&to.0, 0);
        let err = folder_copy::copy_folder_inner(&input, &observed, &output, || {
            fs::write(&file, b"new and larger").unwrap();
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err, Outcome::SourceChanged);
        assert_folder_copy_count(&to.0, 0);
    }

    #[test]
    fn copy_folder_enforces_depth_and_bytes_without_publishing() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        let d = from.0.join("folder");
        let mut nested = d.clone();
        for _ in 0..33 {
            nested.push("x");
        }
        fs::create_dir_all(&nested).unwrap();
        let observed = source(&input, &from.0, OsStr::new("folder"));
        assert_eq!(
            folder_copy::copy_folder(&input, &observed, &output).unwrap_err(),
            Outcome::Refused
        );
        assert_folder_copy_count(&to.0, 0);
        fs::remove_dir_all(d.join("x")).unwrap();
        File::create(d.join("sparse"))
            .unwrap()
            .set_len(256 * 1024 * 1024 + 1)
            .unwrap();
        let observed = source(&input, &from.0, OsStr::new("folder"));
        assert_eq!(
            folder_copy::copy_folder(&input, &observed, &output).unwrap_err(),
            Outcome::Refused
        );
        assert_folder_copy_count(&to.0, 0);
    }

    #[test]
    fn copy_folder_late_collision_keeps_competing_directory() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        fs::create_dir(from.0.join("folder")).unwrap();
        fs::write(from.0.join("folder/data"), b"source").unwrap();
        let observed = source(&input, &from.0, OsStr::new("folder"));
        let err = folder_copy::copy_folder_inner(&input, &observed, &output, || {
            fs::create_dir(to.0.join("folder")).unwrap();
            fs::write(to.0.join("folder/keep"), b"competing").unwrap();
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err, Outcome::AlreadyExists);
        assert_eq!(fs::read(to.0.join("folder/keep")).unwrap(), b"competing");
        assert!(!to.0.join("folder/data").exists());
        assert_folder_copy_count(&to.0, 1);
    }

    #[test]
    fn copy_folder_cleanup_refuses_unknown_inode() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        fs::create_dir(from.0.join("folder")).unwrap();
        fs::write(from.0.join("folder/data"), b"source").unwrap();
        let observed = source(&input, &from.0, OsStr::new("folder"));
        let mut retained = None;
        let err = folder_copy::copy_folder_inner(&input, &observed, &output, || {
            let stage = fs::read_dir(to.0.join(COPY_NS))
                .unwrap()
                .find(|e| e.as_ref().unwrap().file_name() != "owner")
                .unwrap()
                .unwrap()
                .path()
                .join("tree");
            let old = fs::File::open(stage.join("data")).unwrap();
            fs::remove_file(stage.join("data")).unwrap();
            fs::write(stage.join("data"), b"foreign").unwrap();
            assert_ne!(
                old.metadata().unwrap().ino(),
                fs::metadata(stage.join("data")).unwrap().ino()
            );
            retained = Some(stage.join("data"));
            Err(Outcome::Failed)
        })
        .unwrap_err();
        assert_eq!(err, Outcome::Failed);
        assert_eq!(fs::read(retained.unwrap()).unwrap(), b"foreign");
        assert!(!to.0.join("folder").exists());
    }

    #[test]
    fn copy_folder_skips_only_proven_empty_bookkeeping() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        fs::create_dir(from.0.join("folder")).unwrap();
        fs::write(from.0.join("folder/data"), b"source").unwrap();
        let observed = source(&input, &from.0, OsStr::new("folder"));
        folder_copy::copy_folder(&input, &observed, &output).unwrap();
        let root = w.directory();
        let former_target = source(&root, &w.0, OsStr::new("target"));
        folder_copy::copy_folder(&root, &former_target, &input).unwrap();
        assert_eq!(
            fs::read(from.0.join("target/folder/data")).unwrap(),
            b"source"
        );
        assert!(!from.0.join("target").join(COPY_NS).exists());
        fs::create_dir(to.0.join(COPY_NS).join("unknown")).unwrap();
        assert!(
            folder_copy::copy_folder(&root, &source(&root, &w.0, OsStr::new("target")), &input)
                .is_err()
        );
    }

    #[test]
    fn batch_copy_continues_after_late_stale_source_and_collision_with_raw_results() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        let raw_a = OsString::from_vec(b"file-\xff".to_vec());
        let raw_b = OsString::from_vec(b"file-\xfe".to_vec());
        let stale = OsString::from("stale");
        let competing = OsString::from("competing");
        let names = [&raw_a, &stale, &competing, &raw_b];
        for n in names {
            fs::write(from.0.join(n), n.as_bytes()).unwrap();
        }
        let observations = names.iter().map(|n| source(&input, &from.0, n)).collect();
        let rows = copy_files(&input, observations, &output, |index| {
            if index == 1 {
                fs::write(from.0.join(&stale), b"replacement data").unwrap();
            }
            if index == 2 {
                fs::write(to.0.join(&competing), b"destination wins").unwrap();
            }
        })
        .unwrap();
        assert_eq!(rows.iter().map(|r| &r.name).collect::<Vec<_>>(), names);
        assert_eq!(
            rows.iter().map(|r| r.outcome).collect::<Vec<_>>(),
            [
                Outcome::Copied,
                Outcome::SourceChanged,
                Outcome::AlreadyExists,
                Outcome::Copied
            ]
        );
        assert_eq!(
            rows[0]
                .changed
                .as_ref()
                .unwrap()
                .source
                .as_ref()
                .unwrap()
                .key(),
            raw_a
        );
        assert!(rows[1].changed.is_none() && rows[2].changed.is_none());
        assert_eq!(
            rows[3]
                .changed
                .as_ref()
                .unwrap()
                .source
                .as_ref()
                .unwrap()
                .key(),
            raw_b
        );
        assert_eq!(fs::read(to.0.join(&raw_a)).unwrap(), raw_a.as_bytes());
        assert_eq!(fs::read(to.0.join(&raw_b)).unwrap(), raw_b.as_bytes());
        assert_eq!(
            fs::read(to.0.join(&competing)).unwrap(),
            b"destination wins"
        );
        assert!(!to.0.join(&stale).exists());
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 3);
    }

    #[test]
    fn batch_copy_rejects_invalid_shape_and_bounds_before_any_publication() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        fs::write(from.0.join("regular"), b"ok").unwrap();
        fs::create_dir(from.0.join("folder")).unwrap();
        let regular = source(&input, &from.0, OsStr::new("regular"));
        let folder = source(&input, &from.0, OsStr::new("folder"));
        let large = File::create(from.0.join("large")).unwrap();
        large.set_len(MAX_COPY_FILES_BYTES - 1).unwrap();
        let large = source(&input, &from.0, OsStr::new("large"));
        let many = (0..=MAX_COPY_FILES)
            .map(|i| {
                let n = format!("n_{i}");
                fs::write(from.0.join(&n), b"").unwrap();
                source(&input, &from.0, OsStr::new(&n))
            })
            .collect();
        for sources in [
            vec![],
            vec![regular.clone()],
            vec![regular.clone(), regular.clone()],
            vec![regular.clone(), folder],
            vec![regular, large],
            many,
        ] {
            let reply = run_operation(Operation::CopyFiles {
                from: input.clone(),
                sources,
                to: output.clone(),
            });
            assert_eq!(reply.outcome, Outcome::Refused);
            assert!(reply.copy_results.is_empty());
            assert_eq!(fs::read_dir(&to.0).unwrap().count(), 0);
        }
    }

    #[test]
    fn batch_copy_refuses_same_parent_without_touching_originals() {
        let w = Scratch::new();
        let (from, _, input, _) = copy_scratch(&w);
        let names = ["first", "second"];
        for name in names {
            fs::write(from.0.join(name), name.as_bytes()).unwrap();
        }
        let sources = names
            .iter()
            .map(|n| source(&input, &from.0, OsStr::new(n)))
            .collect();
        let reply = run_operation(Operation::CopyFiles {
            from: input.clone(),
            sources,
            to: input,
        });
        assert_eq!(reply.outcome, Outcome::Refused);
        assert!(reply.copy_results.is_empty());
        assert_eq!(fs::read_dir(&from.0).unwrap().count(), 2);
        for name in names {
            assert_eq!(fs::read(from.0.join(name)).unwrap(), name.as_bytes());
        }
    }

    #[test]
    fn batch_copy_submits_one_worker_job_and_returns_all_accepted_rows() {
        use std::time::{Duration, Instant};
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        for n in ["first", "second"] {
            fs::write(from.0.join(n), n.as_bytes()).unwrap();
        }
        let sources = ["first", "second"]
            .map(|n| source(&input, &from.0, OsStr::new(n)))
            .to_vec();
        let mut worker = Worker::start().unwrap();
        worker
            .request(
                42,
                Operation::CopyFiles {
                    from: input,
                    sources,
                    to: output.clone(),
                },
            )
            .unwrap();
        assert_eq!(
            worker.request(43, Operation::NewDefaultFolder { directory: output }),
            Err(Outcome::Busy)
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        let (token, reply) = loop {
            if let Some(reply) = worker.take_reply() {
                break reply;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(token, 42);
        assert_eq!(reply.outcome, Outcome::Copied);
        assert!(reply.changed.is_none());
        assert_eq!(reply.copy_results.len(), 2);
        assert!(
            reply
                .copy_results
                .iter()
                .all(|row| row.outcome == Outcome::Copied)
        );
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 2);
    }

    fn start_group(w: &Scratch, names: &[&OsStr]) -> (Scratch, Scratch, Reply) {
        let (from, to, input, output) = copy_scratch(w);
        for name in names {
            fs::write(from.0.join(name), name.as_bytes()).unwrap();
        }
        let sources = names.iter().map(|n| source(&input, &from.0, n)).collect();
        fs::write(to.0.join(names[1]), b"original destination").unwrap();
        let reply = run_operation(Operation::StartCopyGroup {
            from: input,
            sources,
            to: output,
        });
        (from, to, reply)
    }

    fn continue_group(mut prev: Reply, choice: CopyGroupChoice) -> Reply {
        run_operation(Operation::ContinueCopyGroup {
            group: prev.copy_group.take().unwrap(),
            choice,
        })
    }

    #[test]
    fn copy_group_byte_samples_measure_staged_content_without_counting_failed_files() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        let large = OsString::from_vec(b"bytes-\xff.bin".to_vec());
        let skipped = OsStr::new("skip");
        let exact = (COPY_CHUNK * 2 + 13) as u64;
        fs::write(from.0.join(&large), vec![7; exact as usize]).unwrap();
        fs::write(from.0.join(skipped), b"skip").unwrap();
        fs::write(to.0.join(skipped), b"occupied").unwrap();
        let sources = [large.as_os_str(), skipped]
            .iter()
            .map(|n| source(&input, &from.0, n))
            .collect();
        let mut samples = Vec::new();
        let first = run_operation_with_progress(
            Operation::StartCopyGroup {
                from: input,
                sources,
                to: output,
            },
            &mut |sample| {
                assert_eq!(sample.name, large);
                // Even when all bytes are staged the final name has not appeared.
                assert!(!to.0.join(&large).exists());
                assert_eq!((sample.file_total, sample.group_total), (exact, exact + 4));
                assert_eq!(sample.file_bytes, sample.group_bytes);
                samples.push(sample.file_bytes);
            },
        );
        assert_eq!(
            samples,
            [0, COPY_CHUNK as u64, (COPY_CHUNK * 2) as u64, exact]
        );
        assert_eq!(
            (first.copy_group_bytes, first.copy_group_total_bytes),
            (exact, exact + 4)
        );
        let paused = continue_group(first, CopyGroupChoice::Next);
        assert_eq!(
            (paused.copy_group_bytes, paused.copy_group_total_bytes),
            (exact, exact + 4)
        );
        let skipped = continue_group(paused, CopyGroupChoice::Skip);
        assert_eq!(
            (skipped.copy_group_bytes, skipped.copy_group_total_bytes),
            (exact, exact + 4)
        );
        assert_eq!(skipped.copy_completed, skipped.copy_total);
    }

    #[test]
    fn copy_group_progress_is_throttled_but_final_sample_is_immediate() {
        let start = Instant::now();
        assert!(progress_due(None, start, 0, 100));
        assert!(!progress_due(
            Some(start),
            start + Duration::from_millis(49),
            30,
            100
        ));
        assert!(progress_due(
            Some(start),
            start + Duration::from_millis(50),
            60,
            100
        ));
        assert!(progress_due(
            Some(start),
            start + Duration::from_millis(1),
            100,
            100
        ));
    }

    #[test]
    fn copy_group_worker_publishes_token_scoped_latest_written_bytes() {
        let w = Scratch::new();
        let (from, _to, input, output) = copy_scratch(&w);
        let names = ["first", "second"].map(OsStr::new);
        for name in names {
            fs::write(from.0.join(name), name.as_bytes()).unwrap();
        }
        let sources = names.iter().map(|n| source(&input, &from.0, n)).collect();
        let mut worker = Worker::start().unwrap();
        worker
            .request(
                42,
                Operation::StartCopyGroup {
                    from: input,
                    sources,
                    to: output,
                },
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let (_, first) = loop {
            if let Some(reply) = worker.take_reply() {
                break reply;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        };
        let snapshot = worker.copy_progress().unwrap();
        assert_eq!(snapshot.token, 42);
        assert_eq!(snapshot.file_name, "first");
        assert_eq!(
            (
                snapshot.file_bytes,
                snapshot.file_total,
                snapshot.group_bytes,
                snapshot.group_total
            ),
            (5, 5, 5, 11)
        );
        worker
            .request(
                43,
                Operation::ContinueCopyGroup {
                    group: first.copy_group.unwrap(),
                    choice: CopyGroupChoice::Stop,
                },
            )
            .unwrap();
        let (_, stopped) = loop {
            if let Some(reply) = worker.take_reply() {
                break reply;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        };
        assert!(worker.copy_progress().is_none());
        assert!(stopped.copy_stopped);
        assert_eq!(
            (stopped.copy_group_bytes, stopped.copy_group_total_bytes),
            (5, 11)
        );
    }

    #[test]
    fn copy_group_pauses_at_each_conflict_and_stop_keeps_completed_files() {
        let w = Scratch::new();
        let names = ["done", "occupied", "second conflict", "unreached"].map(OsStr::new);
        let (_from, to, first) = start_group(&w, &names);
        assert_eq!((first.copy_completed, first.copy_total), (1, 4));
        assert_eq!(first.copy_results[0].outcome, Outcome::Copied);
        assert_eq!(fs::read(to.0.join("done")).unwrap(), b"done");
        let pause = continue_group(first, CopyGroupChoice::Next);
        assert_eq!(pause.copy_completed, 1);
        assert_eq!(pause.copy_conflict.as_deref(), Some(names[1]));
        assert!(pause.copy_results.is_empty());
        assert!(!to.0.join("occupied copy").exists());
        let stale_next = continue_group(pause, CopyGroupChoice::Next);
        assert_eq!(stale_next.outcome, Outcome::Refused);
        assert_eq!(stale_next.copy_conflict.as_deref(), Some(names[1]));
        assert_eq!(stale_next.copy_completed, 1);
        let skip = continue_group(stale_next, CopyGroupChoice::Skip);
        assert_eq!(skip.copy_completed, 2);
        assert_eq!(skip.copy_results[0].outcome, Outcome::AlreadyExists);
        fs::write(to.0.join(names[2]), b"competing addition").unwrap();
        let pause = continue_group(skip, CopyGroupChoice::Next);
        assert_eq!(pause.copy_completed, 2);
        assert_eq!(pause.copy_conflict.as_deref(), Some(names[2]));
        let stop = continue_group(pause, CopyGroupChoice::Stop);
        assert!(stop.copy_stopped);
        assert!(stop.copy_group.is_none() && stop.copy_results.is_empty());
        assert_eq!((stop.copy_completed, stop.copy_total), (2, 4));
        assert_eq!(
            fs::read(to.0.join("occupied")).unwrap(),
            b"original destination"
        );
        assert_eq!(
            fs::read(to.0.join("second conflict")).unwrap(),
            b"competing addition"
        );
        assert!(!to.0.join("unreached").exists());
    }

    #[test]
    fn copy_group_keep_both_uses_raw_names_and_skips_occupied_suffix() {
        let w = Scratch::new();
        let raw = OsString::from_vec(b"draft-\xff.txt".to_vec());
        let names = [OsStr::new("first"), raw.as_os_str(), OsStr::new("last")];
        let (_from, to, first) = start_group(&w, &names);
        let pause = continue_group(first, CopyGroupChoice::Next);
        assert_eq!(pause.copy_conflict.as_deref(), Some(raw.as_os_str()));
        let occupied = OsString::from_vec(b"draft-\xff copy.txt".to_vec());
        let expected = OsString::from_vec(b"draft-\xff copy 2.txt".to_vec());
        fs::write(to.0.join(&occupied), b"occupied suffix").unwrap();
        let kept = continue_group(pause, CopyGroupChoice::KeepBoth);
        assert_eq!(kept.copy_completed, 2);
        assert_eq!(kept.copy_results[0].name, raw);
        assert_eq!(kept.copy_results[0].outcome, Outcome::Copied);
        assert_eq!(
            kept.copy_results[0]
                .changed
                .as_ref()
                .unwrap()
                .source
                .as_ref()
                .unwrap()
                .key(),
            expected
        );
        assert_eq!(fs::read(to.0.join(&occupied)).unwrap(), b"occupied suffix");
        assert_eq!(fs::read(to.0.join(&raw)).unwrap(), b"original destination");
        assert_eq!(fs::read(to.0.join(&expected)).unwrap(), raw.as_bytes());
        let finish = continue_group(kept, CopyGroupChoice::Next);
        assert_eq!((finish.copy_completed, finish.copy_total), (3, 3));
        assert!(finish.copy_group.is_none() && !finish.copy_stopped);
    }

    #[test]
    fn copy_group_late_keep_both_race_tries_next_name_without_replacing() {
        let w = Scratch::new();
        let (from, to, input, output) = copy_scratch(&w);
        let raw = OsStr::new("race.txt");
        fs::write(from.0.join(raw), b"source").unwrap();
        fs::write(to.0.join(raw), b"original").unwrap();
        let captured = source(&input, &from.0, raw);
        let kept = copy_file_with_names(
            &input,
            &captured,
            &output,
            (1..=MAX_KEEP_BOTH).map(|attempt| keep_both_name(raw, attempt)),
            || {
                fs::write(to.0.join("race copy.txt"), b"late collision").unwrap();
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(kept.source.unwrap().key(), "race copy 2.txt");
        assert_eq!(fs::read(to.0.join("race.txt")).unwrap(), b"original");
        assert_eq!(
            fs::read(to.0.join("race copy.txt")).unwrap(),
            b"late collision"
        );
        assert_eq!(fs::read(to.0.join("race copy 2.txt")).unwrap(), b"source");
    }

    #[test]
    fn copy_group_keep_both_names_are_bounded_and_exhaustion_finishes_the_item() {
        let long = format!("{}.txt", "Ж".repeat(125));
        let bounded = keep_both_name(OsStr::new(&long), MAX_KEEP_BOTH).unwrap();
        assert!(bounded.as_bytes().len() <= MAX_FILENAME_BYTES);
        assert!(bounded.to_str().unwrap().ends_with(" copy 32.txt"));
        assert_eq!(
            keep_both_name(OsStr::new(".hidden"), 1).unwrap(),
            ".hidden copy"
        );
        let unfit = format!("a.{}", "x".repeat(253));
        assert_eq!(
            keep_both_name(OsStr::new(&unfit), 1),
            Err(Outcome::InvalidName)
        );
        let w = Scratch::new();
        let names = ["first", "filled.txt"].map(OsStr::new);
        let (_from, to, start) = start_group(&w, &names);
        let pause = continue_group(start, CopyGroupChoice::Next);
        for attempt in 1..=MAX_KEEP_BOTH {
            fs::write(
                to.0.join(keep_both_name(names[1], attempt).unwrap()),
                b"taken",
            )
            .unwrap();
        }
        let done = continue_group(pause, CopyGroupChoice::KeepBoth);
        assert_eq!(done.copy_completed, 2);
        assert_eq!(done.copy_results[0].outcome, Outcome::NameExhausted);
        assert!(done.copy_conflict.is_none() && done.copy_group.is_none());
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), MAX_KEEP_BOTH + 2);
    }

    #[test]
    fn copy_group_keep_both_uses_first_free_suffix_without_taking_a_queued_name() {
        for reserve_first in [false, true] {
            let w = Scratch::new();
            let last = if reserve_first {
                "untitled copy.txt"
            } else {
                "other.txt"
            };
            let names = ["first", "untitled.txt", last].map(OsStr::new);
            let (_from, to, group) = start_group(&w, &names);
            let pause = continue_group(group, CopyGroupChoice::Next);
            let kept = continue_group(pause, CopyGroupChoice::KeepBoth);
            let expected = if reserve_first {
                "untitled copy 2.txt"
            } else {
                "untitled copy.txt"
            };
            assert_eq!(fs::read(to.0.join(expected)).unwrap(), b"untitled.txt");
            let finish = continue_group(kept, CopyGroupChoice::Next);
            assert!(finish.copy_conflict.is_none());
            assert_eq!(finish.copy_results[0].outcome, Outcome::Copied);
            assert_eq!(fs::read(to.0.join(last)).unwrap(), last.as_bytes());
        }
    }

    #[test]
    #[ignore = "subprocess helper for batch_copy_sigkill"]
    fn batch_crash_child() {
        let Some(path) = std::env::var_os("VEYRA_TEST_BATCH_CRASH_ROOT") else {
            return;
        };
        let root = PathBuf::from(path);
        let from = Directory::inspect(root.clone(), vec!["source".into()]).unwrap();
        let to = Directory::inspect(root.clone(), vec!["target".into()]).unwrap();
        let names = ["first", "second"];
        let observed = names
            .iter()
            .map(|name| source(&from, &root.join("source"), OsStr::new(name)))
            .collect();
        let _ = copy_files(&from, observed, &to, |index| {
            if index == 1 {
                fs::write(root.join("batch-ready"), std::process::id().to_string()).unwrap();
                loop {
                    thread::park();
                }
            }
        });
        panic!("dedicated batch child did not reach checkpoint");
    }

    #[test]
    fn batch_copy_sigkill_preserves_previously_published_file() {
        use std::{
            os::unix::process::ExitStatusExt,
            process::{Child, Command, Stdio},
            time::{Duration, Instant},
        };
        struct Guard(Child);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let w = Scratch::new();
        let (from, to, _, _) = copy_scratch(&w);
        fs::write(from.0.join("first"), b"first bytes").unwrap();
        fs::write(from.0.join("second"), b"second bytes").unwrap();
        let mut child = Guard(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "file_operations::tests::batch_crash_child",
                    "--ignored",
                ])
                .env("VEYRA_TEST_BATCH_CRASH_ROOT", &w.0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id().to_string();
        let deadline = Instant::now() + Duration::from_secs(10);
        while fs::read_to_string(w.0.join("batch-ready")).ok().as_deref() != Some(pid.as_str()) {
            assert!(child.0.try_wait().unwrap().is_none());
            assert!(
                Instant::now() < deadline,
                "dedicated child never reached the second file"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fs::read(to.0.join("first")).unwrap(), b"first bytes");
        assert!(!to.0.join("second").exists());
        child.0.kill().unwrap();
        assert_eq!(child.0.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert_eq!(fs::read(to.0.join("first")).unwrap(), b"first bytes");
        assert_eq!(fs::read_dir(&to.0).unwrap().count(), 1);
        assert_eq!(fs::read(from.0.join("second")).unwrap(), b"second bytes");
    }
}

#[cfg(test)]
mod native_folder_crash {
    use super::*;
    use std::{
        fs::{self, DirBuilder},
        os::unix::{fs::DirBuilderExt, process::ExitStatusExt},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };

    const ROOT_ENV: &str = "VEYRA_TEST_NATIVE_FOLDER_CRASH_ROOT";
    const BARRIER: &str = "native-crash-ready";
    const PAYLOAD: &[u8] = b"native crash fixture";

    #[test]
    #[ignore = "only spawned by copy_folder_sigkill_leaves_no_partial_final"]
    fn crash_child() {
        let Some(path) = std::env::var_os(ROOT_ENV) else {
            return;
        };
        let root = PathBuf::from(path);
        let from = Directory::inspect(root.clone(), vec!["source".into()]).unwrap();
        let to = Directory::inspect(root.clone(), vec!["target".into()]).unwrap();
        let meta = fs::symlink_metadata(root.join("source/folder")).unwrap();
        let chosen = Source::in_directory(&from, "folder".into(), &meta).unwrap();
        let park = || -> ! {
            fs::write(root.join(BARRIER), std::process::id().to_string()).unwrap();
            loop {
                thread::park();
            }
        };
        if std::env::var_os("VEYRA_TEST_NATIVE_FOLDER_CRASH_MID").is_some() {
            let _ = folder_copy::copy_folder_with_progress(
                &from,
                &chosen,
                &to,
                &mut |_| park(),
                || Ok(()),
            );
        } else {
            let _ = folder_copy::copy_folder_inner(&from, &chosen, &to, || park());
        }
        panic!("dedicated child returned before staging checkpoint");
    }

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            // Only this dedicated Child handle, never a PID from a file.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn copy_folder_sigkill_leaves_no_partial_final() {
        assert_crash_recovery(false, false, false);
    }

    #[test]
    fn copy_folder_sigkill_mid_copy_recovers_completed_entries() {
        assert_crash_recovery(true, false, false);
    }

    #[test]
    fn copy_folder_recovery_retains_externally_touched_inode() {
        assert_crash_recovery(false, true, false);
    }

    #[test]
    fn copy_folder_recovery_does_not_touch_already_published_tree() {
        assert_crash_recovery(false, false, true);
    }

    fn assert_crash_recovery(mid: bool, touch: bool, published: bool) {
        let base = std::env::temp_dir();
        let fixture = (0..100)
            .find_map(|n| {
                let p = base.join(format!(
                    "veyra-native-folder-crash-{}-{n}",
                    std::process::id()
                ));
                match DirBuilder::new().mode(0o700).create(&p) {
                    Ok(()) => Some(Fixture(p)),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                    Err(e) => panic!("{e}"),
                }
            })
            .expect("create private fixture");
        let root = &fixture.0;
        let original = root.join("source/folder/nested/file");
        let target = root.join("target");
        fs::create_dir_all(original.parent().unwrap()).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(&original, PAYLOAD).unwrap();
        if mid {
            fs::write(root.join("source/folder/nested/second"), PAYLOAD).unwrap();
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        if mid {
            command.env("VEYRA_TEST_NATIVE_FOLDER_CRASH_MID", "1");
        }
        let mut worker = ChildGuard(
            command
                .args([
                    "--exact",
                    "file_operations::native_folder_crash::crash_child",
                    "--ignored",
                ])
                .env(ROOT_ENV, root)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = worker.0.id().to_string();
        while fs::read_to_string(root.join(BARRIER)).ok().as_deref() != Some(pid.as_str()) {
            assert!(
                worker.0.try_wait().unwrap().is_none(),
                "dedicated child exited before staging"
            );
            assert!(
                Instant::now() < deadline,
                "dedicated child never reached checkpoint"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let namespace = target.join(".veyra-folder-recovery-native-v1");
        let txn = fs::read_dir(&namespace)
            .unwrap()
            .find(|e| e.as_ref().unwrap().file_name() != "owner")
            .unwrap()
            .unwrap()
            .path();
        let nested = txn.join("tree/nested");
        let files: Vec<_> = fs::read_dir(&nested)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1);
        assert_eq!(fs::read(&files[0]).unwrap(), PAYLOAD);
        assert!(!target.join("folder").exists());
        let destination = Directory::inspect(root.to_path_buf(), vec!["target".into()]).unwrap();
        assert!(recover_folder_copies(&destination).unwrap().busy);

        worker.0.kill().unwrap();
        assert_eq!(worker.0.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(!target.join("folder").exists());
        assert_eq!(fs::read(original).unwrap(), PAYLOAD);
        let legacy = target.join(".veyra-folder-copy-legacy");
        let unrelated = namespace.join("tx-abcdef0123456789abcdef0123456789");
        fs::create_dir(&legacy).unwrap();
        fs::create_dir(&unrelated).unwrap();
        if published {
            // Simulate interruption between the one final rename and the
            // following transaction metadata cleanup.
            fs::rename(txn.join("tree"), target.join("folder")).unwrap();
        }
        if touch {
            fs::write(&files[0], b"foreign content").unwrap();
            assert_eq!(recover_folder_copies(&destination).unwrap().removed, 0);
            assert_eq!(fs::read(&files[0]).unwrap(), b"foreign content");
        } else {
            assert_eq!(recover_folder_copies(&destination).unwrap().removed, 1);
            assert!(!txn.exists());
        }
        assert!(legacy.is_dir() && unrelated.is_dir());
        if published {
            assert_eq!(
                fs::read(target.join("folder/nested/file")).unwrap(),
                PAYLOAD
            );
        } else {
            assert!(!target.join("folder").exists());
        }
    }
}
