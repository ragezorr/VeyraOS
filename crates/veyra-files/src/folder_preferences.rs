//! Bounded, private view preferences. Keys are opaque raw path bytes, never
//! interpreted as operation targets. The store has no authority over a mount.
use super::{FolderView, GroupKey, SortKey, SortSpec};
use crate::view::ViewStyle;
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString},
    fs::File,
    io::{self, Read, Write},
    os::{fd::{AsRawFd, FromRawFd}, unix::{ffi::OsStrExt, fs::MetadataExt}},
    path::{Component, Path},
};

const MAGIC: &str = "VEYRA-FILES-VIEW-1";
const MAX_BYTES: usize = 1_048_576;
const MAX_RECORDS: usize = 96;
const MAX_KEY: usize = 4096;
const DATA: &CStr = c"views.v1";
const LOCK: &CStr = c"views.lock";
// Drop must explicitly release flock even if a concurrent crash-test fork
// inherited the same open-file description and kept a duplicate fd alive.
struct ExclusiveLock(File);
impl Drop for ExclusiveLock {
    fn drop(&mut self) {
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN); }
    }
}
type Values = BTreeMap<Vec<u8>, Preference>;

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) struct Preference {
    pub sort: Option<SortSpec>,
    pub view: Option<FolderView>,
    pub group: Option<GroupKey>,
}
pub(super) struct Store {
    directory: Option<File>,
    pub values: Values,
}
fn error(text: &'static str) -> io::Error { io::Error::other(text) }
fn open_at(parent: &File, name: &CStr, flags: i32, mode: u32) -> io::Result<File> {
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn own_dir(file: &File, private: bool) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() }
        || if private { meta.mode() & 0o7777 != 0o700 } else { meta.mode() & 0o022 != 0 }
    { return Err(error("untrusted preference directory")); }
    Ok(())
}
fn own_file(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1
    { return Err(error("untrusted preference file")); }
    Ok(())
}
fn open_directory(parent: &File, name: &CStr, create: bool) -> io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK;
    match open_at(parent, name, flags, 0) {
        Ok(dir) => Ok(dir),
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
            own_dir(parent, false)?;
            let ret = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
            if ret != 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::AlreadyExists { return Err(e); }
            }
            open_at(parent, name, flags, 0)
        }
        Err(e) => Err(e),
    }
}
fn private_folder(path: &Path) -> io::Result<File> {
    if !path.is_absolute() { return Err(error("relative preference path")); }
    let mut dir = File::open("/")?;
    for part in path.components().skip(1) {
        let Component::Normal(name) = part else { return Err(error("invalid preference path")); };
        let name = CString::new(name.as_bytes()).map_err(|_| error("invalid preference path"))?;
        dir = open_directory(&dir, &name, true)?;
    }
    own_dir(&dir, false)?;
    let dir = open_directory(&dir, c"veyra-files", true)?;
    own_dir(&dir, true)?;
    Ok(dir)
}
fn parse(data: &[u8]) -> io::Result<Values> {
    let text = std::str::from_utf8(data).map_err(|_| error("bad preference encoding"))?;
    let mut lines = text.lines();
    if lines.next() != Some(MAGIC) { return Err(error("bad preference header")); }
    let mut values = Values::new();
    for line in lines {
        if values.len() >= MAX_RECORDS { return Err(error("too many preferences")); }
        let mut f = line.split_ascii_whitespace();
        let key = f.next().ok_or_else(|| error("missing preference key"))?;
        if key.len() % 2 != 0 || key.is_empty() || key.len() > MAX_KEY * 2 {
            return Err(error("bad preference key"));
        }
        let raw = key.as_bytes().chunks_exact(2).map(|pair| {
            let hi = (pair[0] as char).to_digit(16).ok_or_else(|| error("bad preference key"))?;
            let lo = (pair[1] as char).to_digit(16).ok_or_else(|| error("bad preference key"))?;
            Ok((hi * 16 + lo) as u8)
        }).collect::<io::Result<Vec<_>>>()?;
        let sort = match f.next() {
            Some("-") => None,
            Some(s) if s.len() == 2 => {
                let key = match s.as_bytes()[0] {
                    b'n' => SortKey::Name, b'm' => SortKey::Modified,
                    b'k' => SortKey::Kind, b's' => SortKey::Size,
                    _ => return Err(error("bad sort preference")),
                };
                let descending = match s.as_bytes()[1] {
                    b'0' => false, b'1' => true,
                    _ => return Err(error("bad sort direction")),
                };
                Some(SortSpec { key, descending })
            }
            _ => return Err(error("bad sort preference")),
        };
        let style = f.next().ok_or_else(|| error("missing view style"))?;
        let size = f.next().ok_or_else(|| error("missing icon size"))?;
        let view = match (style, size) {
            ("-", "-") => None,
            (style, size) => {
                let style = match style {
                    "g" => ViewStyle::Grid, "l" => ViewStyle::List,
                    "c" => ViewStyle::Column, "a" => ViewStyle::Gallery,
                    _ => return Err(error("bad style")),
                };
                let icon_size = size.parse::<u16>().map_err(|_| error("bad icon size"))?;
                if !(32..=128).contains(&icon_size) { return Err(error("bad icon size")); }
                Some(FolderView { style, icon_size })
            }
        };
        // Legacy V1 records have no group field; the optional trailing token
        // leaves the existing private store, raw key and atomic merge intact.
        let group=match f.next(){None=>None,Some(token)=>Some(GroupKey::from_token(token).ok_or_else(||error("bad group preference"))?)};
        if f.next().is_some() || values.insert(raw, Preference { sort, view, group }).is_some() {
            return Err(error("duplicate or malformed preference"));
        }
    }
    Ok(values)
}
fn serialize(values: &Values) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut data = format!("{MAGIC}\n");
    for (key, value) in values {
        for byte in key { let _ = write!(&mut data, "{byte:02x}"); }
        match value.sort {
            None => data.push_str(" -"),
            Some(s) => {
                let k = match s.key {
                    SortKey::Name => 'n', SortKey::Modified => 'm',
                    SortKey::Kind => 'k', SortKey::Size => 's',
                };
                let _ = write!(&mut data, " {k}{}", u8::from(s.descending));
            }
        }
        match value.view {
            None => data.push_str(" - -"),
            Some(v) => {
                let k = match v.style {
                    ViewStyle::Grid => 'g', ViewStyle::List => 'l',
                    ViewStyle::Column => 'c', ViewStyle::Gallery => 'a',
                };
                let _ = write!(&mut data, " {k} {}", v.icon_size);
            }
        }
        if let Some(group)=value.group {let _=write!(&mut data," {}",group.token());}
        data.push('\n');
    }
    data.into_bytes()
}
fn read_values(dir: &File) -> io::Result<Values> {
    let file = match open_at(dir, DATA, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Values::new()),
        Err(e) => return Err(e),
    };
    own_file(&file)?;
    if file.metadata()?.len() > MAX_BYTES as u64 { return Err(error("large preference file")); }
    let mut data = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut data)?;
    if data.len() > MAX_BYTES { return Err(error("large preference file")); }
    parse(&data)
}
fn save(dir: &File, values: &Values) -> io::Result<()> {
    let data = serialize(values);
    if data.len() > MAX_BYTES { return Err(error("large preferences")); }
    let mut nonce = [0u8; 16];
    if unsafe { libc::getrandom(nonce.as_mut_ptr().cast(), nonce.len(), 0) } != nonce.len() as isize {
        return Err(error("preference nonce failed"));
    }
    let name = CString::new(format!(".views-{:032x}.tmp", u128::from_ne_bytes(nonce))).unwrap();
    let mut file = open_at(dir, &name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
    let result = (|| {
        own_file(&file)?;
        file.write_all(&data)?;
        file.sync_all()?;
        // A malformed/untrusted existing store is never silently overwritten.
        read_values(dir)?;
        let ret = unsafe { libc::renameat(dir.as_raw_fd(), name.as_ptr(), dir.as_raw_fd(), DATA.as_ptr()) };
        if ret != 0 { return Err(io::Error::last_os_error()); }
        dir.sync_all()
    })();
    if result.is_err() {
        unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0); }
    }
    result
}
impl Store {
    pub fn disabled() -> Self { Self { directory: None, values: Values::new() } }
    pub fn from_environment() -> Self {
        let path = std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()).map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| std::path::PathBuf::from(p).join(".config")));
        path.and_then(|p| Self::at(&p).ok()).unwrap_or_else(Self::disabled)
    }
    pub fn at(path: &Path) -> io::Result<Self> {
        let directory = private_folder(path)?;
        let values = read_values(&directory)?;
        Ok(Self { directory: Some(directory), values })
    }
    /// Merge against the newest store under a nonblocking inter-window lock;
    /// then atomically publish. A failed write preserves existing disk data.
    pub fn update(&mut self, key: Vec<u8>, update: impl Fn(&mut Preference)) -> io::Result<()> {
        if key.is_empty() || key.len() > MAX_KEY { return Err(error("bad preference key")); }
        let Some(directory) = &self.directory else { return Err(error("preference storage unavailable")); };
        let lock = open_at(directory, LOCK, libc::O_RDWR | libc::O_CREAT | libc::O_NONBLOCK, 0o600)?;
        own_file(&lock)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let _guard = ExclusiveLock(lock);
        let mut values = read_values(directory)?;
        update(values.entry(key.clone()).or_default());
        while values.len() > MAX_RECORDS || serialize(&values).len() > MAX_BYTES {
            let Some(evict) = values.keys().find(|k| **k != key).cloned() else { return Err(error("preference too large")); };
            values.remove(&evict);
        }
        save(directory, &values)?;
        self.values = values;
        // RAII explicitly unlocks before dropping the owned descriptor.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn optional_group_token_keeps_legacy_records_and_merges_independently()->io::Result<()>{
        let legacy=b"VEYRA-FILES-VIEW-1\n486f6d65 s1 l 64\n";
        let mut records=parse(legacy)?;
        let key=b"Home".to_vec();
        let original=records[&key];
        assert_eq!(original.group,None);
        records.get_mut(&key).unwrap().group=Some(GroupKey::Kind);
        let latest=parse(&serialize(&records))?;
        assert_eq!(latest[&key].group,Some(GroupKey::Kind));
        assert_eq!(latest[&key].sort,original.sort);
        assert_eq!(latest[&key].view,original.view);
        assert!(parse(b"VEYRA-FILES-VIEW-1\n48 - - - invalid\n").is_err());
        Ok(())
    }
    #[test]
    fn secure_private_atomic_merge_and_raw_keys() -> io::Result<()> {
        let config = tempfile::tempdir()?;
        let mut a = Store::at(config.path())?;
        let mut b = Store::at(config.path())?;
        let key = b"H/raw\xff\npath".to_vec();
        a.update(key.clone(), |p| p.sort = Some(SortSpec { key: SortKey::Size, descending: true }))?;
        b.update(key.clone(), |p| p.view = Some(FolderView { style: ViewStyle::Gallery, icon_size: 96 }))?;
        let actual = Store::at(config.path())?;
        let p = actual.values[&key];
        assert_eq!(p.sort.unwrap().key, SortKey::Size);
        assert_eq!(p.view.unwrap().style, ViewStyle::Gallery);
        let path = config.path().join("veyra-files/views.v1");
        assert_eq!(fs::metadata(path)?.mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(config.path().join("veyra-files"))?.mode() & 0o777, 0o700);
        Ok(())
    }
    #[test]
    fn unlock_even_with_inherited_description_and_refuse_real_held_lock() -> io::Result<()> {
        let config = tempfile::tempdir()?;
        let mut store = Store::at(config.path())?;
        let lock = open_at(store.directory.as_ref().unwrap(), LOCK,
            libc::O_RDWR | libc::O_CREAT, 0o600)?;
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        let inherited = lock.try_clone()?;
        assert_eq!(store.update(b"H".to_vec(), |p| p.sort = Some(SortSpec::default()))
            .unwrap_err().raw_os_error(), Some(libc::EWOULDBLOCK));
        drop(ExclusiveLock(lock));
        // The duplicate is still open, but explicit LOCK_UN lets another
        // independently opened descriptor acquire the lock immediately.
        store.update(b"H".to_vec(), |p| p.sort = Some(SortSpec::default()))?;
        drop(inherited);
        Ok(())
    }
    #[test]
    fn would_never_follow_store_symlink_or_overwrite_corruption() -> io::Result<()> {
        let config = tempfile::tempdir()?;
        let mut store = Store::at(config.path())?;
        let target = config.path().join("unrelated");
        fs::write(&target, "keep")?;
        std::os::unix::fs::symlink(&target, config.path().join("veyra-files/views.v1"))?;
        assert!(store.update(b"H".to_vec(), |p| p.sort = Some(SortSpec::default())).is_err());
        assert_eq!(fs::read_to_string(&target)?, "keep");
        assert!(fs::symlink_metadata(config.path().join("veyra-files/views.v1"))?.is_symlink());
        Ok(())
    }
}
