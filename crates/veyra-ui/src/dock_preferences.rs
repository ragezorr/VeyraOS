//! Persistent, bounded per-user Dock preferences, separate from the pin list.
//! Use a descriptor-pinned private directory, no-follow opens, atomic replace.
use std::{
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

const FILE: &str = "dock-preferences";
const MAGIC: &str = "VEYRA-DOCK-PREFERENCES-1";
const MAX_BYTES: u64 = 256;
pub const MIN_SIZE: u8 = 70;
pub const MAX_SIZE: u8 = 130;
pub const MIN_MAGNIFICATION: u8 = 0;
pub const MAX_MAGNIFICATION: u8 = 150;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Preferences {
    pub size_percent: u8,
    pub magnification_percent: u8,
    pub auto_hide: bool,
    pub show_indicators: bool,
    pub minimize_into_app: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            size_percent: 100,
            magnification_percent: 100,
            auto_hide: false,
            show_indicators: true,
            minimize_into_app: false,
        }
    }
}
impl Preferences {
    pub fn valid(self) -> bool {
        (MIN_SIZE..=MAX_SIZE).contains(&self.size_percent)
            && (MIN_MAGNIFICATION..=MAX_MAGNIFICATION).contains(&self.magnification_percent)
    }
    fn encode(self) -> io::Result<String> {
        if !self.valid() {
            return Err(invalid("Dock preference out of range"));
        }
        Ok(format!(
            "{MAGIC}\nsize={}\nmagnification={}\nauto-hide={}\nindicators={}\nminimize-into-app={}\n",
            self.size_percent,
            self.magnification_percent,
            u8::from(self.auto_hide),
            u8::from(self.show_indicators),
            u8::from(self.minimize_into_app)
        ))
    }
    fn decode(s: &str) -> io::Result<Self> {
        if s.len() > MAX_BYTES as usize || !s.ends_with('\n') || s.contains('\r') {
            return Err(invalid("invalid Dock preferences length"));
        }
        let mut lines = s.lines();
        let err = || invalid("invalid Dock preferences schema");
        if lines.next() != Some(MAGIC) {
            return Err(err());
        }
        let mut value = |key| {
            lines
                .next()
                .and_then(|line| line.strip_prefix(key))
                .ok_or_else(err)
        };
        let boolean = |s| match s {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(err()),
        };
        let prefs = Self {
            size_percent: value("size=")?.parse().map_err(|_| err())?,
            magnification_percent: value("magnification=")?.parse().map_err(|_| err())?,
            auto_hide: boolean(value("auto-hide=")?)?,
            show_indicators: boolean(value("indicators=")?)?,
            minimize_into_app: boolean(value("minimize-into-app=")?)?,
        };
        if !prefs.valid() || lines.next().is_some() {
            return Err(err());
        }
        Ok(prefs)
    }
}
fn invalid(s: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
fn denied(s: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, s)
}
fn uid() -> u32 {
    unsafe { libc::geteuid() }
}
fn directory_at(parent: &File, name: &OsStr, create: bool) -> io::Result<File> {
    let name =
        CString::new(name.as_bytes()).map_err(|_| invalid("invalid Dock preference directory"))?;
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
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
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
    if (m.uid() != 0 && m.uid() != uid()) || (m.mode() & 0o022 != 0 && !scratch) {
        return Err(denied("untrusted Dock config directory ancestry"));
    }
    Ok(())
}
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    dir: File,
}
impl Store {
    pub fn from_env() -> io::Result<Option<Self>> {
        let fixture = std::env::var_os("VEYRA_TEST_XVFB").as_deref() == Some(OsStr::new("1"));
        let configured = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        let base = if let Some(base) = configured {
            base
        } else if fixture {
            return Ok(None);
        } else {
            let Some(home) = std::env::var_os("HOME").filter(|p| !p.is_empty()) else {
                return Ok(None);
            };
            PathBuf::from(home).join(".config")
        };
        if fixture
            && (!cfg!(debug_assertions)
                || !base.starts_with("/tmp")
                || !std::fs::symlink_metadata(&base)
                    .is_ok_and(|m| m.is_dir() && m.uid() == uid() && m.mode() & 0o777 == 0o700))
        {
            return Ok(None);
        }
        Self::open(&base, !fixture).map(Some)
    }
    fn open(base: &Path, create_base: bool) -> io::Result<Self> {
        if !base.is_absolute() || base.file_name().is_none() {
            return Err(denied("Dock config requires absolute directory"));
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
                _ => return Err(denied("untrusted Dock config path")),
            }
        }
        if dir.metadata()?.uid() != uid() {
            return Err(denied("Dock config belongs to another user"));
        }
        dir = directory_at(&dir, OsStr::new("veyra"), true)?;
        let m = dir.metadata()?;
        if m.uid() != uid() || m.mode() & 0o7777 != 0o700 {
            return Err(denied("Dock config directory is not private"));
        }
        Ok(Self {
            path: base.join("veyra"),
            dir,
        })
    }
    pub fn watch_dir(&self) -> &Path {
        &self.path
    }
    fn descriptor_dir(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.dir.as_raw_fd()))
    }
    fn existing_file(&self) -> io::Result<Option<File>> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(self.descriptor_dir().join(FILE))
        {
            Ok(f) => f,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let m = file.metadata()?;
        if !m.is_file()
            || m.uid() != uid()
            || m.mode() & 0o7777 != 0o600
            || m.nlink() > 1
            || m.len() > MAX_BYTES
        {
            return Err(denied("unsafe Dock preferences file"));
        }
        Ok(Some(file))
    }
    pub fn load(&self) -> io::Result<Preferences> {
        let Some(file) = self.existing_file()? else {
            return Ok(Preferences::default());
        };
        let mut text = String::new();
        file.take(MAX_BYTES + 1).read_to_string(&mut text)?;
        Preferences::decode(&text)
    }
    pub fn save(&self, prefs: Preferences) -> io::Result<()> {
        let data = prefs.encode()?;
        self.existing_file()?; // reject links, unsafe file types and modes without replacement
        let mut stage = tempfile::Builder::new()
            .prefix(".dock-preferences-")
            .tempfile_in(self.descriptor_dir())?;
        stage.write_all(data.as_bytes())?;
        stage.as_file().sync_all()?;
        stage
            .persist(self.descriptor_dir().join(FILE))
            .map_err(|e| e.error)?;
        self.dir.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_range_and_atomic_round_trip() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path(), false)?;
        assert_eq!(store.load()?, Preferences::default());
        let p = Preferences {
            size_percent: 125,
            magnification_percent: 0,
            auto_hide: true,
            show_indicators: false,
            minimize_into_app: true,
        };
        store.save(p)?;
        let old = store.existing_file()?.unwrap();
        store.save(Preferences::default())?;
        let mut prior = String::new();
        (&old).read_to_string(&mut prior)?;
        assert_eq!(Preferences::decode(&prior)?, p);
        assert_eq!(store.load()?, Preferences::default());
        assert!(
            store
                .save(Preferences {
                    size_percent: 131,
                    ..p
                })
                .is_err()
        );
        assert_eq!(store.load()?, Preferences::default());
        Ok(())
    }
    #[test]
    fn rejects_links_and_malformed_schema() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path(), false)?;
        let target = root.path().join("untouched");
        std::fs::write(&target, "unchanged")?;
        std::os::unix::fs::symlink(&target, store.watch_dir().join(FILE))?;
        assert!(store.load().is_err());
        assert!(store.save(Preferences::default()).is_err());
        assert_eq!(std::fs::read_to_string(&target)?, "unchanged");
        for text in [
            "",
            "size=90",
            &format!("{}extra=1\n", Preferences::default().encode()?),
            &Preferences::default()
                .encode()?
                .replace("auto-hide=0", "auto-hide=yes"),
        ] {
            assert!(Preferences::decode(text).is_err());
        }
        Ok(())
    }
}
