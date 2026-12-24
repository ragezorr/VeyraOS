//! Ordered external Dock pins: a bounded catalogue-ID list, not executable data.
//! All filesystem operations happen below descriptor-pinned directories, on a
//! worker. Restoration only returns IDs for separate catalogue verification.
use std::{
    ffi::{CStr, CString, OsStr},
    fs::{File, Metadata, Permissions},
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

pub(crate) const MAX_PINS: usize = veyra_shell::MAX_EXTERNAL_DOCK_SLOTS;
const MAX_ID_BYTES: usize = 96;
const MAGIC: &str = "VEYRA-DOCK-PINS-1";
const MAGIC_NATIVE: &str = "VEYRA-DOCK-PINS-2";
const MAX_BYTES: usize = MAGIC.len() + 1 + (MAX_PINS + veyra_shell::App::COUNT) * (MAX_ID_BYTES + 1);

pub(crate) fn native_id(id: &str) -> bool {
    veyra_shell::App::ALL.iter().any(|app| app.app_id() == id)
}

pub(crate) fn explicit_native_order(ids: &[String]) -> bool {
    ids.first().is_some_and(|id| id == veyra_shell::App::Files.app_id())
}
const SUBDIR: &CStr = c"veyra";
const FILENAME: &CStr = c"dock-pins";

fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(super) fn uid() -> u32 {
    // SAFETY: geteuid takes no pointers and reads process credentials only.
    unsafe { libc::geteuid() }
}

pub(super) fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| invalid("invalid Dock config path"))
}

pub(super) fn absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
        && !veyra_shell::App::ALL.iter().any(|app| *app != veyra_shell::App::Monitor && app.app_id() == id)
}

fn validate_ids(pins: &[String]) -> io::Result<()> {
    let explicit = explicit_native_order(pins);
    if pins.len() > MAX_PINS + if explicit { veyra_shell::App::COUNT } else { 1 }
        || pins.iter().filter(|id| !native_id(id)).count() > MAX_PINS
    {
        return Err(invalid("too many saved Dock pins"));
    }
    for (i, id) in pins.iter().enumerate() {
        let valid = valid_id(id) || explicit && native_id(id);
        if !valid || pins[..i].contains(id) {
            return Err(invalid("invalid or duplicate saved Dock app ID"));
        }
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> io::Result<Vec<String>> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("invalid Dock config encoding"))?;
    if bytes.len() > MAX_BYTES || !text.ends_with('\n') || text.as_bytes().contains(&b'\r') {
        return Err(invalid("invalid Dock config length"));
    }
    let mut rows = text.split_terminator('\n');
    let magic = rows.next();
    if magic != Some(MAGIC) && magic != Some(MAGIC_NATIVE) {
        return Err(invalid("unsupported Dock config version"));
    }
    let pins: Vec<_> = rows.map(str::to_owned).collect();
    if explicit_native_order(&pins) != (magic == Some(MAGIC_NATIVE)) {
        return Err(invalid("invalid native Dock ordering version"));
    }
    validate_ids(&pins)?;
    Ok(pins)
}

fn encode(pins: &[String]) -> io::Result<String> {
    validate_ids(pins)?;
    let mut data = String::with_capacity(MAX_BYTES);
    data.push_str(if explicit_native_order(pins) { MAGIC_NATIVE } else { MAGIC });
    data.push('\n');
    for id in pins {
        data.push_str(id);
        data.push('\n');
    }
    Ok(data)
}

fn openat(parent: &File, name: &CStr, directory: bool) -> io::Result<File> {
    let flags = libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | libc::O_RDONLY
        | if directory { libc::O_DIRECTORY } else { 0 };
    // SAFETY: parent is an open directory and name is a live valid C string;
    // no O_CREAT flag is present, and ownership of a successful fd transfers once.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

pub(super) fn ensure_directory(
    parent: &File,
    name: &CStr,
    create: bool,
) -> io::Result<Option<File>> {
    match openat(parent, name, true) {
        Ok(dir) => Ok(Some(dir)),
        Err(err) if err.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            // SAFETY: all path components are opened with no-follow; this is
            // a single checked relative component below an open directory.
            let result = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
            if result < 0 {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
            } else {
                // Persist the newly linked config directory as well as the
                // later atomic file rename in the leaf directory.
                parent.sync_all()?;
            }
            openat(parent, name, true).map(Some)
        }
        Err(err) => Err(err),
    }
}

pub(super) fn check_dir_ancestor(dir: &File, path: &Path) -> io::Result<()> {
    let meta = dir.metadata()?;
    let own = uid();
    let mode = meta.mode();
    // The standard sticky scratch parents can contain owner-only Xvfb fixtures.
    // A writable free-form parent, symlink, or another user's directory is never used.
    let sticky_scratch = meta.uid() == 0
        && mode & 0o1000 != 0
        && (path == Path::new("/tmp") || path == Path::new("/var/tmp"));
    if !meta.is_dir()
        || (meta.uid() != 0 && meta.uid() != own)
        || mode & 0o022 != 0 && !sticky_scratch
    {
        return Err(denied("untrusted Dock config directory ancestry"));
    }
    Ok(())
}

pub(super) fn open_ancestors(path: &Path) -> io::Result<File> {
    let mut dir = File::open("/")?;
    let mut at = PathBuf::from("/");
    check_dir_ancestor(&dir, &at)?;
    for part in path.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                dir = openat(&dir, &c_name(name)?, true)?;
                at.push(name);
                check_dir_ancestor(&dir, &at)?;
            }
            _ => return Err(denied("invalid Dock config directory ancestry")),
        }
    }
    Ok(dir)
}

pub(crate) struct Store {
    base: PathBuf,
    fixture: bool,
}

impl Store {
    /// An explicitly relative XDG path is never treated as a location to write.
    /// A test session never falls back to the user's ordinary configuration.
    pub(crate) fn from_env() -> io::Result<Option<Self>> {
        let fixture = std::env::var_os("VEYRA_TEST_XVFB").as_deref() == Some(OsStr::new("1"));
        let configured = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        let base = if let Some(base) = configured {
            base
        } else if fixture {
            return Ok(None);
        } else {
            let Some(home) = std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(PathBuf::from)
            else {
                return Ok(None);
            };
            if !absolute_path(&home) {
                return Err(denied("invalid Dock home path"));
            }
            home.join(".config")
        };
        if !absolute_path(&base) {
            return Err(denied("Dock config directory must be absolute"));
        }
        if fixture && !isolated_fixture(&base) {
            return Ok(None);
        }
        Ok(Some(Self { base, fixture }))
    }

    fn directory(&self, create: bool) -> io::Result<Option<File>> {
        // Only create the leaf XDG directory (or HOME/.config) and the Veyra
        // subdirectory, and only when a real user pin edit is being saved.
        let base_name = c_name(
            self.base
                .file_name()
                .ok_or_else(|| invalid("missing Dock config basename"))?,
        )?;
        let parent = self
            .base
            .parent()
            .ok_or_else(|| invalid("missing Dock config parent"))?;
        let parent = match open_ancestors(parent) {
            Ok(dir) => dir,
            Err(err) if !create && err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let Some(base) = ensure_directory(&parent, &base_name, create && !self.fixture)? else {
            return Ok(None);
        };
        check_dir_ancestor(&base, &self.base)?;
        let meta = base.metadata()?;
        if meta.uid() != uid() || self.fixture && meta.mode() & 0o7777 != 0o700 {
            return Err(denied("Dock config directory must belong to this user"));
        }
        let Some(dir) = ensure_directory(&base, SUBDIR, create)? else {
            return Ok(None);
        };
        let info = dir.metadata()?;
        if info.uid() != uid() || info.mode() & 0o7777 != 0o700 {
            return Err(denied("Veyra Dock config directory must be private"));
        }
        Ok(Some(dir))
    }

    pub(crate) fn load(&self) -> io::Result<Vec<String>> {
        let Some(dir) = self.directory(false)? else {
            return Ok(Vec::new());
        };
        // One retry is enough for the ctime change when another Veyra
        // process atomically replaces a file we happen to have open.
        let mut attempted_again = false;
        loop {
            match read_current(&dir) {
                Ok(Some((data, _))) => return decode(&data),
                Ok(None) => return Ok(Vec::new()),
                Err(err) if !attempted_again && err.kind() == io::ErrorKind::WouldBlock => {
                    attempted_again = true
                }
                Err(err) => return Err(err),
            }
        }
    }

    pub(crate) fn save(&self, pins: &[String]) -> io::Result<()> {
        let data = encode(pins)?;
        let Some(dir) = self.directory(true)? else {
            return Err(denied("private Dock config directory unavailable"));
        };
        // Cooperating Veyra instances must not replace each other's staged file
        // concurrently. Never wait for a lock from another process.
        // SAFETY: the descriptor is valid until dir drops, which releases the lock.
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let before = read_current(&dir)?;
        if let Some((previous, _)) = &before {
            decode(previous)?;
            if previous == data.as_bytes() {
                return Ok(());
            }
        }
        // /proc/self/fd resolves the *already-open directory*, not an
        // externally supplied symlink; both temporary and final names stay there.
        let here = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
        let target = here.join("dock-pins");
        let mut staged = tempfile::Builder::new()
            .prefix(".dock-pins-")
            .tempfile_in(&here)?;
        staged
            .as_file()
            .set_permissions(Permissions::from_mode(0o600))?;
        staged.write_all(data.as_bytes())?;
        staged.as_file().sync_all()?;
        let current = read_current(&dir)?;
        if current != before {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Dock pins changed concurrently",
            ));
        }
        match before {
            None => staged.persist_noclobber(&target),
            Some(_) => staged.persist(&target),
        }
        .map_err(|failure| failure.error)?;
        // On a confirmed save, both file contents and its final directory name are durable.
        dir.sync_all()?;
        Ok(())
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Stamp {
    dev: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

fn read_current(dir: &File) -> io::Result<Option<(Vec<u8>, Stamp)>> {
    read_private_at(dir, FILENAME, MAX_BYTES)
}
pub(super) fn read_private_at(
    dir: &File,
    name: &CStr,
    limit: usize,
) -> io::Result<Option<(Vec<u8>, Stamp)>> {
    let file = match openat(dir, name, false) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != uid() || meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1
    {
        return Err(denied("Dock pins are not a private regular file"));
    }
    if meta.len() > limit as u64 {
        return Err(invalid("Dock pins exceed the file limit"));
    }
    let expected = Stamp::from(&meta);
    let mut data = Vec::with_capacity(limit + 1);
    (&file).take((limit + 1) as u64).read_to_end(&mut data)?;
    if data.len() > limit || Stamp::from(&file.metadata()?) != expected {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Dock pins changed during read",
        ));
    }
    Ok(Some((data, expected)))
}

pub(super) fn isolated_fixture(base: &Path) -> bool {
    if !cfg!(debug_assertions)
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("WAYLAND_SOCKET").is_some()
    {
        return false;
    }
    let display = std::env::var("DISPLAY").ok();
    let display = display.as_deref().and_then(|value| value.strip_prefix(':'));
    if display.is_none_or(|value| {
        let (number, screen) = value.split_once('.').unwrap_or((value, "0"));
        [number, screen]
            .into_iter()
            .any(|v| v.is_empty() || v.len() > 6 || !v.bytes().all(|b| b.is_ascii_digit()))
    }) {
        return false;
    }
    let Some(authority) = std::env::var_os("XAUTHORITY").map(PathBuf::from) else {
        return false;
    };
    if authority.parent().is_none_or(|p| {
        p.parent() != Some(Path::new("/tmp"))
            || !p
                .file_name()
                .is_some_and(|name| name.as_bytes().starts_with(b"xvfb-run."))
            || !std::fs::symlink_metadata(p)
                .is_ok_and(|m| m.is_dir() && m.uid() == uid() && m.mode() & 0o7777 == 0o700)
    }) || !std::fs::symlink_metadata(&authority)
        .is_ok_and(|m| m.is_file() && m.uid() == uid() && m.mode() & 0o077 == 0)
    {
        return false;
    }
    let Some(scratch) = base.ancestors().find(|path| {
        matches!(path.parent(),Some(p)
        if p==Path::new("/tmp") || p==Path::new("/var/tmp"))
    }) else {
        return false;
    };
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
        return false;
    };
    let Some(stage) = base.parent() else {
        return false;
    };
    scratch != base
        && runtime != base
        && runtime.parent() == Some(stage)
        && stage.starts_with(scratch)
        && open_ancestors(&runtime).is_ok_and(|dir| {
            dir.metadata()
                .is_ok_and(|m| m.is_dir() && m.uid() == uid() && m.mode() & 0o7777 == 0o700)
        })
        && [scratch, stage, base].into_iter().all(|path| {
            std::fs::symlink_metadata(path)
                .is_ok_and(|m| m.is_dir() && m.uid() == uid() && m.mode() & 0o7777 == 0o700)
        })
        && open_ancestors(base).is_ok()
}

pub(crate) enum Event {
    Loaded(io::Result<Vec<String>>),
    Saved {
        revision: u64,
        result: io::Result<()>,
    },
}

#[derive(Default)]
struct Mail {
    pending: Option<(u64, Vec<String>)>,
    read: Option<Event>,
    written: Option<Event>,
    stop: bool,
}

pub(crate) struct Monitor {
    state: Arc<Mutex<Mail>>,
    read: UnixStream,
    worker: Option<JoinHandle<()>>,
}

fn wake(mut bell: &UnixStream) {
    while let Err(err) = bell.write(&[1]) {
        if err.kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
}

impl Monitor {
    pub(crate) fn start(store: Store) -> io::Result<Self> {
        let (read, bell) = UnixStream::pair()?;
        read.set_nonblocking(true)?;
        bell.set_nonblocking(true)?;
        let state = Arc::new(Mutex::new(Mail::default()));
        let worker_state = state.clone();
        let worker = thread::Builder::new()
            .name("veyra-dock-pins".into())
            .spawn(move || {
                let result = store.load();
                if let Ok(mut mail) = worker_state.lock() {
                    mail.read = Some(Event::Loaded(result));
                    wake(&bell);
                }
                loop {
                    let next = {
                        let Ok(mut mail) = worker_state.lock() else {
                            break;
                        };
                        let next = mail.pending.take();
                        // Flush the last explicitly authorized full snapshot on normal shutdown.
                        if next.is_none() && mail.stop {
                            break;
                        }
                        next
                    };
                    let Some((revision, pins)) = next else {
                        thread::park();
                        continue;
                    };
                    let result = store.save(&pins);
                    if let Ok(mut mail) = worker_state.lock() {
                        mail.written = Some(Event::Saved { revision, result });
                        wake(&bell);
                    }
                }
            })?;
        Ok(Self {
            state,
            read,
            worker: Some(worker),
        })
    }

    pub(crate) fn fd(&self) -> BorrowedFd<'_> {
        self.read.as_fd()
    }

    pub(crate) fn save(&self, revision: u64, ids: Vec<String>) -> io::Result<()> {
        validate_ids(&ids)?;
        let mut mail = self
            .state
            .lock()
            .map_err(|_| io::Error::other("Dock persistence worker unavailable"))?;
        mail.pending = Some((revision, ids));
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
        Ok(())
    }

    pub(crate) fn drain(&self) -> (bool, Vec<Event>) {
        let mut read = &self.read;
        let mut data = [0; 8];
        let alive = loop {
            match read.read(&mut data) {
                Ok(0) => break false,
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break true,
                _ => break false,
            }
        };
        if let Ok(mut mail) = self.state.lock() {
            (
                alive,
                [mail.read.take(), mail.written.take()]
                    .into_iter()
                    .flatten()
                    .collect(),
            )
        } else {
            (false, Vec::new())
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Ok(mut mail) = self.state.lock() {
            mail.stop = true;
        }
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const ID_A: &str = "org.veyra.test.Alpha";
    const ID_B: &str = "org.veyra.test.Beta";
    fn fixture() -> io::Result<(tempfile::TempDir, Store)> {
        let root = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let store = Store {
            base: root.path().join("config"),
            fixture: false,
        };
        Ok((root, store))
    }
    fn saved(s: &Store) -> PathBuf {
        s.base.join("veyra/dock-pins")
    }

    #[test]
    fn startup_never_writes_and_order_round_trips_across_stores() -> io::Result<()> {
        let (_root, store) = fixture()?;
        assert!(store.load()?.is_empty());
        assert!(!store.base.exists());
        store.save(&[ID_B.into(), ID_A.into()])?;
        assert_eq!(
            std::fs::read_to_string(saved(&store))?,
            format!("{MAGIC}\n{ID_B}\n{ID_A}\n")
        );
        assert_eq!(std::fs::metadata(saved(&store))?.mode() & 0o7777, 0o600);
        assert_eq!(
            std::fs::metadata(store.base.join("veyra"))?.mode() & 0o7777,
            0o700
        );
        let again = Store {
            base: store.base.clone(),
            fixture: false,
        };
        assert_eq!(again.load()?, [ID_B, ID_A]);
        let inode = std::fs::metadata(saved(&store))?.ino();
        again.save(&[ID_B.into(), ID_A.into()])?;
        assert_eq!(std::fs::metadata(saved(&store))?.ino(), inode);
        again.save(&[ID_A.into(), ID_B.into()])?;
        assert_ne!(std::fs::metadata(saved(&store))?.ino(), inode);
        assert_eq!(store.load()?, [ID_A, ID_B]);
        again.save(&[])?;
        assert!(store.load()?.is_empty());
        assert_eq!(std::fs::read_dir(store.base.join("veyra"))?.count(), 1);
        Ok(())
    }

    #[test]
    fn optional_native_pin_never_consumes_or_borrows_external_capacity() {
        let mut pins: Vec<_> = (0..MAX_PINS).map(|i| format!("org.example.App{i}")).collect();
        pins.push(veyra_shell::App::Monitor.app_id().into());
        assert_eq!(decode(encode(&pins).unwrap().as_bytes()).unwrap(), pins);
        pins.push("org.example.Extra".into());
        assert!(encode(&pins).is_err());
        pins.remove(0);
        *pins.last_mut().unwrap() = veyra_shell::App::Monitor.app_id().into();
        assert!(encode(&pins).is_err());
        assert!(!valid_id(veyra_shell::App::Files.app_id()));
    }

    #[test]
    fn explicit_native_order_round_trips_and_legacy_stays_compatible() -> io::Result<()> {
        let (_root, store) = fixture()?;
        let pins = [
            veyra_shell::App::Files.app_id(),
            veyra_shell::App::Settings.app_id(),
            ID_B,
            veyra_shell::App::Monitor.app_id(),
            ID_A,
        ].map(str::to_owned);
        store.save(&pins)?;
        assert_eq!(store.load()?, pins);
        assert!(std::fs::read_to_string(saved(&store))?.starts_with("VEYRA-DOCK-PINS-2\n"));
        assert!(decode(b"VEYRA-DOCK-PINS-2\nlocal.veyra.Settings\n").is_err());
        assert!(decode(b"VEYRA-DOCK-PINS-1\nlocal.veyra.Files\n").is_err());
        assert!(decode(b"VEYRA-DOCK-PINS-2\nlocal.veyra.Files\nlocal.veyra.Files\n").is_err());
        store.save(&[veyra_shell::App::Files.app_id().into()])?;
        assert_eq!(store.load()?, [veyra_shell::App::Files.app_id()]);
        Ok(())
    }

    #[test]
    fn rejects_malformed_and_aliased_ids_without_writes() -> io::Result<()> {
        let (_root, store) = fixture()?;
        for id in [
            "/tmp/example",
            "./org.example",
            "org..example",
            "local.veyra.Notes",
            "org.example\ncommand",
            "",
        ] {
            assert!(store.save(&[id.into()]).is_err());
        }
        assert!(store.save(&[ID_A.into(), ID_A.into()]).is_err());
        assert!(!store.base.exists());
        for raw in [
            b"bogus\n".as_slice(),
            b"VEYRA-DOCK-PINS-1\r\n",
            b"VEYRA-DOCK-PINS-1\n\n",
            b"VEYRA-DOCK-PINS-1\nfoo",
            b"VEYRA-DOCK-PINS-1\n\xff\n",
        ] {
            assert!(decode(raw).is_err());
        }
        assert_eq!(
            decode(b"VEYRA-DOCK-PINS-1\norg.example\norg.example.desktop\n")?,
            ["org.example", "org.example.desktop"]
        );
        Ok(())
    }

    #[test]
    fn refuses_symlinks_hardlinks_and_corrupt_existing_data() -> io::Result<()> {
        let (root, store) = fixture()?;
        let outside = root.path().join("safe-sentinel");
        std::fs::write(&outside, b"keep")?;
        symlink(root.path(), &store.base)?;
        assert!(store.load().is_err());
        assert!(store.save(&[ID_A.into()]).is_err());
        std::fs::remove_file(&store.base)?;
        store.save(&[ID_A.into()])?;
        let path = saved(&store);
        std::fs::remove_file(&path)?;
        symlink(&outside, &path)?;
        assert!(store.load().is_err());
        assert!(store.save(&[ID_B.into()]).is_err());
        assert_eq!(std::fs::read(&outside)?, b"keep");
        std::fs::remove_file(&path)?;
        std::fs::hard_link(&outside, &path)?;
        std::fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        assert!(store.load().is_err());
        assert!(store.save(&[ID_B.into()]).is_err());
        assert_eq!(std::fs::read(&outside)?, b"keep");
        std::fs::remove_file(&path)?;
        store.save(&[ID_A.into()])?;
        std::fs::write(&path, b"corrupt")?;
        assert!(store.save(&[ID_B.into()]).is_err());
        assert_eq!(std::fs::read(&path)?, b"corrupt");
        Ok(())
    }

    #[test]
    fn a_concurrent_writer_cannot_publish_while_another_holds_the_lock() -> io::Result<()> {
        let (_root, store) = fixture()?;
        store.save(&[ID_A.into()])?;
        let lock = store.directory(false)?.unwrap();
        // SAFETY: the lock is associated with a live private directory descriptor.
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        let before = std::fs::read(saved(&store))?;
        assert_eq!(
            store.save(&[ID_B.into()]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(std::fs::read(saved(&store))?, before);
        drop(lock);
        store.save(&[ID_B.into()])?;
        assert_eq!(store.load()?, [ID_B]);
        Ok(())
    }

    #[test]
    fn worker_signals_initial_read_and_verified_revision() -> io::Result<()> {
        fn events(worker: &Monitor) -> io::Result<Vec<Event>> {
            let mut fd = libc::pollfd {
                fd: worker.fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: fd points to one live poll structure for a valid socket.
            assert!(unsafe { libc::poll(&mut fd, 1, 2000) } > 0);
            let (alive, result) = worker.drain();
            assert!(alive);
            Ok(result)
        }
        let (_root, store) = fixture()?;
        let base = store.base.clone();
        let worker = Monitor::start(store)?;
        assert!(matches!(events(&worker)?.as_slice(),[Event::Loaded(Ok(ids))] if ids.is_empty()));
        assert!(!base.exists());
        worker.save(41, vec![ID_A.into()])?;
        assert!(matches!(
            events(&worker)?.as_slice(),
            [Event::Saved {
                revision: 41,
                result: Ok(())
            }]
        ));
        Ok(())
    }

    #[test]
    fn worker_flushes_latest_explicit_order_on_clean_stop() -> io::Result<()> {
        let (_root, store) = fixture()?;
        let base = store.base.clone();
        let worker = Monitor::start(store)?;
        assert!(worker.fd().as_raw_fd() >= 0);
        worker.save(1, vec![ID_A.into(), ID_B.into()])?;
        worker.save(2, vec![ID_B.into(), ID_A.into()])?;
        drop(worker);
        let reopened = Store {
            base,
            fixture: false,
        };
        assert_eq!(reopened.load()?, [ID_B, ID_A]);
        Ok(())
    }
}
