//! Private, bounded history of actual system-battery samples observed by Veyra.
//! Linux only. No device IDs, names, or reconstructed/retrospective data.
use std::{
    ffi::{CString, OsStr},
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const TEN_DAYS: u64 = 10 * 24 * 60 * 60;
pub const SAMPLE_INTERVAL: u64 = 5 * 60;
const MAX_POINTS: usize = 44_000; // 20-second monitor cadence for ten days plus headroom.
const MAX_BYTES: u64 = 1_600_000;
const MAGIC: &str = "VEYRA-BATTERY-HISTORY-1";
const DATA: &str = "history";
const LOCK: &str = "writer.lock";
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SampleState {
    Unknown,
    Charging,
    Discharging,
    Full,
    NotCharging,
}

impl SampleState {
    fn code(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Charging => 1,
            Self::Discharging => 2,
            Self::Full => 3,
            Self::NotCharging => 4,
        }
    }

    fn parse(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Unknown,
            1 => Self::Charging,
            2 => Self::Discharging,
            3 => Self::Full,
            4 => Self::NotCharging,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pub timestamp: u64,
    pub percent: u8,
    pub state: SampleState,
    pub plugged: Option<bool>,
}

impl Sample {
    fn valid(self) -> bool {
        self.timestamp > 0 && self.percent <= 100
    }

    fn same_state(self, other: Self) -> bool {
        self.state == other.state && self.plugged == other.plugged
    }
}

pub fn unix_now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

pub fn sample_due(previous: Option<Sample>, sample: Sample) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    sample.timestamp > previous.timestamp
        && (sample.timestamp - previous.timestamp >= SAMPLE_INTERVAL
            || !sample.same_state(previous))
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn name(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| invalid("invalid history path component"))
}

fn openat(dir: &File, component: &OsStr, flags: i32, mode: u32) -> io::Result<File> {
    let s = name(component)?;
    // SAFETY: dir is a live descriptor and s is a terminated C string.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            s.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            mode as libc::mode_t,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful openat returned a new descriptor owned by this call.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn mkdirat(dir: &File, component: &OsStr) -> io::Result<()> {
    let s = name(component)?;
    // SAFETY: live dir fd and terminated component string.
    let result = unsafe { libc::mkdirat(dir.as_raw_fd(), s.as_ptr(), 0o700) };
    if result == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::AlreadyExists {
        Ok(())
    } else {
        Err(err)
    }
}

fn dir_child(dir: &File, component: &OsStr, create: bool) -> io::Result<File> {
    match openat(dir, component, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
            mkdirat(dir, component)?;
            openat(dir, component, libc::O_RDONLY | libc::O_DIRECTORY, 0)
        }
        other => other,
    }
}

fn private_dir(dir: &File, uid: u32) -> io::Result<()> {
    let m = dir.metadata()?;
    if m.is_dir() && m.uid() == uid && m.mode() & 0o777 == 0o700 {
        Ok(())
    } else {
        Err(invalid("battery history directory is not private"))
    }
}

fn safe_parent(dir: &File, uid: u32) -> io::Result<()> {
    let m = dir.metadata()?;
    let mode = m.mode();
    // Root-owned sticky directories (e.g. /tmp) are acceptable ancestors, but
    // never the final user state root or private directory. Refuse untrusted
    // writable parents and symlinks throughout traversal.
    let safe = m.is_dir()
        && (m.uid() == 0 || m.uid() == uid)
        && (mode & 0o022 == 0 || (m.uid() == 0 && mode & 0o1000 != 0));
    if safe {
        Ok(())
    } else {
        Err(invalid("unsafe battery history parent"))
    }
}

fn safe_file(file: &File, uid: u32) -> io::Result<()> {
    let m = file.metadata()?;
    if m.is_file() && m.uid() == uid && m.mode() & 0o777 == 0o600 && m.nlink() == 1 {
        Ok(())
    } else {
        Err(invalid("unsafe battery history file"))
    }
}

/// No persistent history is collected by the nested automated QA environment.
/// Tests use an explicit temporary state root instead of real user state.
pub fn history_enabled() -> bool {
    !cfg!(test) && std::env::var_os("VEYRA_TEST_XVFB").is_none()
}

pub fn state_root() -> Option<PathBuf> {
    if !history_enabled() {
        return None;
    }
    if let Some(path) = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from) {
        if path.is_absolute() {
            return Some(path);
        }
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    home.is_absolute().then(|| home.join(".local/state"))
}

fn root_at(path: &Path, create: bool) -> io::Result<Option<File>> {
    if !path.is_absolute() || path == Path::new("/") {
        return Err(invalid("absolute user state root required"));
    }
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    // Root itself cannot be a symlink. Traverse through directory descriptors
    // rather than checking a pathname and reopening it after a rename.
    let mut dir = File::open("/")?;
    for component in path.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(part) => {
                safe_parent(&dir, uid)?;
                dir = match dir_child(&dir, part, create) {
                    Ok(dir) => dir,
                    Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e),
                };
            }
            _ => return Err(invalid("unsafe history state root")),
        }
    }
    let m = dir.metadata()?;
    if m.uid() != uid || m.mode() & 0o022 != 0 {
        return Err(invalid("unsafe user state root"));
    }
    let veyra = match dir_child(&dir, OsStr::new("veyra"), create) {
        Ok(v) => v,
        Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let m = veyra.metadata()?;
    if m.uid() != uid || m.mode() & 0o022 != 0 {
        return Err(invalid("unsafe Veyra state directory"));
    }
    let history = match dir_child(&veyra, OsStr::new("battery-history"), create) {
        Ok(v) => v,
        Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    private_dir(&history, uid)?;
    Ok(Some(history))
}

fn load_file(dir: &File, uid: u32) -> io::Result<Vec<Sample>> {
    let f = match openat(dir, OsStr::new(DATA), libc::O_RDONLY | libc::O_NONBLOCK, 0) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    safe_file(&f, uid)?;
    let mut out = String::new();
    f.take(MAX_BYTES + 1).read_to_string(&mut out)?;
    if out.len() as u64 > MAX_BYTES {
        return Err(invalid("excessive battery history bytes"));
    }
    parse(&out)
}

fn parse(data: &str) -> io::Result<Vec<Sample>> {
    let mut lines = data.lines();
    if lines.next() != Some(MAGIC) {
        return Err(invalid("battery history format"));
    }
    let mut result = Vec::new();
    for line in lines {
        if result.len() >= MAX_POINTS {
            return Err(invalid("excessive battery samples"));
        }
        let mut p = line.split_ascii_whitespace();
        let timestamp = p
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| invalid("history timestamp"))?;
        let percent = p
            .next()
            .and_then(|v| v.parse::<u8>().ok())
            .ok_or_else(|| invalid("history percent"))?;
        let state = p
            .next()
            .and_then(|v| v.parse::<u8>().ok())
            .and_then(SampleState::parse)
            .ok_or_else(|| invalid("history state"))?;
        let plugged = match p.next() {
            Some("0") => Some(false),
            Some("1") => Some(true),
            Some("-") => None,
            _ => return Err(invalid("history power source")),
        };
        let sample = Sample {
            timestamp,
            percent,
            state,
            plugged,
        };
        if !sample.valid()
            || p.next().is_some()
            || result
                .last()
                .is_some_and(|old: &Sample| old.timestamp >= timestamp)
        {
            return Err(invalid("invalid or unordered battery history"));
        }
        result.push(sample);
    }
    Ok(result)
}

/// Read only. A missing file yields an empty history. Never creates directories.
pub fn read_at(state_dir: &Path, now: u64) -> io::Result<Vec<Sample>> {
    let Some(dir) = root_at(state_dir, false)? else {
        return Ok(Vec::new());
    };
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let mut samples = load_file(&dir, uid)?;
    samples.retain(|s| s.timestamp >= now.saturating_sub(TEN_DAYS) && s.timestamp <= now);
    Ok(samples)
}

fn write_atomic(dir: &File, uid: u32, samples: &[Sample]) -> io::Result<()> {
    let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let basename = format!(".history-{}-{n}", std::process::id());
    let temp = OsStr::new(&basename);
    let opened = openat(
        dir,
        temp,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NONBLOCK,
        0o600,
    )?;
    let filename = name(temp)?;
    let result = (|| {
        safe_file(&opened, uid)?;
        let mut file = io::BufWriter::new(opened);
        writeln!(file, "{MAGIC}")?;
        for s in samples {
            let plugged = match s.plugged {
                None => "-",
                Some(true) => "1",
                Some(false) => "0",
            };
            writeln!(
                file,
                "{} {} {} {}",
                s.timestamp,
                s.percent,
                s.state.code(),
                plugged
            )?;
        }
        file.flush()?;
        file.get_ref().sync_all()?;
        let dest = name(OsStr::new(DATA))?;
        // SAFETY: both names are validated components of the same live private dir.
        if unsafe {
            libc::renameat(
                dir.as_raw_fd(),
                filename.as_ptr(),
                dir.as_raw_fd(),
                dest.as_ptr(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        dir.sync_all()
    })();
    if result.is_err() {
        // SAFETY: remove only the temporary entry created by this operation.
        let _ = unsafe { libc::unlinkat(dir.as_raw_fd(), filename.as_ptr(), 0) };
    }
    result
}

/// Record a real sample under a process-safe nonblocking lock. A second writer
/// merges the latest file instead of replacing another process's observations.
/// Returns false for an unchanged state within the cadence, or an older sample.
pub fn record_at(state_dir: &Path, sample: Sample) -> io::Result<bool> {
    if !sample.valid() {
        return Err(invalid("invalid real battery sample"));
    }
    let dir = root_at(state_dir, true)?.ok_or_else(|| invalid("missing history directory"))?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let lock = openat(
        &dir,
        OsStr::new(LOCK),
        libc::O_RDONLY | libc::O_CREAT | libc::O_NONBLOCK,
        0o600,
    )?;
    safe_file(&lock, uid)?;
    // SAFETY: lock is an owned descriptor of a regular private file.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut samples = load_file(&dir, uid)?;
    // A backward clock step never discards future-dated historical data or
    // inserts a reordered sample; reads hide such samples until clock recovers.
    if !sample_due(samples.last().copied(), sample) {
        return Ok(false);
    }
    samples.retain(|s| s.timestamp >= sample.timestamp.saturating_sub(TEN_DAYS));
    samples.push(sample);
    if samples.len() > MAX_POINTS {
        samples.drain(..samples.len() - MAX_POINTS);
    }
    write_atomic(&dir, uid, &samples)?;
    // lock descriptor dropped, releasing flock.
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(timestamp: u64, percent: u8, state: SampleState) -> Sample {
        Sample {
            timestamp,
            percent,
            state,
            plugged: None,
        }
    }

    #[test]
    fn retains_actual_samples_and_state_transitions_without_fill() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("state");
        let first = sample(100, 51, SampleState::Discharging);
        assert!(read_at(&root, 100)?.is_empty());
        assert!(!root.exists());
        assert!(record_at(&root, first)?);
        assert!(!record_at(
            &root,
            sample(150, 50, SampleState::Discharging)
        )?);
        let change = sample(160, 50, SampleState::Charging);
        assert!(record_at(&root, change)?);
        let periodic = sample(460, 52, SampleState::Charging);
        assert!(record_at(&root, periodic)?);
        assert_eq!(read_at(&root, 460)?, vec![first, change, periodic]);
        assert!(!record_at(
            &root,
            sample(400, 10, SampleState::Discharging)
        )?);
        let next = sample(TEN_DAYS + 461, 80, SampleState::Full);
        assert!(record_at(&root, next)?);
        assert_eq!(read_at(&root, next.timestamp)?, vec![next]);
        Ok(())
    }

    #[test]
    fn rejects_symlink_or_hardlink_history_and_never_modifies_target() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("state");
        let p = sample(100, 51, SampleState::Discharging);
        assert!(record_at(&root, p)?);
        let file = root.join("veyra/battery-history/history");
        let target = tmp.path().join("target");
        std::fs::rename(&file, &target)?;
        let bytes = std::fs::read(&target)?;
        symlink(&target, &file)?;
        assert!(read_at(&root, 101).is_err());
        assert!(record_at(&root, sample(500, 50, SampleState::Charging)).is_err());
        std::fs::remove_file(&file)?;
        std::fs::hard_link(&target, &file)?;
        assert!(record_at(&root, sample(500, 50, SampleState::Charging)).is_err());
        assert_eq!(std::fs::read(&target)?, bytes);
        let symlink_root = tmp.path().join("link");
        symlink(&root, &symlink_root)?;
        assert!(read_at(&symlink_root, 500).is_err());
        Ok(())
    }

    #[test]
    fn refuses_invalid_or_future_samples_and_does_not_overwrite_corrupt_data() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("state");
        assert!(record_at(&root, sample(100, 101, SampleState::Full)).is_err());
        assert!(record_at(&root, sample(100, 100, SampleState::Full))?);
        assert!(read_at(&root, 99)?.is_empty());
        let file = root.join("veyra/battery-history/history");
        std::fs::write(&file, b"not a history")?;
        assert!(record_at(&root, sample(500, 99, SampleState::Discharging)).is_err());
        assert_eq!(std::fs::read(&file)?, b"not a history");
        Ok(())
    }

    #[test]
    fn simultaneous_writer_lock_is_nonblocking() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("state");
        assert!(record_at(&root, sample(100, 20, SampleState::Discharging))?);
        let dir = root_at(&root, false)?.unwrap();
        let lock = openat(&dir, OsStr::new(LOCK), libc::O_RDONLY, 0)?;
        // SAFETY: owned valid regular private descriptor.
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert!(record_at(&root, sample(500, 30, SampleState::Charging)).is_err());
        drop(lock);
        assert!(record_at(&root, sample(500, 30, SampleState::Charging))?);
        assert_eq!(read_at(&root, 500)?.len(), 2);
        Ok(())
    }
}
