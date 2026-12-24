//! Veyra-only input source configuration shared by compositor and Settings.
//! No host keyboard configuration, process launch, XKB rule execution, or
//! current keyboard state is kept here. All selectable layouts are typed and
//! mapped to fixed XKB identifiers by this module.
use std::{
    ffi::{CString, OsStr},
    fs::{File, Metadata, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

pub const CONFIG_FILE: &str = "input-sources";
const MAGIC: &str = "VEYRA-INPUT-SOURCES-1";
const MAX_BYTES: usize = 256;
pub const MAX_SOURCES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Us,
    Ru,
    Ua,
    Pl,
    De,
    Fr,
    Es,
    It,
}

impl Source {
    pub const ALL: [Self; 8] = [
        Self::Us,
        Self::Ru,
        Self::Ua,
        Self::Pl,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::It,
    ];

    /// A stable, allowlisted ID. No variant, options, path or program text
    /// from a preference file is ever passed to XKB.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Us => "us",
            Self::Ru => "ru",
            Self::Ua => "ua",
            Self::Pl => "pl",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::It => "it",
        }
    }

    pub const fn xkb_layout(self) -> &'static str {
        self.id()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.id() == id)
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Us => "US",
            Self::Ru => "RU",
            Self::Ua => "UA",
            Self::Pl => "PL",
            Self::De => "DE",
            Self::Fr => "FR",
            Self::Es => "ES",
            Self::It => "IT",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Us => "Английский (США)",
            Self::Ru => "Русский",
            Self::Ua => "Украинский",
            Self::Pl => "Польский",
            Self::De => "Немецкий",
            Self::Fr => "Французский",
            Self::Es => "Испанский",
            Self::It => "Итальянский",
        }
    }
}

/// Ordered desired sources, not active/previous keyboard state. Only the
/// compositor can establish an active source by successfully switching the
/// actual XKB keymap/group. Ctrl+Space (previous) and Ctrl+Alt+Space (next)
/// are fixed shortcuts; alt_shift enables an additional next-source gesture.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Preferences {
    pub sources: Vec<Source>,
    pub show_indicator: bool,
    pub alt_shift: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            sources: vec![Source::Us, Source::Ru, Source::Ua],
            show_indicator: true,
            alt_shift: false,
        }
    }
}

impl Preferences {
    pub fn valid(&self) -> bool {
        (1..=MAX_SOURCES).contains(&self.sources.len())
            && self
                .sources
                .iter()
                .enumerate()
                .all(|(index, source)| !self.sources[..index].contains(source))
    }

    /// A preference only. Compositor should additionally require a verified
    /// keyboard source before drawing the visible indicator.
    pub fn indicator_visible(&self) -> bool {
        self.valid() && self.show_indicator && self.sources.len() > 1
    }

    pub fn xkb_layouts(&self) -> String {
        self.sources
            .iter()
            .map(|source| source.xkb_layout())
            .collect::<Vec<_>>()
            .join(",")
    }

    fn encode(&self) -> io::Result<String> {
        if !self.valid() {
            return Err(invalid("invalid input source list"));
        }
        Ok(format!(
            "{MAGIC}\nsources={}\nshow-indicator={}\nalt-shift={}\n",
            self.xkb_layouts(),
            u8::from(self.show_indicator),
            u8::from(self.alt_shift)
        ))
    }

    fn decode(text: &str) -> io::Result<Self> {
        let error = || invalid("invalid input source preferences schema");
        if text.len() > MAX_BYTES || !text.ends_with('\n') || text.contains('\r') {
            return Err(error());
        }
        let mut rows = text.lines();
        if rows.next() != Some(MAGIC) {
            return Err(error());
        }
        let list = rows
            .next()
            .and_then(|row| row.strip_prefix("sources="))
            .ok_or_else(error)?;
        let mut sources = Vec::with_capacity(MAX_SOURCES);
        for id in list.split(',') {
            let source = Source::from_id(id).ok_or_else(error)?;
            if sources.len() >= MAX_SOURCES || sources.contains(&source) {
                return Err(error());
            }
            sources.push(source);
        }
        let boolean =
            |row: Option<&str>, prefix: &str| match row.and_then(|row| row.strip_prefix(prefix)) {
                Some("0") => Ok(false),
                Some("1") => Ok(true),
                _ => Err(error()),
            };
        let prefs = Self {
            sources,
            show_indicator: boolean(rows.next(), "show-indicator=")?,
            alt_shift: boolean(rows.next(), "alt-shift=")?,
        };
        if rows.next().is_some() || !prefs.valid() {
            return Err(error());
        }
        Ok(prefs)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}
fn uid() -> u32 {
    unsafe { libc::geteuid() }
}

fn directory_at(parent: &File, name: &OsStr, create: bool) -> io::Result<File> {
    let name =
        CString::new(name.as_bytes()).map_err(|_| denied("invalid input source directory"))?;
    let open = || {
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    };
    match open() {
        Err(err) if err.kind() == io::ErrorKind::NotFound && create => {
            if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
            } else {
                parent.sync_all()?;
            }
            open()
        }
        other => other,
    }
}

fn ancestry(dir: &File, path: &Path) -> io::Result<()> {
    let m = dir.metadata()?;
    let scratch = m.uid() == 0
        && m.mode() & 0o1000 != 0
        && (path == Path::new("/tmp") || path == Path::new("/var/tmp"));
    if !m.is_dir() || (m.uid() != 0 && m.uid() != uid()) || (m.mode() & 0o022 != 0 && !scratch) {
        return Err(denied("untrusted input source directory ancestry"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    change: (i64, i64),
    modified: (i64, i64),
}
impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            change: (meta.ctime(), meta.ctime_nsec()),
            modified: (meta.mtime(), meta.mtime_nsec()),
        }
    }
}

#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    dir: File,
}
impl Store {
    pub fn from_env() -> io::Result<Option<Self>> {
        let fixture = std::env::var_os("VEYRA_TEST_XVFB").as_deref() == Some(OsStr::new("1"));
        let base = if let Some(path) = std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty())
        {
            PathBuf::from(path)
        } else if fixture {
            // A test may not fall back to the user's configuration.
            return Ok(None);
        } else {
            let Some(home) = std::env::var_os("HOME").filter(|p| !p.is_empty()) else {
                return Ok(None);
            };
            PathBuf::from(home).join(".config")
        };
        if fixture
            && (!cfg!(debug_assertions)
                || base == Path::new("/tmp")
                || !base.starts_with("/tmp")
                || !std::fs::symlink_metadata(&base).is_ok_and(|meta| {
                    meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o7777 == 0o700
                }))
        {
            return Ok(None);
        }
        Self::open(&base, !fixture).map(Some)
    }

    fn open(base: &Path, create_base: bool) -> io::Result<Self> {
        if !base.is_absolute() || base.file_name().is_none() {
            return Err(denied("input source config requires an absolute directory"));
        }
        let mut dir = File::open("/")?;
        let mut at = PathBuf::from("/");
        ancestry(&dir, &at)?;
        let mut parts = base.components().peekable();
        while let Some(part) = parts.next() {
            match part {
                Component::RootDir => (),
                Component::Normal(name) => {
                    dir = directory_at(&dir, name, create_base && parts.peek().is_none())?;
                    at.push(name);
                    ancestry(&dir, &at)?;
                }
                _ => return Err(denied("untrusted input source config path")),
            }
        }
        if dir.metadata()?.uid() != uid() {
            return Err(denied("input source config belongs to another user"));
        }
        dir = directory_at(&dir, OsStr::new("veyra"), true)?;
        let meta = dir.metadata()?;
        if meta.uid() != uid() || meta.mode() & 0o7777 != 0o700 {
            return Err(denied("Veyra preferences directory is not private"));
        }
        Ok(Self {
            path: base.join("veyra"),
            dir,
        })
    }

    /// Directory (not just file) to watch for atomic replacement events;
    /// read the descriptor-pinned Store again and retain last valid data on
    /// malformed/unsafe properties. No timer/watch thread in this library.
    pub fn watch_dir(&self) -> &Path {
        &self.path
    }

    fn descriptor_dir(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.dir.as_raw_fd()))
    }

    fn current(&self) -> io::Result<Option<(Vec<u8>, Stamp)>> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(self.descriptor_dir().join(CONFIG_FILE))
        {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.uid() != uid()
            || meta.mode() & 0o7777 != 0o600
            || meta.nlink() != 1
            || meta.len() > MAX_BYTES as u64
        {
            return Err(denied("unsafe input source preferences file"));
        }
        let stamp = Stamp::from(&meta);
        let mut data = Vec::with_capacity(MAX_BYTES + 1);
        (&file)
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut data)?;
        if data.len() > MAX_BYTES || Stamp::from(&file.metadata()?) != stamp {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "input source preferences changed during read",
            ));
        }
        Ok(Some((data, stamp)))
    }

    pub fn load(&self) -> io::Result<Preferences> {
        // An atomic rename can unlink the inode we are reading and change
        // its ctime. Retry once against the new name; never loop on races.
        let current = match self.current() {
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => self.current()?,
            other => other?,
        };
        let Some((data, _)) = current else {
            return Ok(Preferences::default());
        };
        let text =
            std::str::from_utf8(&data).map_err(|_| invalid("input source preferences encoding"))?;
        Preferences::decode(text)
    }

    /// Only invoke for an explicit Settings edit. A previously malformed but
    /// owner-private regular file can be repaired by a valid explicit save;
    /// links/nonprivate objects and concurrent replacements are rejected.
    pub fn save(&self, prefs: &Preferences) -> io::Result<()> {
        let data = prefs.encode()?;
        // Lock a separate descriptor, not our long-lived watch directory
        // handle. Cooperating writers do not strand a lock across requests.
        let lock = directory_at(&self.dir, OsStr::new("."), false)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let before = self.current()?;
        if before
            .as_ref()
            .is_some_and(|(bytes, _)| bytes == data.as_bytes())
        {
            return Ok(());
        }
        let dir = self.descriptor_dir();
        let mut stage = tempfile::Builder::new()
            .prefix(".input-sources-")
            .tempfile_in(&dir)?;
        stage
            .as_file()
            .set_permissions(Permissions::from_mode(0o600))?;
        stage.write_all(data.as_bytes())?;
        stage.as_file().sync_all()?;
        if self.current()? != before {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "input source preferences changed concurrently",
            ));
        }
        let path = dir.join(CONFIG_FILE);
        if before.is_some() {
            stage.persist(path)
        } else {
            stage.persist_noclobber(path)
        }
        .map_err(|err| err.error)?;
        self.dir.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_schema_unique_and_bounds() -> io::Result<()> {
        let prefs = Preferences::default();
        assert_eq!(prefs.sources, [Source::Us, Source::Ru, Source::Ua]);
        assert!(prefs.indicator_visible());
        assert_eq!(
            prefs.encode()?,
            "VEYRA-INPUT-SOURCES-1\nsources=us,ru,ua\nshow-indicator=1\nalt-shift=0\n"
        );
        for source in Source::ALL {
            assert_eq!(Source::from_id(source.id()), Some(source));
            assert!(!source.label().is_empty());
        }
        let mut chosen = Preferences {
            sources: vec![Source::De, Source::Pl, Source::Fr, Source::Es],
            show_indicator: false,
            alt_shift: true,
        };
        assert_eq!(Preferences::decode(&chosen.encode()?)?, chosen);
        assert_eq!(chosen.xkb_layouts(), "de,pl,fr,es");
        assert!(!chosen.indicator_visible());
        chosen.sources.push(Source::It);
        assert!(chosen.encode().is_err());
        chosen.sources = vec![Source::Ru, Source::Ru];
        assert!(!chosen.valid());
        chosen.sources.clear();
        assert!(!chosen.valid());
        chosen.sources.push(Source::It);
        chosen.show_indicator = true;
        assert!(!chosen.indicator_visible());
        Ok(())
    }
    #[test]
    fn refuses_noncanonical_schema_and_arbitrary_xkb() {
        for invalid_list in [
            "",
            "US",
            " us",
            "us,",
            "us,us",
            "us,ru,ua,de,fr",
            "us(altgr-intl)",
            "../ru",
            "us\nshow-indicator=1",
            "us,ru,xx",
        ] {
            assert!(
                Preferences::decode(&format!(
                    "{MAGIC}\nsources={invalid_list}\nshow-indicator=1\nalt-shift=0\n"
                ))
                .is_err()
            );
        }
        for text in [
            "VEYRA-INPUT-SOURCES-2\nsources=us\nshow-indicator=1\nalt-shift=0\n",
            "VEYRA-INPUT-SOURCES-1\nsources=us\nshow-indicator=1\nalt-shift=true\n",
            "VEYRA-INPUT-SOURCES-1\nsources=us\nshow-indicator=1\nalt-shift=0",
            "VEYRA-INPUT-SOURCES-1\nsources=us\nshow-indicator=1\nalt-shift=0\nactive=ru\n",
        ] {
            assert!(Preferences::decode(text).is_err());
        }
    }
    #[test]
    fn private_atomic_roundtrip_and_no_duplicate_write() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path(), false)?;
        let path = store.watch_dir().join(CONFIG_FILE);
        assert!(!path.exists());
        assert_eq!(store.load()?, Preferences::default());
        let chosen = Preferences {
            sources: vec![Source::Ua, Source::It, Source::Us],
            show_indicator: false,
            alt_shift: true,
        };
        store.save(&chosen)?;
        let old = File::open(&path)?;
        let meta = old.metadata()?;
        assert_eq!(meta.mode() & 0o7777, 0o600);
        assert_eq!(meta.nlink(), 1);
        assert_eq!(store.watch_dir().metadata()?.mode() & 0o7777, 0o700);
        store.save(&chosen)?;
        assert_eq!(path.metadata()?.ino(), meta.ino());
        store.save(&Preferences::default())?;
        let mut old_text = String::new();
        (&old).read_to_string(&mut old_text)?;
        assert_eq!(Preferences::decode(&old_text)?, chosen);
        assert_eq!(store.load()?, Preferences::default());
        // An invalid preference must not alter a good persisted file.
        let mut bad = chosen.clone();
        bad.sources.push(Source::Ua);
        assert!(store.save(&bad).is_err());
        assert_eq!(store.load()?, Preferences::default());
        Ok(())
    }
    #[test]
    fn malformed_symlink_hardlink_and_unsafe_mode_are_distinct() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path(), false)?;
        let path = store.watch_dir().join(CONFIG_FILE);
        let outside = root.path().join("safe-sentinel");
        std::fs::write(&outside, b"unchanged")?;
        std::fs::set_permissions(&outside, Permissions::from_mode(0o600))?;
        std::os::unix::fs::symlink(&outside, &path)?;
        assert!(store.load().is_err());
        assert!(store.save(&Preferences::default()).is_err());
        std::fs::remove_file(&path)?;
        std::fs::hard_link(&outside, &path)?;
        assert!(store.load().is_err());
        assert!(store.save(&Preferences::default()).is_err());
        std::fs::remove_file(&path)?;
        assert_eq!(std::fs::read(&outside)?, b"unchanged");
        std::fs::write(&path, b"garbage")?;
        std::fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        assert!(store.load().is_err());
        store.save(&Preferences::default())?; // explicit valid repair
        std::fs::set_permissions(&path, Permissions::from_mode(0o644))?;
        assert!(store.load().is_err());
        assert!(store.save(&Preferences::default()).is_err());
        Ok(())
    }
}
