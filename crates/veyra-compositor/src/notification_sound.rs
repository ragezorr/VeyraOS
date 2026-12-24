//! Optional, short local notification chime. The application supplies neither
//! sound paths nor command arguments; only Veyra's explicit per-app setting
//! calls this module. No audio process or thread exists while idle.
use std::{
    fs,
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::Path,
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

const PLAYER: &str = "/usr/bin/pw-play";
const RATE: usize = 16_000;
const SAMPLES: usize = 1_840; // 115 ms; under one normal 4 KiB pipe buffer.
const COOLDOWN: Duration = Duration::from_millis(600);
const BUDGET: Duration = Duration::from_millis(1_500);

#[derive(Default)]
struct Gate {
    last: Option<Instant>,
    active: bool,
}
impl Gate {
    fn begin(&mut self, now: Instant) -> bool {
        if self.active
            || self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) < COOLDOWN)
        {
            return false;
        }
        self.last = Some(now);
        self.active = true;
        true
    }
}
static GATE: Mutex<Gate> = Mutex::new(Gate {
    last: None,
    active: false,
});

struct InFlight;
impl Drop for InFlight {
    fn drop(&mut self) {
        if let Ok(mut gate) = GATE.lock() {
            gate.active = false;
        }
    }
}

/// Called only by the compositor after an allowed new arrival. Render/input
/// processing never waits on audio or on an existing player.
pub(crate) fn request() {
    if std::env::var_os("VEYRA_TEST_XVFB").is_some() || cfg!(test) {
        if std::env::var_os("VEYRA_DESKTOP_TRACE").is_some() {
            eprintln!("desktop notification sound requested");
        }
        return;
    }
    let Ok(mut gate) = GATE.try_lock() else {
        return;
    };
    if !gate.begin(Instant::now()) {
        return;
    }
    drop(gate);
    if thread::Builder::new()
        .name("veyra-notification-sound".into())
        .spawn(|| {
            let _guard = InFlight;
            let _ = play();
        })
        .is_err()
    {
        if let Ok(mut gate) = GATE.lock() {
            gate.active = false;
        }
    }
}

fn pcm() -> Vec<u8> {
    let mut out = Vec::with_capacity(SAMPLES * 2);
    for n in 0..SAMPLES {
        let t = n as f32 / RATE as f32;
        let phase = n as f32 / (SAMPLES - 1) as f32;
        let gain = (std::f32::consts::PI * phase).sin().powi(2) * (1. - phase * 0.45);
        let carrier = (std::f32::consts::TAU * 660. * t).sin() * 0.72
            + (std::f32::consts::TAU * 880. * t).sin() * 0.28;
        let sample = (carrier * gain * 3600.) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

fn play() -> io::Result<()> {
    // SAFETY: get the actual effective user identifier, no borrowed pointers.
    let uid = unsafe { libc::geteuid() };
    let runtime = format!("/run/user/{uid}");
    let socket = Path::new(&runtime).join("pipewire-0");
    if !fs::symlink_metadata(&socket).is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid) {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "audio service unavailable",
        ));
    }
    // Fixed system helper only. Accept the mapped owner of /usr/bin (UID 0
    // or overflow UID in a user namespace); never a user-owned/writable helper.
    let directory = fs::metadata("/usr/bin")?;
    let executable = fs::canonicalize(PLAYER)?;
    let meta = fs::metadata(&executable)?;
    if !matches!(
        executable.to_str(),
        Some("/usr/bin/pw-cat" | "/usr/bin/pw-play")
    ) || !directory.is_dir()
        || directory.uid() == uid
        || directory.mode() & 0o022 != 0
        || !meta.is_file()
        || meta.uid() != directory.uid()
        || meta.mode() & 0o6022 != 0
        || meta.mode() & 0o111 == 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "untrusted audio helper",
        ));
    }
    let mut child = Command::new(PLAYER)
        .args([
            "--raw",
            "--rate",
            "16000",
            "--channels",
            "1",
            "--format",
            "s16",
            "--media-role",
            "Notification",
            "--volume",
            "0.35",
            "-",
        ])
        .env_clear()
        .env("LC_ALL", "C")
        .env("XDG_RUNTIME_DIR", &runtime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        let until = Instant::now() + BUDGET;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing audio pipe"))?;
        let fd = input.as_raw_fd();
        // SAFETY: input owns this descriptor until dropped below.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let data = pcm();
        let mut offset = 0;
        while offset < data.len() {
            if Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match input.write(&data[offset..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => offset += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(8))
                }
                Err(e) => return Err(e),
            }
        }
        drop(input);
        while Instant::now() < until {
            if let Some(status) = child.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other("audio playback failed"))
                };
            }
            thread::sleep(Duration::from_millis(12));
        }
        Err(io::ErrorKind::TimedOut.into())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_chime_is_soft_and_has_silent_edges() {
        let data = pcm();
        assert_eq!(data.len(), SAMPLES * 2);
        assert!(data.len() < 4096);
        let samples: Vec<_> = data
            .chunks_exact(2)
            .map(|s| i16::from_le_bytes([s[0], s[1]]))
            .collect();
        assert_eq!(*samples.first().unwrap(), 0);
        assert_eq!(*samples.last().unwrap(), 0);
        assert!(samples.iter().any(|&n| n.abs() > 1000));
        assert!(samples.iter().all(|&n| n.abs() <= 3600));
    }
    #[test]
    fn does_not_stack_or_replay_during_cooldown() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert!(gate.begin(now));
        assert!(!gate.begin(now + Duration::from_secs(1)));
        gate.active = false;
        assert!(!gate.begin(now + COOLDOWN - Duration::from_millis(1)));
        assert!(gate.begin(now + COOLDOWN));
    }
}
