//! Optional raw PCM output for explicit native Quick Look Play. The untrusted
//! media decoder runs only in its separate sandbox; this fixed local helper
//! receives bounded, already-checked PCM bytes, never a filename, URL, command,
//! media metadata, or access to the user's file. No device or volume changes.
use std::{
    fs,
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const PCM_MAX: usize = 24_000; // 125 ms, 48 kHz x 2 channels x 16 bits
const HELPER: &str = "/usr/bin/paplay";
const WRITE_BUDGET: Duration = Duration::from_millis(200);

enum Sink {
    // Isolated UI tests must never touch the actual user audio server.
    Test,
    Live {
        queue: SyncSender<Vec<u8>>,
        stopped: Arc<AtomicBool>,
        failed: Arc<AtomicBool>,
    },
}

pub(super) struct AudioSink(Sink);

impl AudioSink {
    pub(super) fn start() -> Option<Self> {
        if cfg!(test) || std::env::var_os("VEYRA_TEST_XVFB").is_some() {
            return Some(Self(Sink::Test));
        }
        let local = local_server()?;
        let (queue, input) = mpsc::sync_channel(2);
        let stopped = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let error = failed.clone();
        thread::Builder::new()
            .name("veyra-video-audio".into())
            .spawn(move || {
                if play(local, input, stop).is_err() {
                    error.store(true, Ordering::Release);
                }
            })
            .ok()?;
        Some(Self(Sink::Live {
            queue,
            stopped,
            failed,
        }))
    }

    /// Never waits for the OS or accepts an unbounded backlog. If playback is
    /// not keeping up, stop this audio stream; video can continue silently.
    pub(super) fn submit(&self, data: Vec<u8>) -> bool {
        if data.is_empty() || data.len() > PCM_MAX || data.len() % 4 != 0 {
            return false;
        }
        match &self.0 {
            Sink::Test => true,
            Sink::Live {
                queue,
                stopped,
                failed,
            } => {
                !stopped.load(Ordering::Acquire)
                    && !failed.load(Ordering::Acquire)
                    && queue.try_send(data).is_ok()
            }
        }
    }
}

impl Drop for AudioSink {
    fn drop(&mut self) {
        if let Sink::Live { stopped, .. } = &self.0 {
            stopped.store(true, Ordering::Release);
        }
    }
}

struct LocalServer {
    runtime: PathBuf,
    socket: PathBuf,
    exe: PathBuf,
}
fn local_server() -> Option<LocalServer> {
    let uid = unsafe { libc::geteuid() };
    let runtime = PathBuf::from(format!("/run/user/{uid}"));
    // A nested test/other private runtime must not escape to the real user's
    // audio service, even if it omitted VEYRA_TEST_XVFB.
    if std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .as_ref()
        != Some(&runtime)
    {
        return None;
    }
    let pulse = runtime.join("pulse");
    for dir in [&runtime, &pulse] {
        let meta = fs::symlink_metadata(dir).ok()?;
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
            return None;
        }
    }
    let socket = pulse.join("native");
    let meta = fs::symlink_metadata(&socket).ok()?;
    if !meta.file_type().is_socket() || meta.uid() != uid {
        return None;
    }
    let exe = fs::canonicalize(HELPER).ok()?;
    if !matches!(exe.to_str(), Some("/usr/bin/pacat" | "/usr/bin/paplay")) {
        return None;
    }
    let bin = fs::metadata("/usr/bin").ok()?;
    let helper = fs::metadata(&exe).ok()?;
    if !bin.is_dir()
        || bin.uid() == uid
        || bin.mode() & 0o022 != 0
        || !helper.is_file()
        || helper.uid() != bin.uid()
        || helper.mode() & 0o6022 != 0
        || helper.mode() & 0o111 == 0
    {
        return None;
    }
    Some(LocalServer {
        runtime,
        socket,
        exe,
    })
}

fn play(local: LocalServer, input: Receiver<Vec<u8>>, stop: Arc<AtomicBool>) -> io::Result<()> {
    let server = format!("unix:{}", local.socket.display());
    let mut child = Command::new(local.exe)
        .args([
            "--playback",
            "--raw",
            "--format=s16le",
            "--rate=48000",
            "--channels=2",
            "--latency-msec=80",
            "--process-time-msec=20",
            "--client-name=Veyra Quick Look",
            "--stream-name=Video preview",
        ])
        .arg(format!("--server={server}"))
        .env_clear()
        .env("LC_ALL", "C")
        .env("XDG_RUNTIME_DIR", local.runtime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing PCM pipe"))?;
        let fd = stdin.as_raw_fd();
        // SAFETY: the descriptor is owned by this thread until the pipe is
        // dropped; nonblocking writes have a finite wall budget.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        while !stop.load(Ordering::Acquire) {
            let pcm = match input.recv_timeout(Duration::from_millis(15)) {
                Ok(data) => data,
                Err(RecvTimeoutError::Timeout) => {
                    if child.try_wait()?.is_some() {
                        return Err(io::Error::other("PCM helper exited"));
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let limit = Instant::now() + WRITE_BUDGET;
            let mut offset = 0;
            while offset < pcm.len() && !stop.load(Ordering::Acquire) {
                if Instant::now() >= limit {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                match stdin.write(&pcm[offset..]) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(n) => offset += n,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(4))
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        drop(stdin);
        Ok(())
    })();
    // The only process signalled belongs to this playback session. In
    // particular Pause/seek/close never wait for a stale queued audio stream.
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_pcm_sink_is_bounded() {
        let sink = AudioSink::start().unwrap();
        assert!(sink.submit(vec![0; PCM_MAX]));
        assert!(!sink.submit(vec![0; PCM_MAX + 4]));
        assert!(!sink.submit(vec![0; 3]));
        assert!(!sink.submit(vec![]));
    }
}
