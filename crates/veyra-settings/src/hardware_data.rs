//! Read-only host information for System Settings' hardware pages.
//!
//! Call the independent page probes from a background worker, never from
//! painting or a Wayland callback. There are no setters, audio streams,
//! interactive authorization prompts, service starts, scans or host writes.
//! Process helpers are fixed absolute getter commands with bounded output and
//! time. Only the requested user-visible properties are retained.

use std::{
    ffi::CStr,
    fs::{self, OpenOptions},
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

static CANCEL_COMMANDS: AtomicBool = AtomicBool::new(false);

/// The Settings process has one probe worker. On its shutdown no new
/// getters may start; the existing exact child is killed/reaped by the
/// same bounded capture cleanup path, not by process-name matching.
pub(crate) fn cancel_commands() {
    CANCEL_COMMANDS.store(true, Ordering::Relaxed);
}

const CAPACITY: usize = 64 * 1024;
const COMMAND_LIMIT: Duration = Duration::from_millis(1_500);
const SYSFS_LIMIT: usize = 256;
const MAX_DEVICES: usize = 128;
const WPCTL: &str = "/usr/bin/wpctl";
const PACTL: &str = "/usr/bin/pactl";
const BUSCTL: &str = "/usr/bin/busctl";
const NMCLI: &str = "/usr/bin/nmcli";
const BUS_FLAGS: [&str; 6] = [
    "--system",
    "--no-pager",
    "--full",
    "--auto-start=no",
    "--allow-interactive-authorization=no",
    "--timeout=1s",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Availability {
    #[default]
    Unavailable,
    Absent,
    Present,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AudioEndpoint {
    pub name: Option<String>,
    /// May exceed 100: software amplification is a real setting. Never
    /// clamp a genuine reading to 100 and claim that was the current value.
    pub volume_percent: Option<u16>,
    pub muted: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AudioData {
    pub output: Option<AudioEndpoint>,
    pub input: Option<AudioEndpoint>,
    pub output_availability: Availability,
    pub input_availability: Availability,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BrightnessData {
    pub percent: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatteryState {
    Charging,
    Discharging,
    Full,
    NotCharging,
    Empty,
    PendingCharge,
    PendingDischarge,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BatteryData {
    pub percent: Option<u8>,
    pub state: Option<BatteryState>,
    pub plugged: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AboutData {
    pub os_name: Option<String>,
    pub kernel: Option<String>,
    pub architecture: Option<String>,
    pub device_model: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HardwareData {
    pub audio: AudioData,
    pub brightness: Option<BrightnessData>,
    pub brightness_availability: Availability,
    pub battery: Option<BatteryData>,
    pub battery_availability: Availability,
    pub about: AboutData,
}

/// Do not allow a later caller to accidentally turn the Settings reader into
/// a generic command executor. Exact getter forms only, including the shared
/// network readers' fixed NM/BlueZ queries. No user text becomes an option.
fn allowed_command(exe: &str, args: &[&str]) -> bool {
    if args.len() > 32 || args.iter().map(|s| s.len()).sum::<usize>() > 4096 {
        return false;
    }
    match exe {
        WPCTL => {
            matches!(
                args,
                [
                    "get-volume" | "inspect",
                    "@DEFAULT_AUDIO_SINK@" | "@DEFAULT_AUDIO_SOURCE@"
                ]
            ) || matches!(args,["get-volume",id] if id.parse::<u32>().ok().is_some_and(|n|n>0) && id.bytes().all(|b|b.is_ascii_digit()))
        }
        PACTL => matches!(
            args,
            ["get-default-sink" | "get-default-source"]
                | ["get-sink-volume" | "get-sink-mute", "@DEFAULT_SINK@"]
                | ["get-source-volume" | "get-source-mute", "@DEFAULT_SOURCE@"]
                | ["list", "sinks" | "sources"]
        ),
        NMCLI => matches!(
            args,
            [
                "-w",
                "1",
                "-t",
                "-e",
                "yes",
                "-f",
                "RUNNING,WIFI-HW,WIFI",
                "general",
                "status"
            ] | [
                "-w",
                "1",
                "-t",
                "-e",
                "yes",
                "-f",
                "TYPE,STATE",
                "device",
                "status"
            ] | [
                "-w",
                "1",
                "-t",
                "-e",
                "yes",
                "-f",
                "IN-USE,SSID,SIGNAL",
                "device",
                "wifi",
                "list",
                "--rescan",
                "no"
            ]
        ),
        BUSCTL => {
            let Some(command) = args.strip_prefix(&BUS_FLAGS) else {
                return false;
            };
            match command {
                [
                    "call",
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "NameHasOwner",
                    "s",
                    "org.bluez" | "org.freedesktop.NetworkManager" | "org.freedesktop.UPower",
                ] => true,
                ["--list", "tree", "org.bluez"] => true,
                ["get-property", "org.bluez", path, iface, property] => {
                    valid_object_path(path)
                        && path.starts_with("/org/bluez/")
                        && matches!(
                            (*iface, *property),
                            ("org.bluez.Adapter1", "Powered")
                                | ("org.bluez.Device1", "Connected" | "Alias" | "Name")
                        )
                }
                [
                    "call",
                    "org.freedesktop.UPower",
                    "/org/freedesktop/UPower",
                    "org.freedesktop.UPower",
                    "EnumerateDevices",
                ] => true,
                [
                    "get-property",
                    "org.freedesktop.UPower",
                    path,
                    "org.freedesktop.UPower.Device",
                    "Type",
                    "PowerSupply",
                    "IsPresent",
                    "HasHistory",
                ] => valid_history_device_path(path),
                [
                    "call",
                    "org.freedesktop.UPower",
                    path,
                    "org.freedesktop.UPower.Device",
                    "GetHistory",
                    "suu",
                    "charge" | "rate",
                    duration,
                    resolution,
                ] => {
                    valid_history_device_path(path)
                        && matches!(
                            (*duration, *resolution),
                            ("86400", "96") | ("864000", "240")
                        )
                }
                [
                    "get-property",
                    "org.freedesktop.UPower",
                    "/org/freedesktop/UPower/devices/DisplayDevice",
                    "org.freedesktop.UPower.Device",
                    "Type" | "IsPresent" | "Percentage" | "State",
                ] => true,
                [
                    "get-property",
                    "org.freedesktop.UPower",
                    "/org/freedesktop/UPower",
                    "org.freedesktop.UPower",
                    "OnBattery",
                ] => true,
                _ => false,
            }
        }
        _ => false,
    }
}

fn valid_history_device_path(path: &str) -> bool {
    path.strip_prefix("/org/freedesktop/UPower/devices/")
        .is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix.len() <= 128
                && suffix != "DisplayDevice"
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

fn valid_object_path(path: &str) -> bool {
    path.len() <= 256
        && path.starts_with('/')
        && path.split('/').skip(1).all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

pub(crate) fn read_command(exe: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    if !allowed_command(exe, args) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported settings getter",
        ));
    }
    // SAFETY: geteuid does not dereference user memory.
    let uid = unsafe { libc::geteuid() };
    let mut command = Command::new(exe);
    command
        .args(args)
        .current_dir("/")
        .env_clear()
        .env("LC_ALL", "C")
        .env("NO_COLOR", "1")
        .env("SYSTEMD_COLORS", "0")
        .env("SYSTEMD_PAGER", "cat")
        .env("SYSTEMD_PAGERSECURE", "1")
        // Use actual current user's local service; no caller-controlled
        // remote PipeWire/Pulse/D-Bus address, pager, launcher or loader.
        .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
        // Explicit local endpoints prevent reading a caller-configured
        // remote service and Pulse's legacy automatic daemon spawning.
        .env("PULSE_SERVER", format!("unix:/run/user/{uid}/pulse/native"))
        .env("PIPEWIRE_REMOTE", "pipewire-0");
    capture(command, COMMAND_LIMIT, CAPACITY)
}

fn capture(mut command: Command, limit: Duration, capacity: usize) -> io::Result<Vec<u8>> {
    if CANCEL_COMMANDS.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "settings closed",
        ));
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing getter pipe"))?;
        let fd = output.as_raw_fd();
        // SAFETY: ChildStdout owns fd throughout the fcntl operations.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let deadline = Instant::now() + limit;
        let mut data = Vec::new();
        let mut chunk = [0u8; 1024];
        let mut eof = false;
        let mut exited = false;
        while Instant::now() < deadline {
            if CANCEL_COMMANDS.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "settings closed",
                ));
            }
            if !eof {
                match output.read(&mut chunk) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        if n > capacity.saturating_sub(data.len()) {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "getter response too large",
                            ));
                        }
                        data.extend_from_slice(&chunk[..n]);
                        continue;
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) => return Err(error),
                }
            }
            if !exited && let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(io::Error::other("getter failed"));
                }
                exited = true;
            }
            if eof && exited {
                return Ok(data);
            }
            thread::sleep(Duration::from_millis(8));
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "getter timed out"))
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn text_command(exe: &str, args: &[&str]) -> Option<String> {
    String::from_utf8(read_command(exe, args).ok()?).ok()
}

/// Drop control/bidi formatting, not ordinary language. Display bounded human
/// labels only; technical sink identities are never returned as labels.
fn clean_text(raw: &str) -> Option<String> {
    let text: String=raw.chars().filter(|&ch| {
        !ch.is_control() && !matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    }).take(160).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Quoted values from wpctl and os-release are evaluated as text, never a
/// shell expression. Unquoted content is likewise literal.
fn unquote(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let first = raw.chars().next()?;
    if first != '\'' && first != '"' {
        return clean_text(raw);
    }
    let mut chars = raw.chars();
    chars.next();
    let mut value = String::new();
    let mut escaped = false;
    let mut closed = false;
    for ch in chars.by_ref() {
        if escaped {
            // os-release/print formats use quoted escaped characters.
            // Preserve all literal content rather than perform expansion.
            value.push(ch);
            escaped = false;
        } else if ch == '\\' && first == '"' {
            escaped = true;
        } else if ch == first {
            closed = true;
            break;
        } else {
            value.push(ch);
        }
    }
    if !closed || escaped || chars.any(|ch| !ch.is_whitespace()) {
        return None;
    }
    clean_text(&value)
}

fn parse_wpctl_volume(raw: &str) -> Option<(u16, bool)> {
    let mut parts = raw.split_ascii_whitespace();
    if parts.next()? != "Volume:" {
        return None;
    }
    let ratio = parts.next()?.parse::<f64>().ok()?;
    if !ratio.is_finite() || ratio < 0. || ratio * 100. > f64::from(u16::MAX) {
        return None;
    }
    let muted = match parts.next() {
        None => false,
        Some("[MUTED]") if parts.next().is_none() => true,
        _ => return None,
    };
    Some(((ratio * 100.).round() as u16, muted))
}

fn parse_wpctl_node(raw: &str) -> Option<u32> {
    let first = raw.lines().find(|line| !line.trim().is_empty())?.trim();
    let (id, kind) = first.strip_prefix("id ")?.split_once(',')?;
    if kind.trim() != "type PipeWire:Interface:Node" {
        return None;
    }
    id.parse::<u32>().ok().filter(|&n| n > 0)
}

fn parse_wpctl_name(raw: &str) -> Option<String> {
    let mut description = None;
    let mut nick = None;
    let mut device_description = None;
    for line in raw.lines() {
        let line = line.trim().trim_start_matches('*').trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let parsed = match key.trim() {
            "node.description" => &mut description,
            "node.nick" => &mut nick,
            "device.description" => &mut device_description,
            _ => continue,
        };
        if parsed.is_none() {
            *parsed = unquote(value);
        }
    }
    description.or(nick).or(device_description)
}

fn parse_pulse_volume(raw: &str) -> Option<u16> {
    let first = raw.lines().next()?.trim();
    let content = first.strip_prefix("Volume:")?;
    let mut sum = 0u64;
    let mut channels = 0u64;
    for token in content.split_ascii_whitespace() {
        let Some(value) = token.strip_suffix('%') else {
            continue;
        };
        let percent = value.parse::<u16>().ok()?;
        sum += u64::from(percent);
        channels += 1;
        if channels > 64 {
            return None;
        }
    }
    if channels == 0 {
        return None;
    }
    // Pulse's node has per-channel percentages; expose their actual
    // arithmetic mean, not an invented 100% clamp.
    u16::try_from((sum + channels / 2) / channels).ok()
}

fn parse_pulse_mute(raw: &str) -> Option<bool> {
    match raw.trim() {
        "Mute: yes" => Some(true),
        "Mute: no" => Some(false),
        _ => None,
    }
}

fn parse_default(raw: &str) -> Option<String> {
    // Technology ID only for exact matching inside listing; never expose it
    // as the user-visible device name (often contains hardware paths).
    let id = raw.trim();
    if id.is_empty()
        || id.len() > 512
        || id.contains(char::is_whitespace)
        || id.chars().any(char::is_control)
    {
        return None;
    }
    Some(id.to_owned())
}

fn parse_pulse_description(raw: &str, default: &str) -> Option<String> {
    let mut name: Option<&str> = None;
    let mut description: Option<String> = None;
    let mut result = None;
    let mut matched = false;
    let commit = |name: Option<&str>,
                  description: &mut Option<String>,
                  result: &mut Option<String>,
                  matched: &mut bool|
     -> Option<()> {
        if name == Some(default) {
            if *matched {
                return None;
            }
            *matched = true;
            *result = description.take();
        } else {
            *description = None;
        }
        Some(())
    };
    for line in raw.lines() {
        let line = line.trim();
        if line.starts_with("Sink #") || line.starts_with("Source #") {
            commit(name, &mut description, &mut result, &mut matched)?;
            name = None;
        } else if let Some(id) = line.strip_prefix("Name:") {
            name = Some(id.trim());
        } else if let Some(label) = line.strip_prefix("Description:") {
            description = clean_text(label);
        }
    }
    commit(name, &mut description, &mut result, &mut matched)?;
    result
}

#[derive(Clone, Copy)]
enum Direction {
    Output,
    Input,
}

impl Direction {
    fn wpctl_target(self) -> &'static str {
        match self {
            Self::Output => "@DEFAULT_AUDIO_SINK@",
            Self::Input => "@DEFAULT_AUDIO_SOURCE@",
        }
    }
    fn pulse_args(
        self,
    ) -> (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    ) {
        match self {
            Self::Output => (
                "get-default-sink",
                "get-sink-volume",
                "get-sink-mute",
                "@DEFAULT_SINK@",
                "sinks",
            ),
            Self::Input => (
                "get-default-source",
                "get-source-volume",
                "get-source-mute",
                "@DEFAULT_SOURCE@",
                "sources",
            ),
        }
    }
}

fn read_endpoint(direction: Direction) -> (Option<AudioEndpoint>, Availability) {
    let target = direction.wpctl_target();
    let inspect = text_command(WPCTL, &["inspect", target]);
    if let Some(node) = inspect.as_deref() {
        let name = parse_wpctl_name(node);
        if let Some(id) = parse_wpctl_node(node) {
            // Inspect resolves the default to a real node first. Reading its
            // numeric ID avoids pairing another node's volume with this name
            // when the default changes between the two getter calls.
            let id = id.to_string();
            let volume = text_command(WPCTL, &["get-volume", &id])
                .and_then(|line| parse_wpctl_volume(&line));
            return (
                Some(AudioEndpoint {
                    name,
                    volume_percent: volume.map(|v| v.0),
                    muted: volume.map(|v| v.1),
                }),
                Availability::Present,
            );
        }
        if name.is_some() {
            // An unfamiliar inspect format can establish a real description,
            // but not reliably relate a second query's volume to that node.
            return (
                Some(AudioEndpoint {
                    name,
                    ..Default::default()
                }),
                Availability::Present,
            );
        }
    }
    if let Some((volume_percent, muted)) =
        text_command(WPCTL, &["get-volume", target]).and_then(|s| parse_wpctl_volume(&s))
    {
        return (
            Some(AudioEndpoint {
                name: None,
                volume_percent: Some(volume_percent),
                muted: Some(muted),
            }),
            Availability::Present,
        );
    }
    // If no PipeWire default can be established, query the local Pulse
    // service. Never merge fields from the two service protocols.
    let (default, volume_cmd, mute_cmd, marker, listing) = direction.pulse_args();
    let Some(default_raw) = text_command(PACTL, &[default]) else {
        return if text_command(PACTL, &["list", listing]).is_some_and(|s| s.trim().is_empty()) {
            (None, Availability::Absent)
        } else {
            (None, Availability::Unavailable)
        };
    };
    if default_raw.trim().is_empty() {
        return (None, Availability::Absent);
    }
    let Some(default) = parse_default(&default_raw) else {
        return (None, Availability::Unavailable);
    };
    let volume_percent =
        text_command(PACTL, &[volume_cmd, marker]).and_then(|line| parse_pulse_volume(&line));
    let muted = text_command(PACTL, &[mute_cmd, marker]).and_then(|line| parse_pulse_mute(&line));
    let name = text_command(PACTL, &["list", listing])
        .and_then(|data| parse_pulse_description(&data, &default));
    // Confirm default didn't change while commands were being read: never
    // combine a former device's label with a replacement device's volume.
    let confirmed =
        text_command(PACTL, &[direction.pulse_args().0]).and_then(|data| parse_default(&data));
    if confirmed.as_deref() != Some(default.as_str()) {
        return (None, Availability::Unavailable);
    }
    (
        Some(AudioEndpoint {
            name,
            volume_percent,
            muted,
        }),
        Availability::Present,
    )
}

pub(crate) fn read_audio() -> AudioData {
    let (output, output_availability) = read_endpoint(Direction::Output);
    let (input, input_availability) = read_endpoint(Direction::Input);
    AudioData {
        output,
        input,
        output_availability,
        input_availability,
    }
}

/// Read only fixed, small kernel properties. A symlink property is rejected;
/// actual class entry symlinks are separately canonicalized under devices.
fn read_attr(path: &Path, limit: usize) -> io::Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "nonregular property",
        ));
    }
    let mut data = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut data)?;
    if data.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "overlong property",
        ));
    }
    String::from_utf8(data)
        .map(|s| s.trim().to_owned())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn attr(node: &Path, key: &str) -> Option<String> {
    read_attr(&node.join(key), SYSFS_LIMIT).ok()
}

fn verified_node(entry: &fs::DirEntry, devices: &Path) -> Option<PathBuf> {
    if !entry.file_type().ok()?.is_symlink() {
        return None;
    }
    let node = entry.path().canonicalize().ok()?;
    if !node.starts_with(devices) || node.file_name()? != entry.file_name() || !node.is_dir() {
        return None;
    }
    Some(node)
}

fn read_brightness_at(class: &Path, devices: &Path) -> (Option<BrightnessData>, Availability) {
    let Ok(entries) = fs::read_dir(class) else {
        return (None, Availability::Unavailable);
    };
    let mut best: Option<(u8, u8)> = None;
    let mut ambiguous = false;
    let mut seen = false;
    let mut incomplete = false;
    for (i, entry) in entries.enumerate() {
        if i >= MAX_DEVICES {
            return (None, Availability::Unavailable);
        }
        seen = true;
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        let Some(node) = verified_node(&entry, devices) else {
            incomplete = true;
            continue;
        };
        let rank = match attr(&node, "type").as_deref() {
            Some("raw") => 3,
            Some("platform") => 2,
            Some("firmware") => 1,
            _ => {
                incomplete = true;
                continue;
            }
        };
        let Some(maximum) = attr(&node, "max_brightness")
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&n| n > 0)
        else {
            incomplete = true;
            continue;
        };
        // A driver's requested brightness is not an observed brightness.
        let Some(actual) = attr(&node, "actual_brightness")
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| *n <= maximum)
        else {
            incomplete = true;
            continue;
        };
        let maximum = u64::from(maximum);
        let percent = ((u64::from(actual) * 100 + maximum / 2) / maximum) as u8;
        match best {
            Some((old, _)) if old == rank => ambiguous = true,
            Some((old, _)) if old > rank => {}
            _ => {
                best = Some((rank, percent));
                ambiguous = false;
            }
        }
    }
    if incomplete || ambiguous {
        return (None, Availability::Unavailable);
    }
    match best {
        Some((_, percent)) => (Some(BrightnessData { percent }), Availability::Present),
        None if !seen => (None, Availability::Absent),
        _ => (None, Availability::Unavailable),
    }
}

pub(crate) fn read_brightness() -> (Option<BrightnessData>, Availability) {
    read_brightness_at(Path::new("/sys/class/backlight"), Path::new("/sys/devices"))
}

fn parse_battery_state(value: &str) -> Option<BatteryState> {
    match value {
        "Charging" => Some(BatteryState::Charging),
        "Discharging" => Some(BatteryState::Discharging),
        "Full" => Some(BatteryState::Full),
        "Not charging" => Some(BatteryState::NotCharging),
        "Unknown" => Some(BatteryState::Unknown),
        _ => None,
    }
}

fn parse_bool_digit(value: &str) -> Option<bool> {
    match value {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn read_battery_at(class: &Path, devices: &Path) -> (Option<BatteryData>, Availability) {
    let Ok(entries) = fs::read_dir(class) else {
        return (None, Availability::Unavailable);
    };
    let mut candidate: Option<((u8, std::ffi::OsString), BatteryData)> = None;
    let mut external = None;
    let mut external_unknown = false;
    let mut incomplete = false;
    for (i, entry) in entries.enumerate() {
        if i >= MAX_DEVICES {
            return (None, Availability::Unavailable);
        }
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        let Some(node) = verified_node(&entry, devices) else {
            incomplete = true;
            continue;
        };
        let Some(kind) = attr(&node, "type") else {
            incomplete = true;
            continue;
        };
        let scope = attr(&node, "scope");
        if scope.as_deref() == Some("Device") {
            continue;
        }
        if kind == "Battery" {
            let name = entry.file_name();
            let priority = if scope.as_deref() == Some("System") {
                0
            } else if name.to_str().is_some_and(|s| s.starts_with("BAT")) {
                1
            } else {
                continue;
            };
            if attr(&node, "present").as_deref() == Some("0") {
                continue;
            }
            let percent = attr(&node, "capacity")
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|&n| n <= 100);
            let state = attr(&node, "status").and_then(|s| parse_battery_state(&s));
            let key = (priority, name);
            // Multiple packs: choose deterministic primary system pack, not
            // an arbitrary unweighted average or a peripheral battery.
            if candidate
                .as_ref()
                .is_none_or(|(previous, _)| &key < previous)
            {
                candidate = Some((
                    key,
                    BatteryData {
                        percent,
                        state,
                        plugged: None,
                    },
                ));
            }
        } else if kind == "Mains" || (kind.starts_with("USB") && scope.as_deref() == Some("System"))
        {
            match attr(&node, "online").and_then(|s| parse_bool_digit(&s)) {
                Some(online) => external = Some(external.unwrap_or(false) || online),
                None => external_unknown = true,
            }
        }
    }
    if let Some((_, mut battery)) = candidate {
        battery.plugged = if battery.state == Some(BatteryState::Charging) || external == Some(true)
        {
            Some(true)
        } else if external_unknown {
            None
        } else {
            external
        };
        (Some(battery), Availability::Present)
    } else {
        (
            None,
            if incomplete {
                Availability::Unavailable
            } else {
                Availability::Absent
            },
        )
    }
}

fn bus_property(path: &str, interface: &str, property: &str) -> Option<String> {
    let mut args = BUS_FLAGS.to_vec();
    args.extend([
        "get-property",
        "org.freedesktop.UPower",
        path,
        interface,
        property,
    ]);
    text_command(BUSCTL, &args)
}

fn typed_bus(raw: &str, tag: &str) -> Option<String> {
    let mut parts = raw.split_ascii_whitespace();
    if parts.next()? != tag {
        return None;
    }
    let value = parts.next()?.to_owned();
    parts.next().is_none().then_some(value)
}

fn bus_bool(raw: &str) -> Option<bool> {
    match typed_bus(raw, "b")?.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn read_upower() -> (Option<BatteryData>, Availability) {
    const DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
    const IFACE: &str = "org.freedesktop.UPower.Device";
    let value = |property| bus_property(DEVICE, IFACE, property);
    // The standard DisplayDevice is a system aggregate; Type=2 is a battery,
    // unlike mouse/keyboard/headset/peripheral devices.
    let Some(kind) = value("Type")
        .and_then(|s| typed_bus(&s, "u"))
        .and_then(|s| s.parse::<u32>().ok())
    else {
        return (None, Availability::Unavailable);
    };
    if kind != 2 {
        return (
            None,
            if kind == 0 {
                Availability::Unavailable
            } else {
                Availability::Absent
            },
        );
    }
    match value("IsPresent").and_then(|s| bus_bool(&s)) {
        Some(true) => {}
        Some(false) => return (None, Availability::Absent),
        None => return (None, Availability::Unavailable),
    }
    let percent = value("Percentage")
        .and_then(|s| typed_bus(&s, "d"))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite() && (0. ..=100.).contains(n))
        .map(|n| n.round() as u8);
    let state = value("State")
        .and_then(|s| typed_bus(&s, "u"))
        .and_then(|s| match s.as_str() {
            "0" => Some(BatteryState::Unknown),
            "1" => Some(BatteryState::Charging),
            "2" => Some(BatteryState::Discharging),
            "3" => Some(BatteryState::Empty),
            "4" => Some(BatteryState::Full),
            "5" => Some(BatteryState::PendingCharge),
            "6" => Some(BatteryState::PendingDischarge),
            _ => None,
        });
    let plugged = bus_property(
        "/org/freedesktop/UPower",
        "org.freedesktop.UPower",
        "OnBattery",
    )
    .and_then(|s| bus_bool(&s))
    .map(|on_battery| !on_battery);
    (
        Some(BatteryData {
            percent,
            state,
            plugged,
        }),
        Availability::Present,
    )
}

pub(crate) fn read_battery() -> (Option<BatteryData>, Availability) {
    let sys = read_battery_at(
        Path::new("/sys/class/power_supply"),
        Path::new("/sys/devices"),
    );
    if sys.1 == Availability::Present {
        return sys;
    }
    let bus = read_upower();
    if bus.1 != Availability::Unavailable {
        return bus;
    }
    sys
}

fn parse_os_name(raw: &str) -> Option<String> {
    let mut pretty = None;
    let mut name = None;
    for line in raw.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "PRETTY_NAME" => pretty = unquote(value),
            "NAME" => name = unquote(value),
            _ => {}
        }
    }
    pretty.or(name)
}

fn os_name() -> Option<String> {
    [
        Path::new("/etc/os-release"),
        Path::new("/usr/lib/os-release"),
    ]
    .into_iter()
    .find_map(|path| {
        let real = path.canonicalize().ok()?;
        if !real.starts_with("/etc") && !real.starts_with("/usr/lib") {
            return None;
        }
        let raw = read_attr(&real, 8192).ok()?;
        parse_os_name(&raw)
    })
}

fn uname_fields() -> (Option<String>, Option<String>) {
    // SAFETY: uname writes a complete initialized utsname on success.
    // Read only release and machine; never inspect or retain nodename/domain.
    let mut info = std::mem::MaybeUninit::<libc::utsname>::uninit();
    if unsafe { libc::uname(info.as_mut_ptr()) } != 0 {
        return (None, None);
    }
    // SAFETY: successful uname initialized the struct and NUL-terminates fields.
    let info = unsafe { info.assume_init() };
    let clean = |value: &[libc::c_char]| {
        // Avoid unbounded C string access even if a kernel field is malformed.
        value.iter().position(|&ch| ch == 0)?;
        let s = unsafe { CStr::from_ptr(value.as_ptr()) }.to_str().ok()?;
        clean_text(s)
    };
    (clean(&info.release), clean(&info.machine))
}

fn model_part(raw: &str) -> Option<String> {
    let value = clean_text(raw)?;
    let low = value.to_ascii_lowercase();
    if matches!(
        low.as_str(),
        "to be filled by o.e.m."
            | "default string"
            | "system product name"
            | "not specified"
            | "unknown"
            | "none"
    ) {
        return None;
    }
    Some(value)
}

fn device_model() -> Option<String> {
    // This fixed DMI directory has public vendor/product-model properties;
    // serial, UUID, asset tags, board IDs and hostname are deliberately absent.
    let dmi = Path::new("/sys/devices/virtual/dmi/id");
    let product = attr(dmi, "product_name").and_then(|s| model_part(&s));
    let vendor = attr(dmi, "sys_vendor").and_then(|s| model_part(&s));
    match (vendor, product) {
        (Some(vendor), Some(product))
            if !product
                .to_ascii_lowercase()
                .starts_with(&vendor.to_ascii_lowercase()) =>
        {
            clean_text(&format!("{vendor} {product}"))
        }
        (_, Some(product)) => Some(product),
        // A vendor alone is not a device model.
        _ => None,
    }
}

pub(crate) fn read_about() -> AboutData {
    let (kernel, architecture) = uname_fields();
    AboutData {
        os_name: os_name(),
        kernel,
        architecture,
        device_model: device_model(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::symlink,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
        class: PathBuf,
        devices: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let root = loop {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "veyra-settings-hardware-{}-{n}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => break path,
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            };
            let class = root.join("class");
            let devices = root.join("devices");
            fs::create_dir(&class).unwrap();
            fs::create_dir(&devices).unwrap();
            Self {
                root,
                class,
                devices,
            }
        }
        fn put(&self, name: &str, key: &str, value: &str) {
            let node = self.devices.join(name);
            if !node.exists() {
                fs::create_dir(&node).unwrap();
                symlink(&node, self.class.join(name)).unwrap();
            }
            fs::write(node.join(key), value).unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn volume_getters_keep_actual_values_and_reject_malformed() {
        assert_eq!(
            parse_wpctl_node("id 47, type PipeWire:Interface:Node\n"),
            Some(47)
        );
        assert_eq!(
            parse_wpctl_node("id 47, type PipeWire:Interface:Device"),
            None
        );
        assert_eq!(parse_wpctl_volume("Volume: 0.42\n"), Some((42, false)));
        assert_eq!(
            parse_wpctl_volume("Volume: 1.25 [MUTED]"),
            Some((125, true))
        );
        for raw in [
            "Volume: NaN",
            "Volume: -1",
            "Volume: inf",
            "Volume: 1 junk",
            "Volume: 1 [MUTED] junk",
        ] {
            assert_eq!(parse_wpctl_volume(raw), None);
        }
        assert_eq!(
            parse_pulse_volume(
                "Volume: front-left: 65536 / 100% / 0.00 dB, front-right: 32768 / 50% / -18.00 dB\n balance 0.0"
            ),
            Some(75)
        );
        assert_eq!(parse_pulse_volume("Volume: unknown%"), None);
        assert_eq!(parse_pulse_mute("Mute: yes\n"), Some(true));
        assert_eq!(parse_pulse_mute("Mute: no"), Some(false));
    }

    #[test]
    fn descriptions_are_actual_default_and_never_serial_or_raw_id() {
        assert_eq!(
            parse_wpctl_name(
                "node.name = \"technical-123\"\n device.serial = \"private\"\n * node.description = \"USB Audio\""
            ),
            Some("USB Audio".into())
        );
        assert_eq!(
            parse_wpctl_name("node.name = \"technical-123\"\n device.serial = \"private\""),
            None
        );
        let raw = "Sink #1\n Name: unrelated\n Description: Other device\n Sink #2\n Name: actual-default\n Description: Current speakers\n";
        assert_eq!(
            parse_pulse_description(raw, "actual-default"),
            Some("Current speakers".into())
        );
        assert_eq!(parse_pulse_description(raw, "absent"), None);
        assert_eq!(
            clean_text("Audio\u{202e}\n test"),
            Some("Audio test".into())
        );
        assert_eq!(parse_default("name with injected newline\n"), None);
    }

    #[test]
    fn exact_allowlist_rejects_mutations_scans_and_untrusted_addresses() {
        assert!(allowed_command(
            WPCTL,
            &["get-volume", "@DEFAULT_AUDIO_SINK@"]
        ));
        assert!(!allowed_command(
            WPCTL,
            &["set-volume", "@DEFAULT_AUDIO_SINK@", "1"]
        ));
        assert!(!allowed_command(
            PACTL,
            &["set-sink-mute", "@DEFAULT_SINK@", "1"]
        ));
        assert!(!allowed_command(
            "wpctl",
            &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]
        ));
        let wifi = [
            "-w",
            "1",
            "-t",
            "-e",
            "yes",
            "-f",
            "IN-USE,SSID,SIGNAL",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ];
        assert!(allowed_command(NMCLI, &wifi));
        let mut scanning = wifi;
        scanning[11] = "yes";
        assert!(!allowed_command(NMCLI, &scanning));
        let mut args = BUS_FLAGS.to_vec();
        args.extend([
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            "s",
            "org.bluez",
        ]);
        assert!(allowed_command(BUSCTL, &args));
        args[5] = "--timeout=100s";
        assert!(!allowed_command(BUSCTL, &args));
    }

    #[test]
    fn history_allowlist_accepts_only_bounded_read_queries() {
        let mut args = BUS_FLAGS.to_vec();
        args.extend([
            "call",
            "org.freedesktop.UPower",
            "/org/freedesktop/UPower/devices/battery_BAT0",
            "org.freedesktop.UPower.Device",
            "GetHistory",
            "suu",
            "charge",
            "86400",
            "96",
        ]);
        assert!(allowed_command(BUSCTL, &args));
        args[14] = "0";
        assert!(!allowed_command(BUSCTL, &args));
        args[14] = "96";
        args[13] = "0";
        assert!(!allowed_command(BUSCTL, &args));
        args[13] = "86400";
        args[12] = "voltage";
        assert!(!allowed_command(BUSCTL, &args));
        args[12] = "charge";
        args[8] = "/org/freedesktop/UPower/devices/../bad";
        assert!(!allowed_command(BUSCTL, &args));
        args[8] = "/org/freedesktop/UPower/devices/battery_BAT0";
        args[10] = "EnableChargeThreshold";
        assert!(!allowed_command(BUSCTL, &args));
        assert!(!allowed_command(
            BUSCTL,
            &["--system", "call", "org.freedesktop.UPower"]
        ));
    }

    #[test]
    fn bounded_capture_no_services() {
        let mut cmd = Command::new("/usr/bin/printf");
        cmd.arg("abcdefgh");
        assert_eq!(capture(cmd, COMMAND_LIMIT, 8).unwrap(), b"abcdefgh");
        let mut cmd = Command::new("/usr/bin/printf");
        cmd.arg("abcdefgh");
        assert_eq!(
            capture(cmd, COMMAND_LIMIT, 7).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut cmd = Command::new("/usr/bin/sleep");
        cmd.arg("3");
        let before = Instant::now();
        assert_eq!(
            capture(cmd, Duration::from_millis(30), 16)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(before.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn actual_backlight_only_and_ambiguous_or_invalid_unavailable() {
        let f = Fixture::new();
        assert_eq!(
            read_brightness_at(&f.class, &f.devices),
            (None, Availability::Absent)
        );
        f.put("panel", "type", "raw");
        f.put("panel", "max_brightness", "200");
        f.put("panel", "brightness", "90");
        assert_eq!(
            read_brightness_at(&f.class, &f.devices),
            (None, Availability::Unavailable)
        );
        f.put("panel", "actual_brightness", "101");
        assert_eq!(
            read_brightness_at(&f.class, &f.devices),
            (Some(BrightnessData { percent: 51 }), Availability::Present)
        );
        f.put("other", "type", "raw");
        f.put("other", "max_brightness", "100");
        f.put("other", "actual_brightness", "1");
        assert_eq!(
            read_brightness_at(&f.class, &f.devices),
            (None, Availability::Unavailable)
        );
    }

    #[test]
    fn power_ignores_peripherals_reports_unknown_without_inventing_percentage() {
        let f = Fixture::new();
        f.put("mouse", "type", "Battery");
        f.put("mouse", "scope", "Device");
        f.put("mouse", "capacity", "1");
        assert_eq!(
            read_battery_at(&f.class, &f.devices),
            (None, Availability::Absent)
        );
        f.put("BAT1", "type", "Battery");
        f.put("BAT1", "capacity", "57");
        f.put("BAT1", "status", "Discharging");
        f.put("AC", "type", "Mains");
        f.put("AC", "online", "0");
        assert_eq!(
            read_battery_at(&f.class, &f.devices),
            (
                Some(BatteryData {
                    percent: Some(57),
                    state: Some(BatteryState::Discharging),
                    plugged: Some(false)
                }),
                Availability::Present
            )
        );
        f.put("BAT1", "capacity", "101");
        f.put("BAT1", "status", "Charging");
        assert_eq!(
            read_battery_at(&f.class, &f.devices),
            (
                Some(BatteryData {
                    percent: None,
                    state: Some(BatteryState::Charging),
                    plugged: Some(true)
                }),
                Availability::Present
            )
        );
        f.put("BAT1", "present", "0");
        assert_eq!(
            read_battery_at(&f.class, &f.devices),
            (None, Availability::Absent)
        );
    }

    #[test]
    fn os_info_parsing_is_literal_and_disregards_placeholders() {
        assert_eq!(
            parse_os_name("NAME=Arch\nPRETTY_NAME=\"Arch Linux\"\nID=arch"),
            Some("Arch Linux".into())
        );
        assert_eq!(
            parse_os_name("NAME=\"literal $(not executed)\""),
            Some("literal $(not executed)".into())
        );
        assert_eq!(parse_os_name("NAME=\"unterminated"), None);
        assert_eq!(model_part("To Be Filled By O.E.M."), None);
        assert_eq!(typed_bus("d 57.3", "d"), Some("57.3".into()));
        assert_eq!(bus_bool("b false"), Some(false));
    }

    #[test]
    #[ignore = "read-only local hardware probe; reports availability only"]
    fn real_read_only_probe() {
        let (brightness, brightness_availability) = read_brightness();
        let (battery, battery_availability) = read_battery();
        let snapshot = HardwareData {
            audio: read_audio(),
            brightness,
            brightness_availability,
            battery,
            battery_availability,
            about: read_about(),
        };
        let validity = |endpoint: Option<&AudioEndpoint>| {
            endpoint.map(|ep| {
                (
                    ep.name.is_some(),
                    ep.volume_percent.is_some(),
                    ep.muted.is_some(),
                )
            })
        };
        println!(
            "hardware audio_out={:?}/{:?} audio_in={:?}/{:?} brightness={:?}/{} battery={:?}/{} os={} kernel={} arch={} model={}",
            snapshot.audio.output_availability,
            validity(snapshot.audio.output.as_ref()),
            snapshot.audio.input_availability,
            validity(snapshot.audio.input.as_ref()),
            snapshot.brightness_availability,
            snapshot.brightness.is_some(),
            snapshot.battery_availability,
            snapshot.battery.is_some(),
            snapshot.about.os_name.is_some(),
            snapshot.about.kernel.is_some(),
            snapshot.about.architecture.is_some(),
            snapshot.about.device_model.is_some()
        );
    }
}
