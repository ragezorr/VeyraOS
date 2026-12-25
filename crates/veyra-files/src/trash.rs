//! Owned regular files and verified directory trees on the HOME mount.
//! The on-disk pair follows the FreeDesktop Trash format with Veyra
//! provenance. Permanent deletion accepts only an explicitly confirmed
//! snapshot; unknown records and incomplete trees are not purged.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::{ffi::CStr, fs, os::unix::ffi::OsStringExt};
#[path = "trash_tree.rs"]
mod tree;

const LIMIT: usize = 32 * 1024;
const LIST_BUDGET: usize = 4096;
const PREFIX: &[u8] = b"veyra-";
const SUFFIX: &[u8] = b".trashinfo";

#[derive(Debug, Default)]
pub struct TrashListing {
    pub entries: Vec<TrashEntry>,
    /// Entries with no verified Veyra provenance, or omitted by the scan limit.
    pub unavailable: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrashEntry {
    id: OsString,
    path: PathBuf,
    parent: Birth,
    payload: Birth,
    info: FileStamp,
    listed_payload: FileStamp,
    store: Birth,
    tree: Option<tree::Summary>,
}

impl TrashEntry {
    pub fn key(&self) -> &OsStr {
        &self.id
    }
    pub fn name(&self) -> &OsStr {
        self.path.file_name().expect("validated original path")
    }
    pub fn size(&self) -> u64 {
        self.tree.as_ref().map_or(self.listed_payload.len, |tree| tree.bytes)
    }
    pub fn is_folder(&self) -> bool {
        self.tree.is_some()
    }
    pub fn modified(&self) -> (i64, i64) {
        (self.listed_payload.mtime, self.listed_payload.mtime_ns)
    }
}

struct Store {
    path: PathBuf,
    base: File,
    files: File,
    info: File,
    mount: u64,
}

impl Store {
    // A directory flock protects our private Trash across Files windows,
    // without creating a marker file or waiting in the operation thread.
    fn lock(&self, exclusive: bool) -> Result<(), Outcome> {
        let operation = if exclusive { libc::LOCK_EX } else { libc::LOCK_SH };
        if unsafe { libc::flock(self.base.as_raw_fd(), operation | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
            Err(Outcome::Busy)
        } else { Err(os(error)) }
    }

    fn identities(&self) -> Result<[Birth; 3], Outcome> {
        Ok([Birth::read(&self.base)?, Birth::read(&self.files)?, Birth::read(&self.info)?])
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // Explicit unlock as well as close: a concurrent fork may briefly
        // inherit the descriptor before exec closes its CLOEXEC copy.
        unsafe { libc::flock(self.base.as_raw_fd(), libc::LOCK_UN); }
    }
}

fn os(error: io::Error) -> Outcome {
    status(&error)
}

fn last() -> Outcome {
    os(io::Error::last_os_error())
}

fn file_meta(file: &File) -> Result<Metadata, Outcome> {
    file.metadata().map_err(os)
}

fn uid() -> u32 {
    // SAFETY: has no pointer arguments.
    unsafe { libc::geteuid() }
}

fn trusted_dir(dir: &File, private: bool) -> Result<(), Outcome> {
    let meta = file_meta(dir)?;
    if !meta.is_dir()
        || meta.uid() != uid()
        || if private {
            meta.mode() & 0o7777 != 0o700
        } else {
            meta.mode() & 0o022 != 0
        }
    {
        return Err(Outcome::Refused);
    }
    Ok(())
}

fn statx(file: &File, mask: u32) -> Result<libc::statx, Outcome> {
    // SAFETY: statx populates a correctly sized struct using the pinned fd.
    let mut value: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            mask,
            &mut value,
        )
    };
    if rc < 0 {
        return Err(last());
    }
    if value.stx_mask & mask != mask {
        return Err(Outcome::Unsupported);
    }
    Ok(value)
}

fn mount(file: &File) -> Result<u64, Outcome> {
    Ok(statx(file, libc::STATX_MNT_ID)?.stx_mnt_id)
}

fn same_mount(file: &File, expected: u64) -> Result<(), Outcome> {
    if mount(file)? == expected {
        Ok(())
    } else {
        Err(Outcome::CrossDevice)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Birth(Identity, i64, u32);

impl Birth {
    fn read(file: &File) -> Result<Self, Outcome> {
        let birth = statx(file, libc::STATX_BTIME)?.stx_btime;
        Ok(Self(
            Identity::of(&file_meta(file)?),
            birth.tv_sec,
            birth.tv_nsec,
        ))
    }
    fn encode(self) -> String {
        format!("{}:{}:{}:{}", self.0.dev, self.0.ino, self.1, self.2)
    }
    fn decode(text: &str) -> Option<Self> {
        let mut words = text.split(':');
        let dev = words.next()?.parse().ok()?;
        let ino = words.next()?.parse().ok()?;
        let sec = words.next()?.parse().ok()?;
        let ns: u32 = words.next()?.parse().ok()?;
        if words.next().is_some() || ns >= 1_000_000_000 {
            return None;
        }
        Some(Self(Identity { dev, ino }, sec, ns))
    }
}

fn supported(file: &File) -> Result<(), Outcome> {
    // SAFETY: fstatfs populates correctly sized storage for this pinned fd.
    let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(file.as_raw_fd(), &mut fs) } < 0 {
        return Err(last());
    }
    if matches!(
        fs.f_type as u64 & 0xffff_ffff,
        0xef53 | 0x9123_683e | 0x5846_5342 | 0x0102_1994
    ) {
        Ok(())
    } else {
        Err(Outcome::Unsupported)
    }
}

fn strict_absolute(path: &Path) -> Result<(), Outcome> {
    validate_path(path, &[])?;
    // Path::components normalizes interior dot segments and repeated '/';
    // don't let untrusted metadata silently take that alternate spelling.
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() <= 1
        || bytes[1..]
            .split(|n| *n == b'/')
            .any(|part| part.is_empty() || part == b"." || part == b".." || part.contains(&0))
    {
        return Err(Outcome::Refused);
    }
    Ok(())
}

fn relative(parent: &Path, path: &Path) -> Result<Vec<OsString>, Outcome> {
    strict_absolute(parent)?;
    strict_absolute(path)?;
    path.strip_prefix(parent)
        .map_err(|_| Outcome::Refused)?
        .components()
        .map(|part| {
            component(part.as_os_str())?;
            Ok(part.as_os_str().to_os_string())
        })
        .collect()
}

fn readable_dir(parent: &File, name: &CString) -> io::Result<File> {
    open_child(parent, name, libc::O_RDONLY | libc::O_DIRECTORY)
}

fn home(root: &Path) -> Result<(File, u64), Outcome> {
    strict_absolute(root)?;
    let mut read = File::open("/").map_err(os)?;
    for part in root.components().skip(1) {
        let ancestor = file_meta(&read)?;
        // A trusted sticky directory such as /tmp can contain a private
        // fixture: an unrelated writer cannot remove our owned child.
        let sticky = ancestor.mode() & libc::S_ISVTX != 0;
        if !matches!(ancestor.uid(), 0) && ancestor.uid() != uid()
            || ancestor.mode() & 0o022 != 0 && !sticky
        {
            return Err(Outcome::Refused);
        }
        read = readable_dir(&read, &component(part.as_os_str())?).map_err(os)?;
    }
    trusted_dir(&read, false)?;
    supported(&read)?;
    let mount_id = mount(&read)?;
    Ok((read, mount_id))
}

fn walk_parent(home: &File, parts: &[OsString], mount_id: u64) -> Result<File, Outcome> {
    let mut current = home.try_clone().map_err(os)?;
    for part in parts {
        current = readable_dir(&current, &component(part)?).map_err(|err| {
            if err.raw_os_error() == Some(libc::ENOENT) {
                Outcome::DirectoryChanged
            } else {
                os(err)
            }
        })?;
        same_mount(&current, mount_id)?;
        trusted_dir(&current, false)?;
    }
    Ok(current)
}

fn dir_in(
    parent: &File,
    name: &CString,
    mount_id: u64,
    private: bool,
    create: bool,
) -> Result<Option<File>, Outcome> {
    let fd = match readable_dir(parent, name) {
        Ok(dir) => dir,
        Err(err) if err.raw_os_error() == Some(libc::ENOENT) => {
            if !create {
                return Ok(None);
            }
            // SAFETY: one validated component relative to the held parent.
            let rc = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::EEXIST) {
                    return Err(os(err));
                }
            }
            parent.sync_all().map_err(os)?;
            readable_dir(parent, name).map_err(os)?
        }
        Err(err) => return Err(os(err)),
    };
    same_mount(&fd, mount_id)?;
    trusted_dir(&fd, private)?;
    Ok(Some(fd))
}

fn home_path() -> Result<PathBuf, Outcome> {
    let path = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or(Outcome::Refused)?;
    strict_absolute(&path)?;
    Ok(path)
}

fn data_home(root: &Path) -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| root.join(".local/share"))
}

fn store(
    root: &Path,
    data: &Path,
    home_fd: &File,
    mount_id: u64,
    create: bool,
) -> Result<Option<Store>, Outcome> {
    let mut current = home_fd.try_clone().map_err(os)?;
    for name in relative(root, data)? {
        let Some(dir) = dir_in(&current, &component(&name)?, mount_id, false, create)? else {
            return Ok(None);
        };
        current = dir;
    }
    let Some(base) = dir_in(
        &current,
        &component(OsStr::new("Trash"))?,
        mount_id,
        true,
        create,
    )?
    else {
        return Ok(None);
    };
    let Some(files) = dir_in(
        &base,
        &component(OsStr::new("files"))?,
        mount_id,
        true,
        create,
    )?
    else {
        return Ok(None);
    };
    let Some(info) = dir_in(
        &base,
        &component(OsStr::new("info"))?,
        mount_id,
        true,
        create,
    )?
    else {
        return Ok(None);
    };
    Ok(Some(Store {
        path: data.join("Trash"),
        base,
        files,
        info,
        mount: mount_id,
    }))
}

fn revalidate_store(
    home_path: &Path,
    data: &Path,
    home_fd: &File,
    mount_id: u64,
    expected: [Birth; 3],
) -> Result<(), Outcome> {
    let visible = store(home_path, data, home_fd, mount_id, false)?
        .ok_or(Outcome::DirectoryChanged)?;
    if visible.identities()? == expected {
        Ok(())
    } else {
        Err(Outcome::DirectoryChanged)
    }
}

fn path_of(directory: &Directory) -> PathBuf {
    directory
        .parts
        .iter()
        .fold(directory.root.clone(), |path, next| path.join(next))
}

fn encode(path: &Path) -> String {
    let mut result = String::new();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(byte) {
            result.push(char::from(*byte));
        } else {
            use std::fmt::Write as _;
            write!(result, "%{byte:02X}").expect("String writes cannot fail");
        }
    }
    result
}

fn decode(path: &str) -> Option<PathBuf> {
    let mut bytes = path.bytes();
    let mut output = Vec::with_capacity(path.len());
    while let Some(byte) = bytes.next() {
        output.push(if byte == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            ((hi << 4) | lo) as u8
        } else {
            byte
        });
    }
    let result = PathBuf::from(OsString::from_vec(output));
    strict_absolute(&result).ok()?;
    Some(result)
}

fn now_local() -> Result<String, Outcome> {
    // SAFETY: libc writes only to correctly sized local storage and buffer.
    unsafe {
        let value = libc::time(std::ptr::null_mut());
        let mut local: libc::tm = std::mem::zeroed();
        if value < 0 || libc::localtime_r(&value, &mut local).is_null() {
            return Err(Outcome::Failed);
        }
        let mut bytes = [0_i8; 32];
        if libc::strftime(
            bytes.as_mut_ptr(),
            bytes.len(),
            c"%Y-%m-%dT%H:%M:%S".as_ptr(),
            &local,
        ) != 19
        {
            return Err(Outcome::Failed);
        }
        CStr::from_ptr(bytes.as_ptr())
            .to_str()
            .map(str::to_owned)
            .map_err(|_| Outcome::Failed)
    }
}

fn id_valid(id: &OsStr) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == PREFIX.len() + 32
        && bytes.starts_with(PREFIX)
        && bytes[PREFIX.len()..].iter().all(u8::is_ascii_hexdigit)
}

fn info_name(id: &OsStr) -> Result<CString, Outcome> {
    if !id_valid(id) {
        return Err(Outcome::Refused);
    }
    let mut bytes = id.as_bytes().to_vec();
    bytes.extend_from_slice(SUFFIX);
    CString::new(bytes).map_err(|_| Outcome::Refused)
}

fn reserve(store: &Store) -> Result<(CString, CString, File), Outcome> {
    for _ in 0..64 {
        let mut random = [0_u8; 16];
        // SAFETY: writable 16-byte array for the kernel random generator.
        if unsafe { libc::getrandom(random.as_mut_ptr().cast(), random.len(), 0) } != 16 {
            return Err(Outcome::Failed);
        }
        let id = format!("veyra-{:032x}", u128::from_ne_bytes(random));
        let key = component(OsStr::new(&id))?;
        let info = info_name(OsStr::new(&id))?;
        // SAFETY: pinned info dir and generated single new key.
        let fd = unsafe {
            libc::openat(
                store.info.as_raw_fd(),
                info.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_WRONLY,
                0o600 as libc::mode_t,
            )
        };
        if fd >= 0 {
            // SAFETY: sole owner of newly allocated descriptor.
            return Ok((key, info, unsafe { File::from_raw_fd(fd) }));
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EEXIST) {
            return Err(os(err));
        }
    }
    Err(Outcome::AlreadyExists)
}

fn remove_info(dir: &File, name: &CString, expected: FileStamp) -> Result<(), Outcome> {
    let fd = open_child(dir, name, libc::O_PATH).map_err(os)?;
    if FileStamp::regular_or_folder(&file_meta(&fd)?)? != expected {
        return Err(Outcome::SourceChanged);
    }
    // SAFETY: pinned private info dir, one verified metadata pathname.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } < 0 {
        return Err(last());
    }
    dir.sync_all().map_err(os)
}

fn sync_rename(first: &File, second: &File) -> Result<(), Outcome> {
    // Attempt both even if one fails; report ambiguity rather than retry.
    let first = first.sync_all();
    let second = second.sync_all();
    first.and(second).map_err(|_| Outcome::NeedsVerification)
}

pub(super) fn move_to_trash(from: &Directory, source: &Source) -> Result<(), Outcome> {
    let home = home_path()?;
    move_at(from, source, &home, &data_home(&home))
}

fn move_at(
    from: &Directory,
    source: &Source,
    home_path: &Path,
    data: &Path,
) -> Result<(), Outcome> {
    move_inner(from, source, home_path, data, || {}, || {})
}

fn move_inner(
    from: &Directory,
    source: &Source,
    home_path: &Path,
    data: &Path,
    after_info_sync: impl FnOnce(),
    after_move_sync: impl FnOnce(),
) -> Result<(), Outcome> {
    if !(source.can_copy_file() || source.can_copy_folder())
        || source.name.as_bytes().starts_with(b".veyra-")
        || source.parent != from.identity {
        return Err(Outcome::Refused);
    }
    let parent_path = path_of(from);
    let path = parent_path.join(&source.name);
    let trash_path = data.join("Trash");
    let folder = source.can_copy_folder();
    // Never move the backing store (or an ancestor which contains it).
    if path.starts_with(&trash_path) || trash_path.starts_with(&path) {
        return Err(Outcome::Refused);
    }
    relative(home_path, &from.root)?;
    let (home, mount_id) = home(home_path)?;
    let parts = relative(home_path, &parent_path)?;
    let parent = walk_parent(&home, &parts, mount_id)?;
    if Identity::of(&file_meta(&parent)?) != from.identity {
        return Err(Outcome::DirectoryChanged);
    }
    let old = component(&source.name)?;
    let payload = trash_source_at(&parent, &old, source, mount_id)?;
    let tree = if folder {
        let mut budget = tree::MAX_NODES;
        Some(tree::Capture::collect(&payload, mount_id, &mut budget)?.summary())
    } else { None };
    let parent_birth = Birth::read(&parent)?;
    let payload_birth = Birth::read(&payload)?;
    strict_absolute(&path)?;
    let date = now_local()?;
    let version = if folder { "2" } else { "1" };
    // Version 1 remains the old regular-file format; version 2 explicitly
    // identifies a directory, never infer it from a substituted payload.
    let kind = if folder { "X-Veyra-Kind=directory\n" } else { "" };
    let record = format!(
        "[Trash Info]\nPath={}\nDeletionDate={date}\nX-Veyra-Version={version}\n{kind}X-Veyra-Parent={}\nX-Veyra-Payload={}\n",
        encode(&path),
        parent_birth.encode(),
        payload_birth.encode()
    );
    if record.len() > LIMIT {
        return Err(Outcome::Refused);
    }
    let store = store(home_path, data, &home, mount_id, true)?.ok_or(Outcome::Failed)?;
    store.lock(true)?;
    let store_identity = store.identities()?;
    let (key, info_name, mut metadata) = reserve(&store)?;
    let cleanup_reservation = |metadata: &File| {
        if let Ok(stamp) = file_meta(metadata).and_then(|m| FileStamp::regular_or_folder(&m)) {
            let _ = remove_info(&store.info, &info_name, stamp);
        }
    };
    let prepared = (|| {
        // Check before putting a Path in the reservation so a legacy Trash
        // reader cannot mistake a pre-existing payload for this source.
        match open_child(&store.files, &key, libc::O_PATH) {
            Err(err) if err.raw_os_error() == Some(libc::ENOENT) => {}
            Err(err) => return Err(os(err)),
            Ok(_) => return Err(Outcome::AlreadyExists),
        }
        // A restrictive process umask must not leave unreadable .trashinfo.
        metadata
            .set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(os)?;
        metadata.write_all(record.as_bytes()).map_err(os)?;
        metadata.sync_all().map_err(os)?;
        store.info.sync_all().map_err(os)?;
        after_info_sync();
        revalidate_store(home_path, data, &home, mount_id, store_identity)?;
        let current = walk_parent(&home, &parts, mount_id)?;
        if Birth::read(&current)? != parent_birth {
            return Err(Outcome::DirectoryChanged);
        }
        let current_payload = trash_source_at(&current, &old, source, mount_id)?;
        if let Some(snapshot) = &tree {
            let mut budget = tree::MAX_NODES;
            if &tree::Capture::collect(&current_payload, mount_id, &mut budget)?.summary() != snapshot {
                return Err(Outcome::SourceChanged);
            }
        }
        revalidate_store(home_path, data, &home, mount_id, store_identity)?;
        Ok(())
    })();
    if let Err(error) = prepared {
        cleanup_reservation(&metadata);
        return Err(error);
    }
    if let Err(error) = rename_no_replace_between(&parent, &old, &store.files, &key) {
        // A definitive collision did not move our source; do not leave a
        // misleading standard .trashinfo paired with an unrelated file.
        if error == Outcome::AlreadyExists
            || open_child(&store.files, &key, libc::O_PATH)
                .is_err_and(|e| e.raw_os_error() == Some(libc::ENOENT))
        {
            cleanup_reservation(&metadata);
        }
        return Err(error);
    }
    sync_rename(&parent, &store.files)?;
    after_move_sync();
    revalidate_store(home_path, data, &home, mount_id, store_identity)
        .map_err(|_| Outcome::NeedsVerification)?;
    let published = open_child(&store.files, &key, libc::O_PATH)
        .map_err(|_| Outcome::NeedsVerification)?;
    let published_meta = file_meta(&published).map_err(|_| Outcome::NeedsVerification)?;
    if published_meta.is_dir() != folder || (!folder && !owned_regular(&published_meta))
        || Birth::read(&published).map_err(|_| Outcome::NeedsVerification)? != payload_birth
        || same_mount(&published, mount_id).is_err() {
        return Err(Outcome::NeedsVerification);
    }
    Ok(())
}

fn owned_regular(meta: &Metadata) -> bool {
    meta.is_file() && meta.uid() == uid() && meta.nlink() == 1
}

fn trash_source_at(parent: &File, key: &CString, source: &Source, mount_id: u64) -> Result<File,Outcome> {
    if !source.can_copy_folder() {
        let payload = copy_source_at(parent, key, source)?;
        same_mount(&payload, mount_id)?;
        if !owned_regular(&file_meta(&payload)?) {
            return Err(Outcome::Refused);
        }
        return Ok(payload);
    }
    let fd = open_child(parent, key, libc::O_PATH | libc::O_DIRECTORY).map_err(|error| {
        if error.raw_os_error() == Some(libc::ENOENT) { Outcome::SourceChanged }
        else { os(error) }
    })?;
    same_mount(&fd, mount_id)?;
    trusted_dir(&fd, false)?;
    if FileStamp::regular_or_folder(&file_meta(&fd)?)? != source.stamp {
        return Err(Outcome::SourceChanged);
    }
    Ok(fd)
}

fn field<'a>(record: &'a str, key: &str) -> Option<&'a str> {
    record
        .lines()
        .skip(1)
        .find_map(|line| line.strip_prefix(key))
}

fn verified_entry(root: &Path, store: &Store, id: OsString) -> Result<TrashEntry, Outcome> {
    let mut budget = tree::MAX_NODES;
    verified_entry_bounded(root, store, id, &mut budget)
}

fn verified_entry_bounded(root: &Path, store: &Store, id: OsString, budget: &mut usize) -> Result<TrashEntry, Outcome> {
    let info_key = info_name(&id)?;
    let check = open_child(&store.info, &info_key, libc::O_PATH).map_err(os)?;
    let meta = file_meta(&check)?;
    if !meta.is_file() || meta.uid() != uid() || meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1
    {
        return Err(Outcome::Refused);
    }
    same_mount(&check, store.mount)?;
    let info = FileStamp::regular_or_folder(&meta)?;
    let read = File::open(format!("/proc/self/fd/{}", check.as_raw_fd())).map_err(os)?;
    let mut record = String::new();
    read.take((LIMIT + 1) as u64)
        .read_to_string(&mut record)
        .map_err(os)?;
    if record.len() > LIMIT
        || record.lines().next() != Some("[Trash Info]")
        || field(&record, "DeletionDate=").is_none()
        || FileStamp::regular_or_folder(&file_meta(&check)?)? != info
    {
        return Err(Outcome::Refused);
    }
    let folder = match (field(&record, "X-Veyra-Version="), field(&record, "X-Veyra-Kind=")) {
        (Some("1"), None) => false,
        (Some("2"), Some("directory")) => true,
        _ => return Err(Outcome::Refused),
    };
    let path = field(&record, "Path=")
        .and_then(decode)
        .ok_or(Outcome::Refused)?;
    let parent = field(&record, "X-Veyra-Parent=")
        .and_then(Birth::decode)
        .ok_or(Outcome::Refused)?;
    let payload = field(&record, "X-Veyra-Payload=")
        .and_then(Birth::decode)
        .ok_or(Outcome::Refused)?;
    if relative(root, &path)?.is_empty() || path.starts_with(&store.path) || store.path.starts_with(&path) {
        return Err(Outcome::Refused);
    }
    let fd = open_child(&store.files, &component(&id)?, libc::O_PATH).map_err(os)?;
    same_mount(&fd, store.mount)?;
    let ms = file_meta(&fd)?;
    if ms.is_dir() != folder || Birth::read(&fd)? != payload {
        return Err(Outcome::SourceChanged);
    }
    let tree = if folder {
        Some(tree::Capture::collect(&fd, store.mount, budget)?.summary())
    } else {
        if !owned_regular(&ms) { return Err(Outcome::SourceChanged); }
        None
    };
    // Verify both record and root stamp after a potentially long walk.
    if FileStamp::regular_or_folder(&file_meta(&check)?)? != info
        || FileStamp::regular_or_folder(&file_meta(&fd)?)? != FileStamp::regular_or_folder(&ms)? {
        return Err(Outcome::SourceChanged);
    }
    Ok(TrashEntry {
        id,
        path,
        parent,
        payload,
        info,
        listed_payload: FileStamp::regular_or_folder(&ms)?,
        store: Birth::read(&store.base)?,
        tree,
    })
}

pub(super) fn list(root: &Path) -> Result<TrashListing, Outcome> {
    let home = home_path()?;
    list_at(root, &home, &data_home(&home))
}

fn list_at(root: &Path, home_path: &Path, data: &Path) -> Result<TrashListing, Outcome> {
    relative(home_path, root)?;
    let (home, mount_id) = home(home_path)?;
    walk_parent(&home, &relative(home_path, root)?, mount_id)?;
    let Some(store) = store(home_path, data, &home, mount_id, false)? else {
        return Ok(TrashListing::default());
    };
    store.lock(false)?;
    let mut result = TrashListing::default();
    let mut tree_budget = tree::LIST_TREE_BUDGET;
    // Use the pinned descriptors so a path substitution cannot change the
    // directory scanned. Count unavailable payloads and metadata-only items.
    for (index, entry) in fs::read_dir(format!("/proc/self/fd/{}", store.files.as_raw_fd()))
        .map_err(os)?
        .enumerate()
    {
        if index == LIST_BUDGET {
            result.unavailable += 1;
            break;
        }
        let entry = entry.map_err(os)?;
        match verified_entry_bounded(root, &store, entry.file_name(), &mut tree_budget) {
            Ok(entry) => result.entries.push(entry),
            Err(_) => result.unavailable += 1,
        }
    }
    for (index, info) in fs::read_dir(format!("/proc/self/fd/{}", store.info.as_raw_fd()))
        .map_err(os)?
        .enumerate()
    {
        if index == LIST_BUDGET {
            result.unavailable += 1;
            break;
        }
        let name = info.map_err(os)?.file_name();
        let Some(id) = name.as_bytes().strip_suffix(SUFFIX) else {
            continue;
        };
        let Ok(id) = component(OsStr::from_bytes(id)) else {
            continue;
        };
        if open_child(&store.files, &id, libc::O_PATH)
            .is_err_and(|e| e.raw_os_error() == Some(libc::ENOENT))
        {
            result.unavailable += 1;
        }
    }
    result
        .entries
        .sort_by(|left, right| left.name().cmp(right.name()).then(left.id.cmp(&right.id)));
    Ok(result)
}

pub(super) fn restore(
    root: &Path,
    entry: &TrashEntry,
) -> Result<(Directory, ChangedEntry), Outcome> {
    let home = home_path()?;
    restore_at(root, &home, &data_home(&home), entry)
}

fn restore_at(
    root: &Path,
    home_path: &Path,
    data: &Path,
    entry: &TrashEntry,
) -> Result<(Directory, ChangedEntry), Outcome> {
    restore_inner(root, home_path, data, entry, || {})
}

fn restore_inner(
    root: &Path,
    home_path: &Path,
    data: &Path,
    entry: &TrashEntry,
    after_restore_sync: impl FnOnce(),
) -> Result<(Directory, ChangedEntry), Outcome> {
    relative(home_path, root)?;
    let (home, mount_id) = home(home_path)?;
    let store = store(home_path, data, &home, mount_id, false)?.ok_or(Outcome::DirectoryChanged)?;
    store.lock(true)?;
    let store_identity = store.identities()?;
    let actual = verified_entry(root, &store, entry.id.clone())?;
    if &actual != entry {
        return Err(Outcome::SourceChanged);
    }
    let parent_path = entry.path.parent().ok_or(Outcome::Refused)?;
    let local_parts = relative(root, parent_path)?;
    let parts = relative(home_path, parent_path)?;
    let parent = walk_parent(&home, &parts, store.mount)?;
    if Birth::read(&parent)? != entry.parent {
        return Err(Outcome::DirectoryChanged);
    }
    let key = component(&entry.id)?;
    let original = component(entry.name())?;
    let actual = verified_entry(root, &store, entry.id.clone())?;
    if &actual != entry {
        return Err(Outcome::SourceChanged);
    }
    let current = walk_parent(&home, &parts, store.mount)?;
    if Birth::read(&current)? != entry.parent {
        return Err(Outcome::DirectoryChanged);
    }
    revalidate_store(home_path, data, &home, mount_id, store_identity)?;
    rename_no_replace_between(&store.files, &key, &parent, &original)?;
    sync_rename(&store.files, &parent)?;
    after_restore_sync();
    revalidate_store(home_path, data, &home, mount_id, store_identity)
        .map_err(|_| Outcome::NeedsVerification)?;
    let restored = (|| {
        if Birth::read(&walk_parent(&home, &parts, store.mount)?)? != entry.parent {
            return Err(Outcome::DirectoryChanged);
        }
        let pin = open_child(&parent, &original, libc::O_PATH).map_err(os)?;
        let metadata = file_meta(&pin)?;
        if metadata.is_dir() != entry.is_folder() || (!entry.is_folder() && !owned_regular(&metadata))
            || Birth::read(&pin)? != entry.payload || same_mount(&pin, store.mount).is_err() {
            return Err(Outcome::SourceChanged);
        }
        let directory = Directory::observed(root.to_owned(), local_parts, &file_meta(&parent)?)?;
        let source = Source::in_directory(&directory, entry.name().to_os_string(), &metadata)?;
        Ok((
            directory,
            ChangedEntry {
                name: entry.name().to_string_lossy().into_owned(),
                source: Some(source),
            },
        ))
    })()
    .map_err(|_: Outcome| Outcome::NeedsVerification)?;
    remove_info(&store.info, &info_name(&entry.id)?, entry.info)
        .map_err(|_| Outcome::NeedsVerification)?;
    Ok(restored)
}

/// A subset may already have been removed if a later payload fails. The
/// caller must re-list; never silently claim an uncertain payload was deleted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmptyTrashReport {
    pub requested: usize,
    pub removed: usize,
    pub failure: Option<Outcome>,
}

pub(super) fn empty(root: &Path, confirmed: &[TrashEntry]) -> EmptyTrashReport {
    match home_path() {
        Ok(home) => empty_at(root, &home, &data_home(&home), confirmed),
        Err(error) => EmptyTrashReport {requested:confirmed.len(), removed:0, failure:Some(error)},
    }
}

fn empty_at(root: &Path, home_path: &Path, data: &Path, confirmed: &[TrashEntry]) -> EmptyTrashReport {
    empty_inner(root, home_path, data, confirmed, || {})
}

fn empty_inner(
    root: &Path,
    home_path: &Path,
    data: &Path,
    confirmed: &[TrashEntry],
    before_unlink: impl FnOnce(),
) -> EmptyTrashReport {
    let mut removed = 0;
    let result = (|| -> Result<(), Outcome> {
        if confirmed.is_empty() { return Ok(()); }
        if confirmed.len() > LIST_BUDGET { return Err(Outcome::Refused); }
        relative(home_path, root)?;
        let (home, mount_id) = home(home_path)?;
        walk_parent(&home, &relative(home_path, root)?, mount_id)?;
        let opened = store(home_path, data, &home, mount_id, false)?.ok_or(Outcome::DirectoryChanged)?;
        opened.lock(true)?;
        let identities = opened.identities()?;
        let verify_store = || -> Result<(), Outcome> {
            revalidate_store(home_path, data, &home, mount_id, identities)
        };
        let mut seen = HashSet::new();
        let mut budget = tree::LIST_TREE_BUDGET;
        // The button confirmation must describe a concrete list snapshot,
        // not enumerate newly added or modified entries at deletion time.
        // Verify every selected record before modifying *anything*.
        for entry in confirmed {
            if !seen.insert(entry.key()) { return Err(Outcome::Refused); }
            if verified_entry_bounded(root, &opened, entry.id.clone(), &mut budget)? != *entry {
                return Err(Outcome::SourceChanged);
            }
        }
        before_unlink();
        budget = tree::LIST_TREE_BUDGET;
        for entry in confirmed {
            verify_store()?;
            let key = component(&entry.id)?;
            if verified_entry_bounded(root, &opened, entry.id.clone(), &mut budget)? != *entry {
                return Err(Outcome::SourceChanged);
            }
            let pin = open_child(&opened.files, &key, libc::O_PATH).map_err(os)?;
            // Collect the actual confirmed tree for safe ordered unlinks.
            let mut item_budget = tree::MAX_NODES;
            let capture = tree::Capture::collect(&pin, opened.mount, &mut item_budget)?;
            if entry.is_folder() && entry.tree.as_ref() != Some(&capture.summary())
                || FileStamp::regular_or_folder(&file_meta(&pin)?)? != entry.listed_payload
                || Birth::read(&pin)? != entry.payload {
                return Err(Outcome::SourceChanged);
            }
            // If a partial purge fails, leave the Trash record paired with
            // the remaining root so that it can be listed/restored.
            capture.purge(&opened.files, &key, opened.mount, &verify_store)?;
            verify_store().map_err(|_| Outcome::NeedsVerification)?;
            remove_info(&opened.info, &info_name(&entry.id)?, entry.info)
                .map_err(|_| Outcome::NeedsVerification)?;
            removed += 1;
        }
        Ok(())
    })();
    EmptyTrashReport { requested: confirmed.len(), removed, failure: result.err() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fixture {
        home: tempfile::TempDir,
        root: PathBuf,
        data: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            Self::with_prefix("veyra-trash-")
        }
        fn with_prefix(prefix: &str) -> Self {
            let home = tempfile::Builder::new()
                .prefix(prefix)
                .tempdir_in("/tmp")
                .unwrap();
            let root = home.path().join("visible");
            let data = home.path().join(".local/share");
            fs::create_dir(&root).unwrap();
            Self { home, root, data }
        }
        fn source(&self, parent: &Path, name: &OsStr) -> (Directory, Source) {
            let dir = Directory::inspect(self.root.clone(), relative(&self.root, parent).unwrap())
                .unwrap();
            let entry = Source::in_directory(
                &dir,
                name.to_os_string(),
                &fs::symlink_metadata(parent.join(name)).unwrap(),
            )
            .unwrap();
            (dir, entry)
        }
        fn trash(&self, directory: &Directory, source: &Source) -> Result<(), Outcome> {
            move_at(directory, source, self.home.path(), &self.data)
        }
        fn list(&self) -> TrashListing {
            list_at(&self.root, self.home.path(), &self.data).unwrap()
        }
        fn restore(&self, item: &TrashEntry) -> Result<(Directory, ChangedEntry), Outcome> {
            restore_at(&self.root, self.home.path(), &self.data, item)
        }
        fn item(&self) -> TrashEntry {
            let mut snapshot = self.list();
            assert_eq!(snapshot.entries.len(), 1);
            snapshot.entries.remove(0)
        }
        fn store_path(&self) -> PathBuf {
            self.data.join("Trash")
        }
    }

    #[test]
    fn missing_store_lists_empty_and_never_creates_hierarchy() {
        let fixture = Fixture::new();
        assert!(fixture.list().entries.is_empty());
        assert!(!fixture.home.path().join(".local").exists());
    }

    #[test]
    fn move_list_and_restore_preserve_raw_name_bytes_inode_and_bytes() {
        let fixture = Fixture::new();
        let name = OsStr::from_bytes(b"file-%+\n-\xff");
        let path = fixture.root.join(name);
        fs::write(&path, b"file body").unwrap();
        let before = fs::metadata(&path).unwrap().ino();
        let (directory, source) = fixture.source(&fixture.root, name);
        fixture.trash(&directory, &source).unwrap();
        let entry = fixture.item();
        assert!(!path.exists());
        assert_eq!(entry.name(), name);
        assert_eq!(entry.size(), 9);
        assert_eq!(
            fs::read(fixture.store_path().join("files").join(entry.key())).unwrap(),
            b"file body"
        );
        let record = fs::read_to_string(
            fixture
                .store_path()
                .join("info")
                .join(format!("{}.trashinfo", entry.key().to_str().unwrap())),
        )
        .unwrap();
        assert!(record.starts_with("[Trash Info]\n"));
        assert!(record.contains("%25%2B%0A-%FF"));
        assert_eq!(field(&record, "DeletionDate=").unwrap().len(), 19);
        let (restored_to, restored) = fixture.restore(&entry).unwrap();
        assert_eq!(restored_to, directory);
        assert_eq!(restored.source.unwrap().key(), name);
        assert_eq!(fs::metadata(&path).unwrap().ino(), before);
        assert_eq!(fs::read(&path).unwrap(), b"file body");
        let after = fixture.list();
        assert!(after.entries.is_empty());
        assert_eq!(after.unavailable, 0);
    }

    #[test]
    fn folder_roundtrip_keeps_nested_raw_names_inodes_and_bytes() {
        let fixture = Fixture::new();
        let name = OsStr::from_bytes(b"folder-%+\n-\xff");
        let path = fixture.root.join(name);
        let nested = path.join(OsStr::from_bytes(b".hidden-\xff"));
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("язык.txt"), b"nested data").unwrap();
        fs::write(path.join("empty"), b"").unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let child_inode = fs::metadata(nested.join("язык.txt")).unwrap().ino();
        let (dir, source) = fixture.source(&fixture.root, name);
        fixture.trash(&dir, &source).unwrap();
        assert!(!path.exists());
        let entry = fixture.item();
        assert!(entry.is_folder());
        assert_eq!(entry.name(), name);
        assert_eq!(entry.size(), 11);
        let moved = fixture.store_path().join("files").join(entry.key());
        assert_eq!(fs::metadata(&moved).unwrap().ino(), inode);
        assert_eq!(
            fs::metadata(moved.join(OsStr::from_bytes(b".hidden-\xff")).join("язык.txt"))
                .unwrap().ino(), child_inode
        );
        let info = fs::read_to_string(
            fixture.store_path().join("info").join(format!("{}.trashinfo", entry.key().to_str().unwrap())),
        ).unwrap();
        assert_eq!(field(&info, "X-Veyra-Version="), Some("2"));
        assert_eq!(field(&info, "X-Veyra-Kind="), Some("directory"));
        // A same-name folder conflict never merges or overwrites either tree.
        fs::create_dir(&path).unwrap();
        fs::write(path.join("existing"), b"not touched").unwrap();
        assert_eq!(fixture.restore(&entry).unwrap_err(), Outcome::AlreadyExists);
        assert_eq!(fs::read(path.join("existing")).unwrap(), b"not touched");
        fs::remove_file(path.join("existing")).unwrap();
        fs::remove_dir(&path).unwrap();
        let (destination, changed) = fixture.restore(&entry).unwrap();
        assert_eq!(destination, dir);
        assert!(changed.source.unwrap().can_copy_folder());
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        assert_eq!(fs::metadata(nested.join("язык.txt")).unwrap().ino(), child_inode);
        assert_eq!(fs::read(nested.join("язык.txt")).unwrap(), b"nested data");
        assert!(fixture.list().entries.is_empty());
        assert_eq!(fixture.list().unavailable, 0);
    }

    #[test]
    fn unsupported_nested_objects_and_live_journals_never_enter_trash() {
        let fixture = Fixture::new();
        let folder = fixture.root.join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("ordinary"), b"preserve").unwrap();
        fs::write(fixture.root.join("outside"), b"outside").unwrap();
        symlink(fixture.root.join("outside"), folder.join("symlink")).unwrap();
        let (dir, source) = fixture.source(&fixture.root, OsStr::new("folder"));
        assert_eq!(fixture.trash(&dir, &source), Err(Outcome::Refused));
        assert!(!fixture.store_path().exists());
        fs::remove_file(folder.join("symlink")).unwrap();
        fs::hard_link(fixture.root.join("outside"), folder.join("hardlink")).unwrap();
        let (dir, source) = fixture.source(&fixture.root, OsStr::new("folder"));
        assert_eq!(fixture.trash(&dir, &source), Err(Outcome::Refused));
        fs::remove_file(folder.join("hardlink")).unwrap();
        fs::create_dir(folder.join(".veyra-transfer-fixture")).unwrap();
        let (dir, source) = fixture.source(&fixture.root, OsStr::new("folder"));
        assert_eq!(fixture.trash(&dir, &source), Err(Outcome::Refused));
        assert_eq!(fs::read(folder.join("ordinary")).unwrap(), b"preserve");
        assert_eq!(fs::read(fixture.root.join("outside")).unwrap(), b"outside");
        assert!(!fixture.store_path().exists());
        // A synthetic small scan budget is enforced before collecting more.
        fs::remove_dir(folder.join(".veyra-transfer-fixture")).unwrap();
        let pin = File::open(&folder).unwrap();
        let mut budget = 1;
        assert!(matches!(
            tree::Capture::collect(&pin, mount(&pin).unwrap(), &mut budget),
            Err(Outcome::Refused)
        ));
    }

    #[test]
    fn nested_file_change_invalidates_old_restore_and_empty_confirmation() {
        let fixture = Fixture::new();
        let folder = fixture.root.join("folder");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("nested/file"), b"old bytes").unwrap();
        let (dir, source) = fixture.source(&fixture.root, OsStr::new("folder"));
        fixture.trash(&dir, &source).unwrap();
        let confirmed = fixture.item();
        let location = fixture.store_path().join("files").join(confirmed.key());
        fs::write(location.join("nested/file"), b"new bytes").unwrap();
        assert_eq!(fixture.restore(&confirmed).unwrap_err(), Outcome::SourceChanged);
        let rejected = empty_at(&fixture.root, fixture.home.path(), &fixture.data, &[confirmed]);
        assert_eq!(rejected, EmptyTrashReport {requested:1,removed:0,failure:Some(Outcome::SourceChanged)});
        assert_eq!(fs::read(location.join("nested/file")).unwrap(), b"new bytes");
        let fresh = fixture.item();
        fixture.restore(&fresh).unwrap();
        assert_eq!(fs::read(folder.join("nested/file")).unwrap(), b"new bytes");
    }

    #[test]
    fn confirmed_only_empty_removes_verified_file_and_folder_leaves_external_and_new() {
        let fixture = Fixture::new();
        let folder = fixture.root.join("folder");
        fs::create_dir_all(folder.join("sub/empty-folder")).unwrap();
        fs::write(folder.join("sub/a"), b"a").unwrap();
        fs::write(folder.join("b"), b"bbb").unwrap();
        fs::write(fixture.root.join("file"), b"old file").unwrap();
        for name in ["folder","file"] {
            let (dir, source) = fixture.source(&fixture.root, OsStr::new(name));
            fixture.trash(&dir, &source).unwrap();
        }
        let confirmed = fixture.list().entries;
        assert_eq!(confirmed.len(), 2);
        let store = fixture.store_path();
        fs::write(store.join("files/stranger"), b"stranger payload").unwrap();
        fs::write(store.join("info/stranger.trashinfo"), b"unknown record").unwrap();
        fs::write(fixture.root.join("new"), b"newly trashed item").unwrap();
        let (dir, source) = fixture.source(&fixture.root, OsStr::new("new"));
        fixture.trash(&dir, &source).unwrap();
        let report = empty_at(&fixture.root, fixture.home.path(), &fixture.data, &confirmed);
        assert_eq!(report, EmptyTrashReport {requested:2,removed:2,failure:None});
        for entry in confirmed {
            assert!(!store.join("files").join(entry.key()).exists());
            assert!(!store.join("info").join(format!("{}.trashinfo", entry.key().to_str().unwrap())).exists());
        }
        assert_eq!(fs::read(store.join("files/stranger")).unwrap(), b"stranger payload");
        assert_eq!(fs::read(store.join("info/stranger.trashinfo")).unwrap(), b"unknown record");
        let left = fixture.list();
        assert_eq!(left.entries.len(),1);
        assert_eq!(left.entries[0].name(),OsStr::new("new"));
        assert_eq!(left.unavailable,1);
        fixture.restore(&left.entries[0]).unwrap();
        assert_eq!(fs::read(fixture.root.join("new")).unwrap(),b"newly trashed item");
    }

    #[test]
    fn checked_empty_preflight_does_not_delete_any_if_later_snapshot_stale() {
        let fixture = Fixture::new();
        for name in ["a", "z"] {
            fs::write(fixture.root.join(name), b"old").unwrap();
            let (dir,source) = fixture.source(&fixture.root,OsStr::new(name));
            fixture.trash(&dir,&source).unwrap();
        }
        let entries = fixture.list().entries;
        let payload = fixture.store_path().join("files").join(entries[1].key());
        fs::write(&payload,b"changed").unwrap();
        let report = empty_at(&fixture.root,fixture.home.path(),&fixture.data,&entries);
        assert_eq!(report,EmptyTrashReport {requested:2,removed:0,failure:Some(Outcome::SourceChanged)});
        assert_eq!(fs::read(fixture.store_path().join("files").join(entries[0].key())).unwrap(),b"old");
        assert_eq!(fs::read(&payload).unwrap(),b"changed");
    }

    #[test]
    fn replacement_after_confirmation_is_not_deleted_and_record_remains() {
        let fixture = Fixture::new();
        fs::write(fixture.root.join("file"), b"original").unwrap();
        let (dir,source)=fixture.source(&fixture.root,OsStr::new("file"));
        fixture.trash(&dir,&source).unwrap();
        let entry=fixture.item();
        let payload=fixture.store_path().join("files").join(entry.key());
        let saved=fixture.home.path().join("original-saved");
        let report=empty_inner(&fixture.root,fixture.home.path(),&fixture.data,&[entry],|| {
            fs::rename(&payload,&saved).unwrap();
            fs::write(&payload,b"replacement").unwrap();
        });
        assert_eq!(report.removed,0);
        assert!(report.failure.is_some());
        assert_eq!(fs::read(&payload).unwrap(),b"replacement");
        assert_eq!(fs::read(&saved).unwrap(),b"original");
        assert_eq!(fixture.list().unavailable,1);
    }

    #[test]
    fn partial_purge_retains_verified_remaining_folder_for_restore() {
        let fixture = Fixture::new();
        let folder=fixture.root.join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"),b"keep a").unwrap();
        fs::write(folder.join("z"),b"delete z").unwrap();
        let (dir,source)=fixture.source(&fixture.root,OsStr::new("folder"));
        fixture.trash(&dir,&source).unwrap();
        let entry=fixture.item();
        let (home,mount_id)=home(fixture.home.path()).unwrap();
        let opened=store(fixture.home.path(),&fixture.data,&home,mount_id,false).unwrap().unwrap();
        opened.lock(true).unwrap();
        let key=component(entry.key()).unwrap();
        let pin=open_child(&opened.files,&key,libc::O_PATH).unwrap();
        let mut budget=tree::MAX_NODES;
        let capture=tree::Capture::collect(&pin,mount_id,&mut budget).unwrap();
        let mut calls=0;
        let result=capture.purge(&opened.files,&key,mount_id,|| {
            calls+=1;
            if calls>1 { Err(Outcome::NeedsVerification) } else { Ok(()) }
        });
        assert_eq!(result,Err(Outcome::NeedsVerification));
        drop(opened);
        let fresh=fixture.item();
        assert_ne!(entry,fresh);
        fixture.restore(&fresh).unwrap();
        assert_eq!(fs::read(folder.join("a")).unwrap(),b"keep a");
        assert!(!folder.join("z").exists());
    }

    #[test]
    fn conflicts_links_and_parent_replacement_leave_payload_available() {
        let fixture = Fixture::new();
        let parent = fixture.root.join("parent");
        fs::create_dir(&parent).unwrap();
        let path = parent.join("file");
        let other = parent.join("other");
        fs::write(&path, b"original").unwrap();
        fs::write(&other, b"unrelated").unwrap();
        let (directory, source) = fixture.source(&parent, OsStr::new("file"));
        fixture.trash(&directory, &source).unwrap();
        let item = fixture.item();

        fs::write(&path, b"collision").unwrap();
        assert_eq!(fixture.restore(&item).unwrap_err(), Outcome::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"collision");
        fs::remove_file(&path).unwrap();
        symlink(&other, &path).unwrap();
        assert_eq!(fixture.restore(&item).unwrap_err(), Outcome::AlreadyExists);
        assert_eq!(fs::read(&other).unwrap(), b"unrelated");

        fs::rename(&parent, fixture.root.join("old-parent")).unwrap();
        fs::create_dir(&parent).unwrap();
        assert_eq!(
            fixture.restore(&item).unwrap_err(),
            Outcome::DirectoryChanged
        );
        assert!(!path.exists());
        assert_eq!(fixture.item(), item);
    }

    #[test]
    fn unknown_orphans_and_untrusted_files_are_never_removed() {
        let fixture = Fixture::new();
        let path = fixture.root.join("invoice");
        fs::write(&path, b"original").unwrap();
        let (directory, source) = fixture.source(&fixture.root, OsStr::new("invoice"));
        fixture.trash(&directory, &source).unwrap();
        let item = fixture.item();
        let store = fixture.store_path();
        let key = item.key();
        let native_payload = store.join("files").join(key);
        let native_info = store
            .join("info")
            .join(format!("{}.trashinfo", key.to_str().unwrap()));
        let external_payload = store.join("files").join("external");
        let external_info = store.join("info").join("external.trashinfo");
        fs::write(&external_payload, b"external").unwrap();
        fs::write(
            &external_info,
            b"[Trash Info]\nPath=/untrusted\nDeletionDate=2026-01-01T20:00:00\n",
        )
        .unwrap();
        assert!(fixture.list().unavailable > 0);
        assert_eq!(fixture.item(), item);

        // Same concrete namespace as an interruption before trash rename or
        // after restore rename: payload is already at the original name.
        fs::rename(&native_payload, &path).unwrap();
        let interim = fixture.list();
        assert!(interim.entries.is_empty());
        assert_eq!(interim.unavailable, 2);
        assert!(native_info.is_file());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read(&external_payload).unwrap(), b"external");
        assert!(external_info.is_file());

        // Simulated missing-info case: leave the payload in files unchanged.
        fs::rename(&path, &native_payload).unwrap();
        fs::remove_file(&native_info).unwrap();
        assert!(fixture.list().entries.is_empty());
        assert_eq!(fs::read(&native_payload).unwrap(), b"original");
        assert!(external_info.is_file());
    }

    #[test]
    fn refuse_untrusted_directories_hardlinks_and_backing_store_sources() {
        let fixture = Fixture::new();
        let path = fixture.root.join("file");
        fs::write(&path, b"original").unwrap();
        fs::hard_link(&path, fixture.root.join("link")).unwrap();
        let (dir, linked) = fixture.source(&fixture.root, OsStr::new("file"));
        assert_eq!(fixture.trash(&dir, &linked), Err(Outcome::Refused));
        assert!(!fixture.store_path().exists());
        fs::remove_file(fixture.root.join("link")).unwrap();

        fs::set_permissions(&fixture.root, fs::Permissions::from_mode(0o777)).unwrap();
        let (dir, source) = fixture.source(&fixture.root, OsStr::new("file"));
        assert_eq!(fixture.trash(&dir, &source), Err(Outcome::Refused));
        assert!(!fixture.store_path().exists());
        fs::set_permissions(&fixture.root, fs::Permissions::from_mode(0o700)).unwrap();

        let (dir, source) = fixture.source(&fixture.root, OsStr::new("file"));
        fixture.trash(&dir, &source).unwrap();
        let item = fixture.item();
        let store = fixture.store_path();
        let dir = Directory::inspect(
            fixture.home.path().to_owned(),
            relative(fixture.home.path(), &store.join("files")).unwrap(),
        )
        .unwrap();
        let source = Source::in_directory(
            &dir,
            item.key().to_os_string(),
            &fs::symlink_metadata(store.join("files").join(item.key())).unwrap(),
        )
        .unwrap();
        assert_eq!(fixture.trash(&dir, &source), Err(Outcome::Refused));
    }

    #[test]
    fn refuses_stale_source_and_symlinked_trash() {
        let fixture = Fixture::new();
        let path = fixture.root.join("file");
        fs::write(&path, b"original").unwrap();
        let (dir, stale) = fixture.source(&fixture.root, OsStr::new("file"));
        fs::rename(&path, fixture.root.join("saved")).unwrap();
        fs::write(&path, b"replacement").unwrap();
        assert_eq!(fixture.trash(&dir, &stale), Err(Outcome::SourceChanged));
        let (dir, source) = fixture.source(&fixture.root, OsStr::new("file"));
        fs::create_dir_all(&fixture.data).unwrap();
        symlink(&fixture.root, fixture.store_path()).unwrap();
        assert_eq!(fixture.trash(&dir, &source), Err(Outcome::Refused));
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        assert!(!fixture.root.join("files").exists());
    }

    // This exact-test subprocess is only built by cargo test; production
    // has no trigger. The runner holds a private temp directory and leaves
    // the child blocked at the actual syscall boundary until Child::kill.
    #[test]
    fn dedicated_trash_interrupt_child() {
        let Ok(stage) = std::env::var("VEYRA_FIXTURE_TRASH_INTERRUPT") else {
            return;
        };
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let data = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
        assert_eq!(home.parent(), Some(Path::new("/tmp")));
        assert!(
            home.file_name()
                .unwrap()
                .as_bytes()
                .starts_with(b"veyra-trash-crash-")
        );
        assert_eq!(data, home.join(".local/share"));
        assert_eq!(
            fs::read(home.join("test-marker")).unwrap(),
            b"veyra-disposable-trash-fixture"
        );
        let root = home.join("visible");
        let boundary = || {
            eprintln!("VEYRA_TRASH_CHECKPOINT_REACHED");
            std::io::stdin().read_exact(&mut [0]).unwrap();
            panic!("checkpoint released without killing fixture child");
        };
        match stage.as_str() {
            "post-info" | "post-trash" | "post-info-folder" | "post-trash-folder" => {
                let name = if stage.ends_with("-folder") { "folder" } else { "file" };
                let dir = Directory::inspect(root.clone(), vec![]).unwrap();
                let src = Source::in_directory(
                    &dir,
                    name.into(),
                    &fs::symlink_metadata(root.join(name)).unwrap(),
                )
                .unwrap();
                move_inner(
                    &dir,
                    &src,
                    &home,
                    &data,
                    || {
                        if stage.starts_with("post-info") {
                            boundary();
                        }
                    },
                    || {
                        if stage.starts_with("post-trash") {
                            boundary();
                        }
                    },
                )
                .unwrap();
            }
            "post-restore" | "post-restore-folder" => {
                let mut listing = list_at(&root, &home, &data).unwrap();
                assert_eq!(listing.entries.len(), 1);
                let item = listing.entries.remove(0);
                restore_inner(&root, &home, &data, &item, boundary).unwrap();
            }
            "mid-empty-folder" => {
                let entry = list_at(&root, &home, &data).unwrap().entries.remove(0);
                assert!(entry.is_folder());
                let (home_fd,mount_id) = super::home(&home).unwrap();
                let opened = store(&home,&data,&home_fd,mount_id,false).unwrap().unwrap();
                opened.lock(true).unwrap();
                let expected=opened.identities().unwrap();
                let key=component(entry.key()).unwrap();
                let pin=open_child(&opened.files,&key,libc::O_PATH).unwrap();
                let mut budget=tree::MAX_NODES;
                let capture=tree::Capture::collect(&pin,mount_id,&mut budget).unwrap();
                assert_eq!(entry.tree.as_ref(),Some(&capture.summary()));
                let mut calls=0;
                capture.purge(&opened.files,&key,mount_id,|| {
                    calls+=1;
                    if calls==2 { boundary(); }
                    revalidate_store(&home,&data,&home_fd,mount_id,expected)
                }).unwrap();
            }
            _ => panic!("unknown fixture checkpoint"),
        }
        panic!("child never reached the requested checkpoint");
    }

    fn kill_fixture_at(fixture: &Fixture, stage: &str) {
        use std::{
            io::{BufRead, BufReader},
            os::unix::process::ExitStatusExt,
            process::{Command, Stdio},
            time::Duration,
        };
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "file_operations::trash::tests::dedicated_trash_interrupt_child",
                "--nocapture",
            ])
            .env("HOME", fixture.home.path())
            .env("XDG_DATA_HOME", &fixture.data)
            .env("VEYRA_FIXTURE_TRASH_INTERRUPT", stage)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (send, recv) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if line == "VEYRA_TRASH_CHECKPOINT_REACHED" {
                    let _ = send.send(());
                }
            }
        });
        let checkpoint = recv.recv_timeout(Duration::from_secs(10));
        let result = child.kill();
        let exit = child.wait().unwrap();
        reader.join().unwrap();
        checkpoint.expect("dedicated fixture subprocess reached checkpoint");
        result.unwrap();
        assert_eq!(exit.signal(), Some(libc::SIGKILL));
    }

    #[test]
    fn interruptions_at_real_operation_boundaries_preserve_data() {
        let fixture = Fixture::with_prefix("veyra-trash-crash-");
        fs::write(
            fixture.home.path().join("test-marker"),
            b"veyra-disposable-trash-fixture",
        )
        .unwrap();
        let path = fixture.root.join("file");
        fs::write(&path, b"keep me").unwrap();

        kill_fixture_at(&fixture, "post-info");
        assert_eq!(fs::read(&path).unwrap(), b"keep me");
        assert!(fixture.list().entries.is_empty());
        assert_eq!(fixture.list().unavailable, 1);

        kill_fixture_at(&fixture, "post-trash");
        assert!(!path.exists());
        let item = fixture.item();
        assert_eq!(item.name(), OsStr::new("file"));
        assert_eq!(fixture.list().unavailable, 1);

        kill_fixture_at(&fixture, "post-restore");
        assert_eq!(fs::read(&path).unwrap(), b"keep me");
        assert!(fixture.list().entries.is_empty());
        assert_eq!(fixture.list().unavailable, 2);
    }

    #[test]
    fn folder_crash_boundaries_preserve_raw_nested_data_and_partial_purge() {
        let fixture=Fixture::with_prefix("veyra-trash-crash-");
        fs::write(fixture.home.path().join("test-marker"),b"veyra-disposable-trash-fixture").unwrap();
        let folder=fixture.root.join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"),b"keep remaining").unwrap();
        fs::write(folder.join("z"),b"explicitly selected purge").unwrap();
        let before=fs::metadata(folder.join("a")).unwrap().ino();
        kill_fixture_at(&fixture,"post-info-folder");
        assert_eq!(fs::read(folder.join("a")).unwrap(),b"keep remaining");
        assert!(fixture.list().entries.is_empty());
        assert_eq!(fixture.list().unavailable,1);
        kill_fixture_at(&fixture,"post-trash-folder");
        assert!(!folder.exists());
        assert!(fixture.item().is_folder());
        kill_fixture_at(&fixture,"post-restore-folder");
        assert_eq!(fs::metadata(folder.join("a")).unwrap().ino(),before);
        assert_eq!(fs::read(folder.join("z")).unwrap(),b"explicitly selected purge");
        assert!(fixture.list().entries.is_empty());
        // Now a genuine killed subprocess at a permanent-delete boundary.
        let (dir,source)=fixture.source(&fixture.root,OsStr::new("folder"));
        fixture.trash(&dir,&source).unwrap();
        kill_fixture_at(&fixture,"mid-empty-folder");
        let remaining=fixture.item();
        assert!(remaining.is_folder());
        assert_eq!(remaining.size(),14);
        fixture.restore(&remaining).unwrap();
        assert_eq!(fs::read(folder.join("a")).unwrap(),b"keep remaining");
        assert_eq!(fs::metadata(folder.join("a")).unwrap().ino(),before);
        assert!(!folder.join("z").exists());
    }

    #[test]
    fn concurrent_private_store_lock_refuses_second_operation() {
        let fixture=Fixture::new();
        fs::write(fixture.root.join("file"),b"data").unwrap();
        let (dir,source)=fixture.source(&fixture.root,OsStr::new("file"));
        fixture.trash(&dir,&source).unwrap();
        let entry=fixture.item();
        let (home_fd,mount_id)=home(fixture.home.path()).unwrap();
        let first=store(fixture.home.path(),&fixture.data,&home_fd,mount_id,false).unwrap().unwrap();
        first.lock(true).unwrap();
        assert_eq!(fixture.restore(&entry).unwrap_err(),Outcome::Busy);
        assert_eq!(empty_at(&fixture.root,fixture.home.path(),&fixture.data,&[entry.clone()]).failure,Some(Outcome::Busy));
        drop(first);
        fixture.restore(&entry).unwrap();
        assert_eq!(fs::read(fixture.root.join("file")).unwrap(),b"data");
    }

    #[test]
    fn malformed_paths_are_never_normalized_or_double_decoded() {
        for value in [
            "/a/%2e/b",
            "/a/%2E%2e/b",
            "/a//b",
            "/a/%00b",
            "/%",
            "relative",
            "/a/",
        ] {
            assert!(decode(value).is_none(), "{value}");
        }
        assert_eq!(decode("/a/%252e"), Some(PathBuf::from("/a/%2e")));
        assert_eq!(decode("/a/+"), Some(PathBuf::from("/a/+")));
    }
}
