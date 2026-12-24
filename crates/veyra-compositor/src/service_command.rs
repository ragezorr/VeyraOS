//! A bounded local service command, used only on Control Center workers.

use std::{
    io::{self, Read},
    os::fd::AsRawFd,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_millis(1_500);
const CAPACITY: usize = 4_096;
const AUDIO_CATALOG_CAPACITY: usize = 16_384;

fn canonical_node_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 10
        && !value.starts_with('0')
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u32>().is_ok_and(|id| id != 0)
}

fn absolute_percentage(value: &str) -> bool {
    let Some(digits) = value.strip_suffix('%') else {
        return false;
    };
    !digits.is_empty()
        && digits.len() <= 3
        && (digits.len() == 1 || !digits.starts_with('0'))
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && digits.parse::<u8>().is_ok_and(|percent| percent <= 100)
}

fn default_audio(value: &str) -> bool {
    matches!(value, "@DEFAULT_AUDIO_SINK@" | "@DEFAULT_AUDIO_SOURCE@")
}

fn allowed_audio(args: &[&str]) -> bool {
    match args {
        ["list", "audio", "sinks" | "sources"] => true,
        ["inspect" | "get-volume", target] => canonical_node_id(target) || default_audio(target),
        // Only exact absolute percent and explicit 0/1 mute on a numeric
        // node. The caller separately verifies its real PipeWire token.
        ["set-volume", "--limit", "1.0", target, percent] => {
            canonical_node_id(target) && absolute_percentage(percent)
        }
        ["set-mute", target, "0" | "1"] | ["set-default", target] => canonical_node_id(target),
        _ => false,
    }
}

pub(crate) fn run(exe: &str, args: &[&str]) -> io::Result<String> {
    run_bounded(exe, args, LIMIT)
}

/// Same fixed executable/argument allowlist, shorter caller deadline for a
/// continuous gesture. Never start a subprocess when no budget remains.
pub(crate) fn run_bounded(exe: &str, args: &[&str], limit: Duration) -> io::Result<String> {
    if limit.is_zero() {
        return Err(io::Error::from(io::ErrorKind::TimedOut));
    }
    if !matches!(exe, "/usr/bin/wpctl" | "/usr/bin/busctl" | "/usr/bin/nmcli")
        || (exe == "/usr/bin/wpctl" && !allowed_audio(args))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported desktop service helper",
        ));
    }
    // SAFETY: gets the effective user ID; no pointers or mutable state.
    let uid = unsafe { libc::geteuid() };
    // Fixed local socket directory on Arch. Do not honor environment
    // overrides of the service address, executable, pager, or loader.
    let mut command = Command::new(exe);
    command
        .args(args)
        .current_dir("/")
        .env_clear()
        .env("LC_ALL", "C")
        .env("NO_COLOR", "1")
        .env("SYSTEMD_COLORS", "0")
        .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"));
    let capacity = if exe == "/usr/bin/wpctl" && matches!(args.first(), Some(&"list" | &"inspect"))
    {
        AUDIO_CATALOG_CAPACITY
    } else {
        CAPACITY
    };
    capture(command, LIMIT.min(limit), capacity)
}

fn capture(mut command: Command, limit: Duration, capacity: usize) -> io::Result<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing desktop service response pipe"))?;
        let fd = output.as_raw_fd();
        // SAFETY: the owned ChildStdout remains valid through both fcntl calls.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let deadline = Instant::now() + limit;
        let mut data = Vec::new();
        let mut chunk = [0; 512];
        let mut eof = false;
        let mut exited = false;
        while Instant::now() < deadline {
            if !eof {
                match output.read(&mut chunk) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        if data.len() + n > capacity {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "desktop service response too large",
                            ));
                        }
                        data.extend_from_slice(&chunk[..n]);
                        continue;
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                        ) => {}
                    Err(e) => return Err(e),
                }
            }
            if !exited && let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(io::Error::other("desktop service helper failed"));
                }
                exited = true;
            }
            if eof && exited {
                return String::from_utf8(data)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if eof {
                // Pipe already closed: wait briefly for child status without
                // polling a permanently readable HUP or spinning.
                thread::sleep(remaining.min(Duration::from_millis(1)));
            } else {
                // Block until bytes/HUP instead of quantizing every helper
                // round trip to an unconditional 8 ms sleep. No detached
                // subprocess or idle worker polling.
                let mut descriptor = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let timeout = remaining.as_millis().max(1).min(i32::MAX as u128) as i32;
                // SAFETY: descriptor points to one live owned pipe fd.
                let result = unsafe { libc::poll(&mut descriptor, 1, timeout) };
                if result < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::Interrupted {
                        return Err(err);
                    }
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "desktop service helper timed out",
        ))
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
    fn rejects_environment_executable_override() {
        assert_eq!(
            run("wpctl", &[]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn audio_allowlist_rejects_relative_arbitrary_stream_or_default_alias_mutations() {
        for valid in [
            &["list", "audio", "sinks"][..],
            &["list", "audio", "sources"],
            &["inspect", "@DEFAULT_AUDIO_SOURCE@"],
            &["get-volume", "42"],
            &["set-volume", "--limit", "1.0", "42", "73%"],
            &["set-volume", "--limit", "1.0", "42", "0%"],
            &["set-mute", "42", "1"],
            &["set-default", "42"],
        ] {
            assert!(allowed_audio(valid));
        }
        for invalid in [
            &["set-volume", "--limit", "1.0", "42", "10%+"][..],
            &["set-volume", "--limit", "1.0", "42", "101%"],
            &[
                "set-volume",
                "--limit",
                "1.0",
                "@DEFAULT_AUDIO_SINK@",
                "50%",
            ],
            &["set-volume", "--pid", "42", "50%"],
            &["set-mute", "42", "toggle"],
            &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "1"],
            &["set-default", "00042"],
            &["set-default", "0"],
            &["set-default", "4294967296"],
            &["set-profile", "42", "1"],
            &["clear-default", "42"],
            &["settings", "foo", "bar"],
            &["inspect", "-a"],
            &["status"],
            &["list", "video", "sources"],
        ] {
            assert!(!allowed_audio(invalid));
        }
    }

    #[test]
    fn bounds_process_and_output_without_contacting_any_service() {
        let mut print = Command::new("/usr/bin/printf");
        print.arg("abcdefgh");
        assert_eq!(capture(print, LIMIT, 8).unwrap(), "abcdefgh");
        let mut oversized = Command::new("/usr/bin/printf");
        oversized.arg("abcdefgh");
        assert_eq!(
            capture(oversized, LIMIT, 7).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut slow = Command::new("/usr/bin/sleep");
        slow.arg("5");
        let now = Instant::now();
        assert_eq!(
            capture(slow, Duration::from_millis(30), 32)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(now.elapsed() < Duration::from_secs(2));
    }
}
