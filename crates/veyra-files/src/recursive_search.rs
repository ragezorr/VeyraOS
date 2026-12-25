//! Metadata-only recursive Files search. Scope and results are exact observed
//! directory/entry identities, not human-readable pathname strings. No helper
//! processes, content reads, mutations, mount crossings or symlink following.
use super::*;
use crate::storage::{self, Volume};
use std::{
    fs::ReadDir,
    sync::{
        Condvar, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const MAX_QUERY_BYTES: usize = 512;
const MAX_VISITED: usize = 50_000;
const MAX_RESULTS: usize = 2_048;
const MAX_DEPTH: usize = 32;
const TIME_BUDGET: Duration = Duration::from_secs(4);

/// Capture the currently displayed authorized directory. An external volume
/// must be a currently eligible USB/data volume, not the system volume.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchScope {
    directory: Directory,
    volume: Option<Volume>,
    mount: u64,
}

impl SearchScope {
    pub fn observe(directory: Directory, volume: Option<Volume>) -> Result<Self, Outcome> {
        validate_search_scope(&directory, volume.as_ref())?;
        let fd = scope_dir(&directory, volume.as_ref())?;
        let mount = storage::mount_id(&fd, libc::STATX_MNT_ID_UNIQUE)
            .map_err(|_| Outcome::Unsupported)?;
        Ok(Self { directory, volume, mount })
    }

    pub fn directory(&self) -> &Directory { &self.directory }

    pub fn volume(&self) -> Option<&Volume> { self.volume.as_ref() }

    pub fn is_volume(&self) -> bool { self.volume.is_some() }

    fn pin(&self) -> Result<File, Outcome> {
        validate_search_scope(&self.directory, self.volume.as_ref())?;
        if self.volume.as_ref().is_some_and(|v| !v.transfer_allowed(false)) {
            return Err(Outcome::Refused);
        }
        let fd = scope_dir(&self.directory, self.volume.as_ref())?;
        if !on_mount(&fd, self.mount)? {
            return Err(Outcome::DirectoryChanged);
        }
        Ok(fd)
    }

    /// Resolve descendants from this exact scope using kernel mount
    /// containment. A similar display path cannot retarget a hit.
    fn pin_parent(&self, relative: &[OsString]) -> Result<File, Outcome> {
        if relative.len() > MAX_DEPTH { return Err(Outcome::Refused); }
        pin_relative(&self.pin()?, self.mount, relative)
    }

    fn parent_parts(&self, relative: &[OsString]) -> Vec<OsString> {
        let mut parts = self.directory.parts.clone();
        parts.extend_from_slice(relative);
        parts
    }
}

fn validate_search_scope(dir: &Directory, volume: Option<&Volume>) -> Result<(), Outcome> {
    if dir.root == Path::new("/") || dir.parts.len() > 48 {
        return Err(Outcome::Refused);
    }
    // The browser supplies observations of home or an eligible user volume.
    // Do not offer a system-wide search over a protected filesystem tree.
    if let Some(v) = volume {
        if v.root.as_ref() != Some(&dir.root) || !v.browsable() || v.control.is_none() {
            return Err(Outcome::Refused);
        }
    } else if ["/proc", "/sys", "/dev", "/run", "/boot", "/efi"]
        .iter().any(|p| dir.root.starts_with(p)) {
        return Err(Outcome::Refused);
    }
    Ok(())
}

fn scope_dir(dir: &Directory, volume: Option<&Volume>) -> Result<File, Outcome> {
    let fd = if let Some(v) = volume {
        v.pin(&dir.parts).map_err(|_| Outcome::DirectoryChanged)?
    } else {
        dir.verified_fd()?
    };
    let meta = fd.metadata().map_err(|e| status(&e))?;
    if !meta.is_dir() || Identity::of(&meta) != dir.identity {
        return Err(Outcome::DirectoryChanged);
    }
    Ok(fd)
}

// Internal traversal uses the already-authorized start FD. Expensive USB
// eligibility and visible start-path checks are performed at job start/end,
// not for every nested directory.
fn pin_relative(root: &File, mount: u64, relative: &[OsString]) -> Result<File, Outcome> {
    let mut fd = root.try_clone().map_err(|e| status(&e))?;
    for part in relative {
        fd = confined(&fd, part, true).map_err(|e| match e.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTDIR | libc::EXDEV | libc::ELOOP) => Outcome::DirectoryChanged,
            _ => status(&e),
        })?;
        if !on_mount(&fd, mount)? { return Err(Outcome::DirectoryChanged); }
    }
    Ok(fd)
}

fn on_mount(fd: &File, mount: u64) -> Result<bool, Outcome> {
    storage::mount_id(fd, libc::STATX_MNT_ID_UNIQUE)
        .map(|observed| observed == mount)
        .map_err(|_| Outcome::Unsupported)
}

/// Each individual component is pinned. RESOLVE_NO_XDEV checks mount
/// transitions even for a bind mount of the same device/inode.
fn confined(parent: &File, name: &OsStr, directory: bool) -> io::Result<File> {
    let raw = component(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC
        | if directory { libc::O_DIRECTORY } else { 0 }) as u64;
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS
        | libc::RESOLVE_NO_MAGICLINKS | libc::RESOLVE_NO_XDEV;
    // SAFETY: parent FD is live; name and open_how remain valid for syscall.
    let fd = unsafe { libc::syscall(
        libc::SYS_openat2, parent.as_raw_fd(), raw.as_ptr(),
        &how, std::mem::size_of::<libc::open_how>(),
    ) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: syscall created a new FD; this File becomes its sole owner.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Kind {
    #[default]
    Any,
    File,
    Folder,
    Image,
    Document,
    Audio,
    Video,
    Archive,
    Code,
    Executable,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Query {
    /// Case-insensitive substring against filename, not contents or path.
    pub name: String,
    pub kind: Kind,
    /// Inclusive byte bounds, applicable to ordinary files only.
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Inclusive Unix seconds UTC; UI may convert local calendar dates.
    pub modified_after: Option<i64>,
    pub modified_before: Option<i64>,
    pub include_hidden: bool,
}

impl Query {
    pub fn named(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.name.trim().is_empty() && self.kind == Kind::Any
            && self.min_size.is_none() && self.max_size.is_none()
            && self.modified_after.is_none() && self.modified_before.is_none()
    }

    pub fn validate(&self) -> Result<(), Outcome> {
        if self.is_empty() || self.name.len() > MAX_QUERY_BYTES
            || self.name.contains('\0')
            || self.min_size.zip(self.max_size).is_some_and(|(a,b)| a>b)
            || self.modified_after.zip(self.modified_before).is_some_and(|(a,b)| a>b)
            || (self.kind == Kind::Folder && (self.min_size.is_some() || self.max_size.is_some())) {
            return Err(Outcome::InvalidName);
        }
        Ok(())
    }
}

/// Strict UTC calendar boundary for a user-facing date filter. The end of
/// day is inclusive; time zone is deliberately explicit, independent of host.
pub(crate) fn date_boundary(value:&str, end_of_day:bool)->Result<Option<i64>, &'static str> {
    let value=value.trim();
    if value.is_empty(){return Ok(None);}
    let b=value.as_bytes();
    const ERROR:&str="Дата должна быть в формате ГГГГ-ММ-ДД";
    if b.len()!=10 || b[4]!=b'-' || b[7]!=b'-'
        || !b[..4].iter().chain(&b[5..7]).chain(&b[8..]).all(u8::is_ascii_digit) {return Err(ERROR);}
    let y=value[..4].parse::<i64>().map_err(|_|ERROR)?;
    let m=value[5..7].parse::<i64>().map_err(|_|ERROR)?;
    let d=value[8..].parse::<i64>().map_err(|_|ERROR)?;
    let leap=y%4==0 && (y%100!=0 || y%400==0);
    let days=[31,if leap {29}else{28},31,30,31,30,31,31,30,31,30,31];
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=days[(m-1) as usize]).contains(&d) {return Err(ERROR);}
    let year=y-1;
    let epoch=1969_i64;
    let days_before=|yr:i64|yr*365+yr/4-yr/100+yr/400;
    let day=days_before(year)-days_before(epoch)+days[..(m-1) as usize].iter().sum::<i64>()+d-1;
    Ok(Some(day*86_400+if end_of_day{86_399}else{0}))
}

pub(crate) fn mib_bound(value:&str)->Result<Option<u64>, &'static str> {
    let value=value.trim();
    if value.is_empty(){return Ok(None);}
    if !value.bytes().all(|b|b.is_ascii_digit()) {return Err("Размер: целое число МиБ");}
    value.parse::<u64>().ok().and_then(|n|n.checked_mul(1024*1024)).map(Some)
        .ok_or("Размер слишком большой")
}

/// Validate filter combinations independently of whether the name/type fields
/// have been filled. Empty query itself remains prohibited by Query::validate.
pub(crate) fn validate_bounds(q:&Query)->Result<(), &'static str> {
    if q.min_size.zip(q.max_size).is_some_and(|(a,b)|a>b){return Err("Минимум размера больше максимума");}
    if q.modified_after.zip(q.modified_before).is_some_and(|(a,b)|a>b){return Err("Начальная дата позже конечной");}
    if q.kind==Kind::Folder && (q.min_size.is_some()||q.max_size.is_some()){return Err("Размер применяется только к файлам");}
    Ok(())
}

#[cfg(test)]
#[test]
fn strict_ui_filter_boundaries() {
    assert_eq!(date_boundary("1970-01-01",false),Ok(Some(0)));
    assert_eq!(date_boundary("1969-12-31",true),Ok(Some(-1)));
    assert_eq!(date_boundary("2000-02-29",false),Ok(Some(951782400)));
    assert_eq!(date_boundary("2000-02-29",true),Ok(Some(951868799)));
    for bad in ["1900-02-29","2026-02-30","2026-13-01","2026-01-00","0000-01-01","26-01-01","2026-1-01","+026-01-01","2026–01–01"] {
        assert!(date_boundary(bad,false).is_err(),"{bad}");
    }
    assert_eq!(date_boundary("  ",false),Ok(None));
    assert_eq!(mib_bound("0"),Ok(Some(0)));
    assert_eq!(mib_bound("2"),Ok(Some(2097152)));
    for bad in ["+1","-1","1.5","18446744073709551615"] {assert!(mib_bound(bad).is_err(),"{bad}");}
    let mut q=Query{min_size:Some(2),max_size:Some(1),..Query::default()};
    assert!(validate_bounds(&q).is_err());
    q.max_size=Some(2);q.kind=Kind::Folder;assert!(validate_bounds(&q).is_err());
    q.kind=Kind::File;q.modified_after=Some(10);q.modified_before=Some(9);assert!(validate_bounds(&q).is_err());
}

fn has_extension(name: &OsStr, known: &[&str]) -> bool {
    let ext = Path::new(name).extension().and_then(OsStr::to_str);
    ext.is_some_and(|e| known.iter().any(|candidate| e.eq_ignore_ascii_case(candidate)))
}

/// Extension categories are metadata hints, not trusted MIME/content detection.
fn kind_matches(kind: Kind, source: &Source) -> bool {
    let regular = source.can_copy_file();
    let name = source.key();
    match kind {
        Kind::Any => true,
        Kind::File => regular,
        Kind::Folder => source.can_copy_folder(),
        Kind::Image => regular && has_extension(name, &["png","jpg","jpeg","webp","gif","bmp","svg","avif","tif","tiff","heic"]),
        Kind::Document => regular && has_extension(name, &["pdf","doc","docx","odt","rtf","txt","md","csv","xls","xlsx","ods","ppt","pptx","odp","epub"]),
        Kind::Audio => regular && has_extension(name, &["mp3","ogg","opus","flac","wav","m4a","aac","aiff","wma"]),
        Kind::Video => regular && has_extension(name, &["mp4","mkv","webm","mov","avi","mpeg","mpg","m4v"]),
        Kind::Archive => regular && has_extension(name, &["zip","tar","gz","bz2","xz","zst","7z","rar","tgz","iso"]),
        Kind::Code => regular && has_extension(name, &["rs","c","h","cpp","hpp","py","js","ts","sh","json","toml","yaml","yml","html","css","java","go","rb","php"]),
        Kind::Executable => source.has_executable_mode(),
    }
}

fn matches(query: &Query, lower_name: &str, source: &Source) -> bool {
    if !lower_name.is_empty() && !source.key().to_string_lossy().to_lowercase().contains(lower_name) {
        return false;
    }
    if !kind_matches(query.kind, source) { return false; }
    if query.min_size.is_some() || query.max_size.is_some() {
        if !source.can_copy_file() || query.min_size.is_some_and(|m| source.size() < m)
            || query.max_size.is_some_and(|m| source.size() > m) { return false; }
    }
    let (modified, _) = source.modified();
    !query.modified_after.is_some_and(|m| modified < m)
        && !query.modified_before.is_some_and(|m| modified > m)
}

fn hidden(name: &OsStr) -> bool { name.as_bytes().starts_with(b".") }

fn reserved(name: &OsStr) -> bool {
    let name = name.as_bytes();
    name.starts_with(b".veyra-") || name.starts_with(b".Trash")
        || name == b".storage-fixtures"
}

/// No path is reconstructed from a display label. The full raw parent
/// relative path, parent identity and exact source metadata travel together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hit {
    pub parent: Directory,
    pub source: Source,
    /// Relative to the captured search directory (does not include filename).
    pub relative_parent: Vec<OsString>,
}

impl Hit {
    pub fn raw_path(&self) -> PathBuf {
        let mut p = self.parent.root.clone();
        p.extend(&self.parent.parts);
        p.push(self.source.key());
        p
    }

    pub fn relative_path(&self) -> PathBuf {
        let mut p: PathBuf = self.relative_parent.iter().collect();
        p.push(self.source.key());
        p
    }

    pub fn parent_parts(&self) -> &[OsString] { &self.parent.parts }

    /// Immediately before preview/open/transfer, verify the exact hit against
    /// the ORIGINAL current search scope. A stale result must not be opened by
    /// its old display path. Mutation workers perform their own final checks.
    pub fn revalidate(&self, scope: &SearchScope) -> Result<(Directory, Source), Outcome> {
        if self.parent.root != scope.directory.root
            || self.parent.parts != scope.parent_parts(&self.relative_parent)
            || self.source.parent != self.parent.identity {
            return Err(Outcome::Refused);
        }
        let parent = scope.pin_parent(&self.relative_parent)?;
        let parent_meta = parent.metadata().map_err(|e| status(&e))?;
        if Identity::of(&parent_meta) != self.parent.identity { return Err(Outcome::DirectoryChanged); }
        let fd = confined(&parent, self.source.key(), false)
            .map_err(|e| match e.raw_os_error() {
                Some(libc::ENOENT | libc::ENOTDIR | libc::EXDEV | libc::ELOOP) => Outcome::SourceChanged,
                _ => status(&e),
            })?;
        if !on_mount(&fd, scope.mount)? { return Err(Outcome::SourceChanged); }
        let meta = fd.metadata().map_err(|e| status(&e))?;
        let actual = Source::in_directory(&self.parent, self.source.key().to_owned(), &meta)
            .map_err(|_| Outcome::SourceChanged)?;
        if actual != self.source { return Err(Outcome::SourceChanged); }
        Ok((self.parent.clone(), self.source.clone()))
    }
}

/// Re-observe one explicitly requested hidden row, without enabling
/// hidden listings globally. Never reopen internal transaction directories.
pub(crate) fn revalidate_hidden(directory:&Directory,volume:Option<&Volume>,source:&Source)->bool {
    if !hidden(source.key()) || reserved(source.key()) || directory.parts.iter().any(|p|reserved(p)) {
        return false;
    }
    let Ok(scope)=SearchScope::observe(directory.clone(),volume.cloned()) else{return false;};
    Hit{parent:directory.clone(),source:source.clone(),relative_parent:vec![]}.revalidate(&scope).is_ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PartialReason {
    EntryLimit,
    ResultLimit,
    DepthLimit,
    Deadline,
    Inaccessible,
    Changed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SearchStatus {
    Complete,
    Partial(Vec<PartialReason>),
    Failed(Outcome),
}

#[derive(Clone, Debug, Default)]
pub struct Statistics {
    /// Count of all entries observed, including intentionally excluded ones.
    pub visited: usize,
    pub hidden_skipped: usize,
    pub links_or_special_skipped: usize,
    pub mount_skipped: usize,
    pub inaccessible: usize,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub generation: u64,
    pub scope: SearchScope,
    pub query: Query,
    pub hits: Vec<Hit>,
    pub status: SearchStatus,
    pub stats: Statistics,
}

#[derive(Clone, Copy)]
struct Limits {
    visited: usize,
    results: usize,
    depth: usize,
    budget: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self { visited: MAX_VISITED, results: MAX_RESULTS, depth: MAX_DEPTH, budget: TIME_BUDGET }
    }
}

struct Walk<'a, F: Fn() -> bool> {
    scope: &'a SearchScope,
    root: &'a File,
    query: &'a Query,
    lower_name: String,
    limits: Limits,
    start: Instant,
    live: &'a F,
    hits: Vec<Hit>,
    stats: Statistics,
    partial: Vec<PartialReason>,
}

impl<F: Fn() -> bool> Walk<'_, F> {
    fn partial(&mut self, reason: PartialReason) {
        if !self.partial.contains(&reason) { self.partial.push(reason); }
    }

    fn stopped(&mut self) -> bool {
        if !(self.live)() { return true; }
        if self.start.elapsed() >= self.limits.budget {
            self.partial(PartialReason::Deadline);
            return true;
        }
        if self.stats.visited >= self.limits.visited {
            self.partial(PartialReason::EntryLimit);
            return true;
        }
        false
    }

    fn inaccessible(&mut self) {
        self.stats.inaccessible += 1;
        self.partial(PartialReason::Inaccessible);
    }

    fn walk(&mut self, fd: &File, relative: &mut Vec<OsString>) -> Result<(), Outcome> {
        // Pin-before-traversal plus final visible-path verification. If a
        // subtree changes during traversal discard that subtree's hits.
        if self.stopped() { return Ok(()); }
        let start_meta = fd.metadata().map_err(|e| status(&e))?;
        let identity = Identity::of(&start_meta);
        let start_stamp = FileStamp::regular_or_folder(&start_meta)?;
        let parent = Directory::observed(
            self.scope.directory.root.clone(),
            self.scope.parent_parts(relative),
            &start_meta,
        )?;
        let start_hits = self.hits.len();
        let mut entries = match read_dir_fd(fd) {
            Ok(entries) => entries,
            Err(_) => { self.inaccessible(); return Ok(()); }
        };
        loop {
            if self.stopped() { break; }
            let Some(entry) = entries.next() else { break; };
            self.stats.visited += 1;
            let entry = match entry {
                Ok(e) => e,
                Err(_) => { self.inaccessible(); continue; }
            };
            let name = entry.file_name();
            if reserved(&name) || (!self.query.include_hidden && hidden(&name)) {
                self.stats.hidden_skipped += 1;
                continue;
            }
            let child = match confined(fd, &name, false) {
                Ok(child) => child,
                Err(e) => {
                    match e.raw_os_error() {
                        Some(libc::EXDEV) => self.stats.mount_skipped += 1,
                        Some(libc::ELOOP) => self.stats.links_or_special_skipped += 1,
                        Some(libc::ENOENT | libc::ENOTDIR) => self.partial(PartialReason::Changed),
                        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP) => return Err(Outcome::Unsupported),
                        _ => self.inaccessible(),
                    }
                    continue;
                }
            };
            let metadata = match child.metadata() {
                Ok(m) => m,
                Err(_) => { self.inaccessible(); continue; }
            };
            if !(metadata.is_dir() || metadata.is_file()) {
                self.stats.links_or_special_skipped += 1;
                continue;
            }
            if !on_mount(&child, self.scope.mount)? {
                self.stats.mount_skipped += 1;
                continue;
            }
            let source = Source::in_directory(&parent, name.clone(), &metadata)?;
            if matches(self.query, &self.lower_name, &source) {
                if self.hits.len() >= self.limits.results {
                    self.partial(PartialReason::ResultLimit);
                    break;
                }
                self.hits.push(Hit {
                    parent: parent.clone(),
                    source,
                    relative_parent: relative.clone(),
                });
            }
            if metadata.is_dir() {
                if relative.len() >= self.limits.depth {
                    self.partial(PartialReason::DepthLimit);
                    continue;
                }
                relative.push(name);
                // Check the visible directory before descending; the FD may
                // refer to an old detached subtree even on the same mount.
                let visible = pin_relative(self.root, self.scope.mount, relative)
                    .and_then(|v| v.metadata().map_err(|e| status(&e)))
                    .ok().is_some_and(|m| Identity::of(&m) == Identity::of(&metadata));
                if visible {
                    self.walk(&child, relative)?;
                } else {
                    self.partial(PartialReason::Changed);
                }
                relative.pop();
                if self.partial.contains(&PartialReason::ResultLimit) { break; }
            }
        }
        // Re-open exact directory while it is still in the scope. No stale
        // subtree results if the directory was deleted or moved.
        let after = pin_relative(self.root, self.scope.mount, relative)
            .and_then(|f|f.metadata().map_err(|e|status(&e)))
            .and_then(|meta| FileStamp::regular_or_folder(&meta)).ok();
        if after.is_none_or(|stamp| stamp.identity != identity) {
            self.hits.truncate(start_hits);
            self.partial(PartialReason::Changed);
        } else if after != Some(start_stamp) {
            // Contents changed without replacing this directory. Existing
            // hits remain individually revalidatable but are not exhaustive.
            self.partial(PartialReason::Changed);
        }
        Ok(())
    }
}

fn read_dir_fd(fd: &File) -> io::Result<ReadDir> {
    // The path resolves the still-held O_PATH descriptor, not a mutable
    // filename. Entries are opened relative to the actual FD above.
    std::fs::read_dir(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

fn search<F: Fn() -> bool>(
    generation: u64, scope: SearchScope, query: Query, limits: Limits, live: &F,
) -> Option<Reply> {
    if !live() { return None; }
    let result = query.validate().and_then(|_| scope.pin());
    let root = match result {
        Ok(v) => v,
        Err(error) => return live().then(|| Reply {
            generation, scope, query, hits: Vec::new(),
            status: SearchStatus::Failed(error), stats: Statistics::default(),
        }),
    };
    let (hits, status, stats) = {
        let mut walk = Walk {
            scope: &scope, root: &root, query: &query, lower_name: query.name.trim().to_lowercase(),
            limits, start: Instant::now(), live, hits: Vec::new(),
            stats: Statistics::default(), partial: Vec::new(),
        };
        let result = walk.walk(&root, &mut Vec::new());
        if !live() { return None; }
        let status = if let Err(error) = result {
            walk.hits.clear();
            SearchStatus::Failed(error)
        } else if let Err(error) = scope.pin() {
            walk.hits.clear();
            SearchStatus::Failed(error)
        } else if walk.partial.is_empty() {
            SearchStatus::Complete
        } else {
            SearchStatus::Partial(walk.partial)
        };
        // Stable visible ordering independent of incidental readdir order.
        walk.hits.sort_by(|a,b| a.relative_parent.cmp(&b.relative_parent)
            .then_with(|| a.source.key().cmp(b.source.key())));
        (walk.hits, status, walk.stats)
    };
    live().then(|| Reply { generation, scope, query, hits, status, stats })
}

struct Job { generation: u64, scope: SearchScope, query: Query }
#[derive(Default)]
struct Queue { job: Option<Job>, reply: Option<Reply> }
#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    generation: AtomicU64,
    closed: AtomicBool,
}
impl Shared {
    fn lock(&self) -> io::Result<MutexGuard<'_, Queue>> {
        self.queue.lock().map_err(|_| io::Error::other("search worker poisoned"))
    }
    fn advance(&self) -> Result<u64, Outcome> {
        self.generation.fetch_update(Ordering::AcqRel, Ordering::Acquire, |g|g.checked_add(1))
            .map(|g|g+1).map_err(|_| Outcome::Refused)
    }
    fn current(&self, generation: u64) -> bool {
        !self.closed.load(Ordering::Acquire) && self.generation.load(Ordering::Acquire) == generation
    }
}

/// One worker per Files window. Replaces queued requests and publishes only
/// the latest generation; no per-query threads or synchronous UI traversal.
/// Cancellation is cooperative at every visited entry/kernel call boundary.
pub struct Worker {
    door: UnixStream,
    shared: Arc<Shared>,
}
impl Worker {
    pub fn start() -> io::Result<Self> {
        let (door,mut bell) = UnixStream::pair()?;
        door.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let shared = Arc::new(Shared::default());
        let state = shared.clone();
        thread::Builder::new().name("veyra-recursive-search".into()).spawn(move || {
            loop {
                let job = {
                    let Ok(queue) = state.lock() else { return; };
                    let Ok(mut queue) = state.wake.wait_while(queue, |queue| {
                        queue.job.is_none() && !state.closed.load(Ordering::Acquire)
                    }) else { return; };
                    if state.closed.load(Ordering::Acquire) { return; }
                    let Some(job) = queue.job.take() else { continue; };
                    job
                };
                let generation = job.generation;
                let reply = search(generation, job.scope, job.query, Limits::default(), &||state.current(generation));
                if let Some(reply) = reply {
                    let Ok(mut queue) = state.lock() else { return; };
                    if state.current(generation) {
                        queue.reply = Some(reply);
                        // Existing unread notification suffices for latest
                        // reply. The UI drains and checks generation again.
                        let _ = bell.write(&[1]);
                    }
                }
            }
        })?;
        Ok(Self { door, shared })
    }

    pub fn fd(&self) -> i32 { self.door.as_raw_fd() }

    pub fn request(&self, scope: SearchScope, query: Query) -> Result<u64, Outcome> {
        query.validate()?;
        let mut queue = self.shared.lock().map_err(|_| Outcome::Failed)?;
        let generation = self.shared.advance()?;
        queue.reply = None;
        queue.job = Some(Job { generation, scope, query });
        self.shared.wake.notify_one();
        Ok(generation)
    }

    pub fn cancel(&self) {
        if let Ok(mut queue) = self.shared.lock() {
            let _ = self.shared.advance();
            queue.job = None;
            queue.reply = None;
        }
    }

    /// Poll fd() then take(); discard if no longer the current App generation
    /// or its Files tab/scope no longer matches.
    pub fn take(&mut self) -> Option<Reply> {
        let mut bytes = [0; 128];
        while self.door.read(&mut bytes).is_ok_and(|n|n>0) {}
        let mut queue = self.shared.lock().ok()?;
        queue.reply.take().filter(|reply| self.shared.current(reply.generation))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Synchronize with wait_while, so shutdown cannot lose its wake.
        if let Ok(mut queue) = self.shared.lock() {
            self.shared.closed.store(true, Ordering::Release);
            queue.job = None;
            queue.reply = None;
            self.shared.wake.notify_one();
        } else {
            self.shared.closed.store(true, Ordering::Release);
            self.shared.wake.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn scope(root: &Path) -> SearchScope {
        SearchScope::observe(Directory::inspect(root.to_owned(), vec![]).unwrap(), None).unwrap()
    }
    fn run(root: &Path, query: Query) -> Reply {
        search(1, scope(root), query, Limits::default(), &||true).unwrap()
    }

    #[test]
    fn recursive_filters_exact_raw_identity_and_revalidation() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("Docs")).unwrap();
        std::fs::write(root.path().join("Docs/ФАЙЛ.PDF"), b"abc").unwrap();
        std::fs::write(root.path().join("Docs/файл.txt"), b"larger file").unwrap();
        let q = Query { name:"файл".into(), kind:Kind::Document, min_size:Some(3), max_size:Some(3),
            ..Query::default() };
        let reply = run(root.path(), q);
        assert_eq!(reply.status, SearchStatus::Complete);
        assert_eq!(reply.hits.len(),1);
        let hit = &reply.hits[0];
        assert_eq!(hit.source.key(),"ФАЙЛ.PDF");
        assert_eq!(hit.relative_path(),Path::new("Docs/ФАЙЛ.PDF"));
        assert_eq!(hit.raw_path(),root.path().join("Docs/ФАЙЛ.PDF"));
        assert!(hit.revalidate(&reply.scope).is_ok());
        std::fs::write(root.path().join("Docs/ФАЙЛ.PDF"),b"changed").unwrap();
        assert_eq!(hit.revalidate(&reply.scope), Err(Outcome::SourceChanged));
        let raw=OsString::from_vec(b"raw-\xff.txt".to_vec());
        std::fs::write(root.path().join(&raw),b"x").unwrap();
        let reply=run(root.path(),Query::named("raw-"));
        assert_eq!(reply.hits[0].source.key(),raw);
    }

    #[test]
    fn hidden_links_specials_and_transaction_names_are_excluded() {
        let root=tempfile::tempdir().unwrap();
        let outside=tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("look.txt"),b"outside").unwrap();
        std::fs::create_dir(root.path().join(".hidden")).unwrap();
        std::fs::write(root.path().join(".hidden/look.txt"),b"hidden").unwrap();
        std::fs::create_dir(root.path().join(".veyra-transfer-secret")).unwrap();
        std::fs::write(root.path().join(".veyra-transfer-secret/look.txt"),b"reserved").unwrap();
        std::os::unix::fs::symlink(outside.path(),root.path().join("alias")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("look.txt"),root.path().join("look.txt")).unwrap();
        let fifo=CString::new(root.path().join("look-fifo").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe{libc::mkfifo(fifo.as_ptr(),0o600)},0);
        let reply=run(root.path(),Query::named("look"));
        assert!(reply.hits.is_empty());
        assert!(reply.stats.links_or_special_skipped>=3);
        let reply=run(root.path(),Query {name:"look".into(),include_hidden:true,..Query::default()});
        assert_eq!(reply.hits.len(),1);
        assert_eq!(reply.hits[0].relative_path(),Path::new(".hidden/look.txt"));
    }

    #[test]
    fn date_filters_and_invalid_ranges() {
        let root=tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a"),b"data").unwrap();
        let stamp=std::fs::metadata(root.path().join("a")).unwrap().mtime();
        let reply=run(root.path(),Query {modified_after:Some(stamp),modified_before:Some(stamp),
            kind:Kind::File,..Query::default()});
        assert_eq!(reply.hits.len(),1);
        let reply=run(root.path(),Query {modified_after:Some(stamp+1),..Query::default()});
        assert!(reply.hits.is_empty());
        assert_eq!(Query::default().validate(),Err(Outcome::InvalidName));
        assert_eq!(Query {min_size:Some(9),max_size:Some(1),..Query::default()}.validate(),Err(Outcome::InvalidName));
    }

    #[test]
    fn limits_and_cancellation_are_explicit() {
        let root=tempfile::tempdir().unwrap();
        for i in 0..5 { std::fs::write(root.path().join(format!("a{i}")),b"x").unwrap(); }
        let reply=search(1,scope(root.path()),Query::named("a"),Limits{results:2,..Limits::default()},&||true).unwrap();
        assert_eq!(reply.hits.len(),2);
        assert_eq!(reply.status,SearchStatus::Partial(vec![PartialReason::ResultLimit]));
        let reply=search(1,scope(root.path()),Query::named("a"),Limits{visited:2,..Limits::default()},&||true).unwrap();
        assert_eq!(reply.stats.visited,2);
        assert_eq!(reply.status,SearchStatus::Partial(vec![PartialReason::EntryLimit]));
        let reply=search(1,scope(root.path()),Query::named("a"),Limits{budget:Duration::ZERO,..Limits::default()},&||true).unwrap();
        assert!(matches!(reply.status,SearchStatus::Partial(_)));
        assert!(search(1,scope(root.path()),Query::named("a"),Limits::default(),&||false).is_none());
    }

    #[test]
    fn depth_limit_and_unreadable_dir_are_partial() {
        use std::os::unix::fs::PermissionsExt;
        let root=tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("outer/inner")).unwrap();
        std::fs::write(root.path().join("outer/inner/item"),b"a").unwrap();
        let reply=search(1,scope(root.path()),Query::named("item"),
            Limits{depth:1,..Limits::default()},&||true).unwrap();
        assert_eq!(reply.status,SearchStatus::Partial(vec![PartialReason::DepthLimit]));
        assert!(reply.hits.is_empty());
        if unsafe { libc::geteuid() } != 0 {
            std::fs::set_permissions(root.path().join("outer"),std::fs::Permissions::from_mode(0o000)).unwrap();
            let result=run(root.path(),Query::named("item"));
            std::fs::set_permissions(root.path().join("outer"),std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(result.status,SearchStatus::Partial(vec![PartialReason::Inaccessible]));
        }
    }

    #[test]
    fn mount_boundary_and_system_scope_refused_without_scanning() {
        // Only metadata of existing kernel mount handles; no system or
        // device contents are listed/read and no mount operation is made.
        let root=File::open("/").unwrap();
        let proc=File::open("/proc").unwrap();
        let root_mount=storage::mount_id(&root,libc::STATX_MNT_ID_UNIQUE).unwrap();
        if storage::mount_id(&proc,libc::STATX_MNT_ID_UNIQUE).unwrap()!=root_mount {
            assert_eq!(confined(&root,OsStr::new("proc"),true).unwrap_err().raw_os_error(),Some(libc::EXDEV));
        }
        let observed=Directory::observed(PathBuf::from("/"),vec![],&root.metadata().unwrap()).unwrap();
        assert!(matches!(SearchScope::observe(observed,None),Err(Outcome::Refused)));
    }

    #[test]
    fn replaced_parent_does_not_retarget_hit() {
        let root=tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("old")).unwrap();
        std::fs::write(root.path().join("old/item"),b"old").unwrap();
        let reply=run(root.path(),Query::named("item"));
        std::fs::rename(root.path().join("old"),root.path().join("renamed")).unwrap();
        std::fs::create_dir(root.path().join("old")).unwrap();
        std::fs::write(root.path().join("old/item"),b"new").unwrap();
        assert_eq!(reply.hits[0].revalidate(&reply.scope),Err(Outcome::DirectoryChanged));
    }

    #[test]
    fn latest_generation_only_and_cancel() {
        let root=tempfile::tempdir().unwrap();
        for i in 0..100 { std::fs::write(root.path().join(format!("old-{i}")),b"a").unwrap(); }
        std::fs::write(root.path().join("latest"),b"z").unwrap();
        let mut worker=Worker::start().unwrap();
        let first=worker.request(scope(root.path()),Query::named("old")).unwrap();
        let second=worker.request(scope(root.path()),Query::named("latest")).unwrap();
        assert!(second>first);
        let mut poll=libc::pollfd {fd:worker.fd(),events:libc::POLLIN,revents:0};
        assert_eq!(unsafe{libc::poll(&mut poll,1,5000)},1);
        let mut reply=worker.take();
        // A stale first wake is allowed but must never publish stale data.
        if reply.is_none() {
            assert_eq!(unsafe{libc::poll(&mut poll,1,5000)},1);
            reply=worker.take();
        }
        let reply=reply.unwrap();
        assert_eq!(reply.generation,second);
        assert_eq!(reply.hits.len(),1);
        assert_eq!(reply.hits[0].source.key(),"latest");
        worker.request(scope(root.path()),Query::named("old")).unwrap();
        worker.cancel();
        thread::sleep(Duration::from_millis(15));
        assert!(worker.take().is_none());
    }
}
