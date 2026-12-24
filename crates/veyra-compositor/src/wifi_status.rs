//! Read-only snapshot of the currently connected Wi-Fi network.
use std::{
    cell::RefCell,
    fmt, fs,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::net::UnixStream,
    },
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Status {
    Connected,
    Disconnected,
    Disabled,
    Unavailable,
    #[default]
    Unknown,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub struct Snapshot {
    pub status: Status,
    pub network: Option<String>,
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("status", &self.status)
            .field("has_network_name", &self.network.is_some())
            .finish()
    }
}

pub struct Monitor {
    current: Arc<Mutex<Snapshot>>,
    cached: RefCell<Snapshot>,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    worker: Thread,
    reader: UnixStream,
}

impl Monitor {
    pub fn start() -> io::Result<Self> {
        let (reader, mut writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let current = Arc::new(Mutex::new(Snapshot::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicBool::new(false));
        let polling = active.clone();
        let dest = current.clone();
        let end = stop.clone();
        let worker = thread::Builder::new()
            .name("veyra-wifi-status".into())
            .spawn(move || {
                while !end.load(Ordering::Acquire) {
                    if !polling.load(Ordering::Acquire) {
                        thread::park();
                        continue;
                    }
                    let next = detect(nmcli, kernel_fallback);
                    let changed = match dest.lock() {
                        Ok(mut curr) if *curr != next => {
                            *curr = next;
                            true
                        }
                        _ => false,
                    };
                    if changed {
                        let _ = writer.write(&[1]);
                    }
                    thread::park_timeout(Duration::from_secs(10));
                }
            })?;
        Ok(Self {
            current,
            cached: RefCell::new(Snapshot::default()),
            stop,
            active,
            worker: worker.thread().clone(),
            reader,
        })
    }

    pub fn set_active(&self, active: bool) {
        if self.active.swap(active, Ordering::AcqRel) != active {
            self.worker.unpark();
        }
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }

    pub fn snapshot(&self) -> Snapshot {
        if let Ok(value) = self.current.try_lock() {
            self.cached.replace(value.clone());
        }
        self.cached.borrow().clone()
    }

    pub fn drain(&self) -> bool {
        let mut reader = &self.reader;
        let mut buffer = [0; 64];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => return false,
                Ok(_) => continue,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.unpark();
    }
}

fn detect(
    mut run: impl FnMut(&[&str]) -> Option<String>,
    fallback: impl FnOnce() -> Status,
) -> Snapshot {
    let status_only = |status| Snapshot {
        status,
        network: None,
    };
    let general = run(&["-t", "-f", "RUNNING,WIFI", "general", "status"]);
    match general.as_deref().map(str::trim) {
        Some("running:disabled") => return status_only(Status::Disabled),
        Some("running:enabled") => (),
        _ => return status_only(fallback()),
    }
    let Some(devices) = run(&[
        "-t",
        "-e",
        "yes",
        "-f",
        "DEVICE,TYPE,STATE",
        "device",
        "status",
    ]) else {
        return status_only(fallback());
    };
    let mut available = false;
    for row in devices.lines() {
        let fields = split_escaped(row);
        let [name, kind, state] = fields.as_slice() else {
            continue;
        };
        if kind != "wifi" {
            continue;
        }
        available = true;
        if (state == "connected" || state == "connected (externally)") && !name.is_empty() {
            // This reads only NetworkManager's existing cache. --rescan no is
            // explicit; no IP/MAC/profile, password or out-of-band scan.
            let cached = run(&[
                "-t",
                "-e",
                "yes",
                "-f",
                "IN-USE,SSID",
                "device",
                "wifi",
                "list",
                "--rescan",
                "no",
                "ifname",
                name,
            ]);
            let network = cached.as_deref().and_then(active_ssid);
            return Snapshot {
                status: Status::Connected,
                network,
            };
        }
    }
    status_only(if available {
        Status::Disconnected
    } else {
        Status::Unavailable
    })
}

fn split_escaped(row: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut escaped = false;
    for ch in row.chars() {
        if escaped {
            fields.last_mut().unwrap().push(ch);
            escaped = false;
        } else {
            match ch {
                '\\' => escaped = true,
                ':' => fields.push(String::new()),
                _ => fields.last_mut().unwrap().push(ch),
            }
        }
    }
    if escaped {
        fields.last_mut().unwrap().push('\\');
    }
    fields
}

fn active_ssid(table: &str) -> Option<String> {
    let raw = table.lines().find_map(|line| line.strip_prefix("*:"))?;
    let fields = split_escaped(raw);
    let [name] = fields.as_slice() else {
        return None;
    };
    let display: String = name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(32)
        .collect();
    (!display.trim().is_empty() && display != "--").then_some(display)
}

fn kernel_fallback() -> Status {
    // Outside NM, never confuse the name of an interface or a saved profile
    // with an SSID. Lack of NM is a valid unknown state, not fake connectivity.
    let Ok(interfaces) = fs::read_dir("/sys/class/net") else {
        return Status::Unknown;
    };
    if interfaces.take(128).flatten().any(|entry| {
        let path = entry.path();
        path.join("phy80211").exists() || path.join("wireless").exists()
    }) {
        Status::Unknown
    } else {
        Status::Unavailable
    }
}

fn nmcli(args: &[&str]) -> Option<String> {
    bounded_command(
        Path::new("/usr/bin/nmcli"),
        args,
        Duration::from_millis(1500),
    )
}

fn bounded_command(exe: &Path, args: &[&str], limit: Duration) -> Option<String> {
    let mut child = Command::new(exe)
        .args(args)
        .env("LC_ALL", "C")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = (|| {
        let mut output = child.stdout.take()?;
        // SAFETY: the owned stdout pipe remains live for the fcntl calls.
        let flags = unsafe { libc::fcntl(output.as_raw_fd(), libc::F_GETFL) };
        if flags < 0
            || unsafe { libc::fcntl(output.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) }
                < 0
        {
            return None;
        }
        let deadline = Instant::now() + limit;
        let mut data = Vec::new();
        let mut buffer = [0u8; 4096];
        let mut exited = false;
        let mut eof = false;
        while Instant::now() < deadline {
            if !eof {
                match output.read(&mut buffer) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        if data.len() + n > 64 * 1024 {
                            return None;
                        }
                        data.extend_from_slice(&buffer[..n]);
                        continue;
                    }
                    Err(err)
                        if matches!(
                            err.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => return None,
                }
            }
            if !exited {
                if let Some(status) = child.try_wait().ok()? {
                    if !status.success() {
                        return None;
                    }
                    exited = true;
                }
            }
            if eof && exited {
                return Some(String::from_utf8_lossy(&data).into_owned());
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_only_active_ssid_from_cache_and_preserves_escaping() {
        let sample = detect(
            |args| {
                Some(
                    match args[3] {
                        "general" => "running:enabled\n",
                        _ if args.contains(&"status") => "wl\\:0:wifi:connected\n",
                        _ => {
                            assert!(args.windows(2).any(|pair| pair == ["--rescan", "no"]));
                            assert!(args.windows(2).any(|pair| pair == ["ifname", "wl:0"]));
                            ":neighbor\n*:my\\:net\\\\wifi\n"
                        }
                    }
                    .to_owned(),
                )
            },
            || panic!("no fallback expected"),
        );
        assert_eq!(sample.status, Status::Connected);
        assert_eq!(sample.network.as_deref(), Some("my:net\\wifi"));
        assert!(!format!("{sample:?}").contains("my:net"));
    }

    #[test]
    fn disabled_absent_disconnected_unknown_and_unnamed_are_distinct() {
        for (general, devices, expected) in [
            ("running:disabled", "", Status::Disabled),
            (
                "running:enabled",
                "enp0:ethernet:connected",
                Status::Unavailable,
            ),
            (
                "running:enabled",
                "wlan0:wifi:disconnected",
                Status::Disconnected,
            ),
            ("running:enabled", "wlan0:wifi:connected", Status::Connected),
            ("not running:unknown", "", Status::Unknown),
        ] {
            let mut replies = [general, devices, ":unrelated"].into_iter();
            let value = detect(|_| replies.next().map(str::to_owned), || Status::Unknown);
            assert_eq!(value.status, expected);
            assert_eq!(value.network, None);
        }
    }

    #[test]
    fn external_query_has_a_deadline_and_no_shell() {
        let t = Instant::now();
        assert!(
            bounded_command(
                Path::new("/usr/bin/sleep"),
                &["3"],
                Duration::from_millis(50)
            )
            .is_none()
        );
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
