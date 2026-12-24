//! WirePlumber audio endpoints, bounded and worker-only.
//!
//! The public Settings snapshot contains labels and ID/serial keys; a command
//! never trusts that public key alone. Preserve the private exact node name,
//! media class and owner-owned PipeWire socket generation that were verified
//! when the snapshot was presented. Requery the catalog and exact token
//! immediately before a numeric-ID setter, then verify the actual readback.
//! wpctl operations use separate processes, not an atomic compare-and-set;
//! a graph change racing the tiny interval between calls cannot be made
//! atomic by this CLI. Reject detected stale/reused IDs; never retarget a
//! default alias in a setter or attempt a compensating mutation.
use crate::service_command;
use std::{
    collections::BTreeSet,
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    thread,
    time::{Duration, Instant},
};
use veyra_ui::system_control_ipc::{
    Action, AudioState, Device, DeviceKey, Endpoint, Kind, MAX_DEVICES,
};

const WPCTL: &str = "/usr/bin/wpctl";
const MAX_NODES: usize = MAX_DEVICES;
const MAX_LABEL_BYTES: usize = 128;
const READ_BUDGET: Duration = Duration::from_millis(2_500);
const APPLY_BUDGET: Duration = Duration::from_millis(5_500);
const VERIFY_RESERVE: Duration = Duration::from_millis(3_000);
const STEP_BUDGET: Duration = Duration::from_millis(900);
const STEP_CALL_LIMIT: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Output,
    Input,
}

impl Direction {
    fn listing(self) -> &'static str {
        match self {
            Self::Output => "sinks",
            Self::Input => "sources",
        }
    }

    fn list_class(self) -> &'static str {
        match self {
            Self::Output => "audio/sink",
            Self::Input => "audio/source",
        }
    }

    fn media_class(self) -> &'static str {
        match self {
            Self::Output => "Audio/Sink",
            Self::Input => "Audio/Source",
        }
    }

    fn default_alias(self) -> &'static str {
        match self {
            Self::Output => "@DEFAULT_AUDIO_SINK@",
            Self::Input => "@DEFAULT_AUDIO_SOURCE@",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SocketStamp {
    dev: u64,
    ino: u64,
    ctime: i64,
    ctime_nsec: i64,
}

fn current_socket() -> Option<SocketStamp> {
    // SAFETY: gets the current effective uid; no pointer access.
    let uid = unsafe { libc::geteuid() };
    let path = format!("/run/user/{uid}");
    let dir = fs::symlink_metadata(&path).ok()?;
    if !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o022 != 0 {
        return None;
    }
    // Matches the runner's cleared environment and local PipeWire default;
    // never follow a symlink to another user's or a remote service.
    let socket = fs::symlink_metadata(format!("{path}/pipewire-0")).ok()?;
    if !socket.file_type().is_socket() || socket.uid() != uid {
        return None;
    }
    Some(SocketStamp {
        dev: socket.dev(),
        ino: socket.ino(),
        ctime: socket.ctime(),
        ctime_nsec: socket.ctime_nsec(),
    })
}

// Intentionally no Debug for private token data: technical node names
// can contain Bluetooth addresses, machine or device identifiers.
#[derive(Clone, PartialEq, Eq)]
struct Token {
    key: DeviceKey,
    direction: Direction,
    node_name: String,
}

#[derive(Clone, PartialEq, Eq)]
struct Verified {
    token: Token,
    label: Option<String>,
}

struct Inspected {
    token: Token,
    label: Option<String>,
}

struct Listed {
    id: u32,
    label: Option<String>,
    is_default: bool,
}

#[derive(Default)]
struct DirectionReading {
    devices: Option<Vec<Device>>,
    endpoint: Option<Endpoint>,
    authority: Vec<Verified>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Reading {
    pub state: AudioState,
    socket: Option<SocketStamp>,
    outputs: Vec<Verified>,
    inputs: Vec<Verified>,
}

impl Reading {
    fn catalog(&self, direction: Direction) -> &[Verified] {
        match direction {
            Direction::Output => &self.outputs,
            Direction::Input => &self.inputs,
        }
    }

    fn public_devices(&self, direction: Direction) -> Option<&[Device]> {
        match direction {
            Direction::Output => self.state.outputs.as_deref(),
            Direction::Input => self.state.inputs.as_deref(),
        }
    }

    fn endpoint(&self, direction: Direction) -> Option<&Endpoint> {
        match direction {
            Direction::Output => self.state.output.as_ref(),
            Direction::Input => self.state.input.as_ref(),
        }
    }

    /// Compare only exact private target and local daemon generation, not
    /// displayed volume, labels or unrelated catalog entries.
    pub(crate) fn same_endpoint_identity(&self, other: &Self, kind: Kind) -> bool {
        let action = match kind {
            Kind::OutputVolume => Action::OutputVolume(0),
            Kind::InputVolume => Action::InputVolume(0),
            _ => return false,
        };
        if self.socket.is_none() || self.socket != other.socket {
            return false;
        }
        match (target(action, self), target(action, other)) {
            (Some((_, a, _)), Some((_, b, _))) => a == b,
            _ => false,
        }
    }
}

fn get(run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>, args: &[&str]) -> Option<String> {
    run(WPCTL, args).ok()
}

fn bounded_command(
    start: Instant,
    budget: Duration,
    exe: &str,
    args: &[&str],
) -> io::Result<String> {
    let remaining = budget.saturating_sub(start.elapsed());
    // Keep room for a readback rather than start a mutation at the end of
    // an already exhausted worker round. The runner's individual deadline
    // independently bounds the actual process.
    if remaining.is_zero()
        || (args.first().is_some_and(|arg| arg.starts_with("set-")) && remaining < VERIFY_RESERVE)
    {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "audio request budget expired",
        ));
    }
    service_command::run(exe, args)
}

pub(crate) fn read() -> Reading {
    let started = Instant::now();
    read_with(
        |exe, args| bounded_command(started, READ_BUDGET, exe, args),
        current_socket,
    )
}

fn read_with(
    mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
    mut socket: impl FnMut() -> Option<SocketStamp>,
) -> Reading {
    let Some(stamp) = socket() else {
        return Reading::default();
    };
    let output = read_direction(Direction::Output, &mut run);
    let input = read_direction(Direction::Input, &mut run);
    // A restarted daemon can reuse an object ID and serial. Session
    // generation must survive this entire catalog observation.
    if socket() != Some(stamp) {
        return Reading::default();
    }
    Reading {
        state: AudioState {
            output: output.endpoint,
            input: input.endpoint,
            outputs: output.devices,
            inputs: input.devices,
            brightness: None,
        },
        socket: Some(stamp),
        outputs: output.authority,
        inputs: input.authority,
    }
}

fn positive_id(text: &str) -> Option<u32> {
    if text.is_empty()
        || text.len() > 10
        || text.starts_with('0')
        || !text.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    text.parse().ok().filter(|id| *id > 0)
}

fn serial(text: &str) -> Option<u64> {
    if text.is_empty()
        || text.len() > 20
        || text.starts_with('0')
        || !text.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    text.parse().ok().filter(|id| *id > 0)
}

fn clean_label(raw: &str) -> Option<String> {
    if has_mac(raw) {
        return None;
    }
    let mut text = String::new();
    for ch in raw.chars().filter(|ch| {
        !ch.is_control()
            && !matches!(*ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        if text.len() + ch.len_utf8() > MAX_LABEL_BYTES {
            break;
        }
        text.push(ch);
    }
    let value = text.trim();
    if value.is_empty() || has_mac(value) {
        None
    } else {
        Some(value.to_owned())
    }
}

fn has_mac(s: &str) -> bool {
    let text = s.trim().as_bytes();
    (text.len() == 12 && text.iter().all(u8::is_ascii_hexdigit))
        || text.windows(17).any(|w| {
            let separator = w[2];
            matches!(separator, b':' | b'-' | b'_')
                && w.iter().copied().enumerate().all(|(i, b)| {
                    if i % 3 == 2 {
                        b == separator
                    } else {
                        b.is_ascii_hexdigit()
                    }
                })
        })
}

fn quoted(raw: &str) -> Option<String> {
    let mut chars = raw.trim().strip_prefix('"')?.chars();
    let mut value = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return chars.all(char::is_whitespace).then_some(value),
            '\\' => match chars.next()? {
                literal @ ('"' | '\\') => value.push(literal),
                'n' => value.push('\n'),
                'r' => value.push('\r'),
                't' => value.push('\t'),
                _ => return None,
            },
            ch => value.push(ch),
        }
        if value.len() > 1024 {
            return None;
        }
    }
    None
}

fn parse_inspect(raw: &str, direction: Direction) -> Option<Inspected> {
    let mut lines = raw.lines().filter(|line| !line.trim().is_empty());
    let (id, kind) = lines.next()?.trim().strip_prefix("id ")?.split_once(',')?;
    let id = positive_id(id)?;
    if kind.trim() != "type PipeWire:Interface:Node" {
        return None;
    }
    let (mut class, mut serial_value, mut node) = (None, None, None);
    let (mut description, mut nick, mut device_description) = (None, None, None);
    for (index, line) in lines.enumerate() {
        if index >= 256 {
            return None;
        }
        let line = line.trim().trim_start_matches('*').trim();
        let Some((property, raw)) = line.split_once('=') else {
            continue;
        };
        let target = match property.trim() {
            "media.class" => &mut class,
            "object.serial" => &mut serial_value,
            "node.name" => &mut node,
            "node.description" => &mut description,
            "node.nick" => &mut nick,
            "device.description" => &mut device_description,
            _ => continue,
        };
        if target.is_some() {
            // Duplicate identity properties are not a reliable token.
            return None;
        }
        if let Some(value) = quoted(raw) {
            *target = Some(value);
        } else if matches!(
            property.trim(),
            "media.class" | "object.serial" | "node.name"
        ) {
            return None;
        }
    }
    if class.as_deref()? != direction.media_class() {
        return None;
    }
    let serial = serial(serial_value.as_deref()?)?;
    let node_name = node?;
    if node_name.trim().is_empty()
        || node_name.len() > 512
        || node_name.chars().any(char::is_control)
    {
        return None;
    }
    let label = [description, nick, device_description]
        .into_iter()
        .flatten()
        .find_map(|name| clean_label(&name));
    Some(Inspected {
        token: Token {
            key: DeviceKey { id, serial },
            direction,
            node_name,
        },
        label,
    })
}

fn parse_list(raw: &str, direction: Direction) -> Option<Vec<Listed>> {
    let mut list = Vec::new();
    let mut seen = BTreeSet::new();
    let mut had_default = false;
    for row in raw.lines() {
        if row.trim().is_empty() {
            continue;
        }
        // One machine-readable record per installed wpctl list command.
        // Tabs or newlines in an untrusted description cannot turn into
        // an extra candidate or a setter target.
        let mut fields = row.split('\t');
        let id = positive_id(fields.next()?)?;
        let label = clean_label(fields.next()?);
        if fields.next()? != direction.list_class() {
            return None;
        }
        let is_default = match fields.next()? {
            "*" => true,
            " " | "" => false,
            _ => return None,
        };
        if fields.next().is_some()
            || !seen.insert(id)
            || list.len() >= MAX_NODES
            || (is_default && had_default)
        {
            return None;
        }
        had_default |= is_default;
        list.push(Listed {
            id,
            label,
            is_default,
        });
    }
    Some(list)
}

pub(crate) fn parse_volume(line: &str) -> Option<(u16, bool)> {
    let mut parts = line.split_ascii_whitespace();
    if parts.next()? != "Volume:" {
        return None;
    }
    let ratio = parts.next()?.parse::<f64>().ok()?;
    if !ratio.is_finite() || ratio < 0. || ratio * 100. > 1000. {
        return None;
    }
    let muted = match parts.next() {
        None => false,
        Some("[MUTED]") if parts.next().is_none() => true,
        _ => return None,
    };
    Some(((ratio * 100.).round() as u16, muted))
}

fn inspect(
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
    direction: Direction,
    target: &str,
) -> Option<Inspected> {
    parse_inspect(&get(run, &["inspect", target])?, direction)
}

fn list(
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
    direction: Direction,
) -> Option<Vec<Listed>> {
    let raw = get(run, &["list", "audio", direction.listing()])?;
    parse_list(&raw, direction)
}

fn read_direction(
    direction: Direction,
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
) -> DirectionReading {
    let Some(rows) = list(run, direction) else {
        return DirectionReading::default();
    };
    let marked = rows.iter().find(|row| row.is_default).map(|row| row.id);
    let mut catalog = Vec::<Verified>::new();
    let mut keys = BTreeSet::new();
    for row in rows {
        let id = row.id.to_string();
        let Some(node) = inspect(run, direction, &id) else {
            return DirectionReading::default();
        };
        if node.token.key.id != row.id || !keys.insert(node.token.key.serial) {
            return DirectionReading::default();
        }
        catalog.push(Verified {
            token: node.token,
            label: node.label.or(row.label),
        });
    }
    // An unnamed/MAC-only endpoint is real but cannot be offered as a
    // meaningful selectable row. Do not pretend a complete list; still
    // allow a genuinely verified current endpoint to report its volume.
    let devices = catalog
        .iter()
        .map(|node| {
            Some(Device {
                key: node.token.key,
                label: node.label.as_ref()?.clone(),
            })
        })
        .collect::<Option<Vec<_>>>();
    let endpoint = if catalog.is_empty() {
        None
    } else {
        read_default(direction, &catalog, marked, run)
    };
    DirectionReading {
        devices,
        endpoint,
        authority: catalog,
    }
}

fn read_default(
    direction: Direction,
    catalog: &[Verified],
    marked: Option<u32>,
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
) -> Option<Endpoint> {
    let default = inspect(run, direction, direction.default_alias())?.token;
    if marked.is_some_and(|id| id != default.key.id) {
        return None; // a default switch raced the list
    }
    let node = catalog.iter().find(|node| node.token == default)?;
    let id = node.token.key.id.to_string();
    let volume = get(run, &["get-volume", &id])
        .as_deref()
        .and_then(parse_volume);
    let confirmed = inspect(run, direction, direction.default_alias())?.token;
    if confirmed != node.token {
        return None;
    }
    Some(Endpoint {
        key: Some(node.token.key),
        name: node.label.clone(),
        volume_percent: volume.map(|v| v.0),
        muted: volume.map(|v| v.1),
    })
}

#[derive(Clone, Copy)]
enum Operation {
    Volume(u8),
    Mute(bool),
    Default,
}

fn target(action: Action, presented: &Reading) -> Option<(Direction, &Token, Operation)> {
    let (direction, operation, explicit_key) = match action {
        Action::OutputVolume(value) if value <= 100 => {
            (Direction::Output, Operation::Volume(value), None)
        }
        Action::InputVolume(value) if value <= 100 => {
            (Direction::Input, Operation::Volume(value), None)
        }
        Action::OutputMute(value) => (Direction::Output, Operation::Mute(value), None),
        Action::InputMute(value) => (Direction::Input, Operation::Mute(value), None),
        Action::OutputDevice(key) => (Direction::Output, Operation::Default, Some(key)),
        Action::InputDevice(key) => (Direction::Input, Operation::Default, Some(key)),
        _ => return None,
    };
    let key = if let Some(key) = explicit_key {
        // The exact selected row must be present, not merely an ID guessed
        // by a client or an older revision.
        presented
            .public_devices(direction)?
            .iter()
            .find(|device| device.key == key)?
            .key
    } else {
        let endpoint = presented.endpoint(direction)?;
        // The UI must have had an actual volume/mute reading when offering
        // these controls, not a synthetic default.
        endpoint.volume_percent?;
        endpoint.muted?;
        endpoint.key?
    };
    let token = &presented
        .catalog(direction)
        .iter()
        .find(|node| node.token.key == key)?
        .token;
    Some((direction, token, operation))
}

fn same_socket(mut socket: impl FnMut() -> Option<SocketStamp>, stamp: SocketStamp) -> bool {
    socket() == Some(stamp)
}

fn same_node(
    run: &mut impl FnMut(&str, &[&str]) -> io::Result<String>,
    direction: Direction,
    target: &str,
    wanted: &Token,
) -> bool {
    inspect(run, direction, target).is_some_and(|node| node.token == *wanted)
}

/// One user-authorized continuous level step. Reuse the exact private
/// catalog from the presented gesture, but verify current alias/node and
/// socket before and after each numeric setter. No catalog enumeration per
/// motion, no cached level assumed, and no default changes. Explicit output
/// gestures reproduce verified macOS 27.3 zero mute / zero-away unmute only;
/// microphone and manual nonzero-mute changes remain independent.
pub(crate) fn apply_drag(
    action: Action,
    presented: &Reading,
    alive: &dyn Fn() -> bool,
) -> Option<Reading> {
    let deadline = Instant::now() + STEP_BUDGET;
    drag_with(
        action,
        presented,
        |exe, args| {
            service_command::run_bounded(
                exe,
                args,
                STEP_CALL_LIMIT.min(deadline.saturating_duration_since(Instant::now())),
            )
        },
        current_socket,
        &|| alive() && Instant::now() < deadline,
    )
}
fn drag_with(
    action: Action,
    presented: &Reading,
    mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
    mut socket: impl FnMut() -> Option<SocketStamp>,
    alive: &dyn Fn() -> bool,
) -> Option<Reading> {
    let stamp = presented.socket?;
    let (direction, wanted, Operation::Volume(percent)) = target(action, presented)? else {
        return None;
    };
    if !alive() || !same_socket(&mut socket, stamp) {
        return None;
    }
    let id = wanted.key.id.to_string();
    let alias = direction.default_alias();
    // The initial getter is read-only on the exact previously verified
    // numeric ID. Verify the current default's complete token *after* it
    // to detect a reused ID rather than trust the getter alone.
    let before = get(&mut run, &["get-volume", &id])
        .as_deref()
        .and_then(parse_volume)?;
    if !same_node(&mut run, direction, alias, wanted)
        || !same_socket(&mut socket, stamp)
        || !alive()
    {
        return None;
    }
    // Actual released 27.3 pointer evidence shows speaker zero auto-mute,
    // and movement away from the displayed, confirmed zero auto-unmute.
    // Manual nonzero mute followed by another positive pointer position was
    // not established by that evidence; preserve that bit conservatively.
    let expected_mute = match direction {
        Direction::Output if percent == 0 => true,
        Direction::Output
            if before.0 == 0 && presented.endpoint(direction)?.volume_percent == Some(0) =>
        {
            false
        }
        _ => before.1,
    };
    let expected = (u16::from(percent), expected_mute);
    if before.0 != expected.0 {
        let value = format!("{percent}%");
        get(&mut run, &["set-volume", "--limit", "1.0", &id, &value])?;
    }
    if !same_socket(&mut socket, stamp) || !alive() {
        return None;
    }
    let mut actual = get(&mut run, &["get-volume", &id])
        .as_deref()
        .and_then(parse_volume)?;
    if !same_node(&mut run, direction, alias, wanted)
        || !same_socket(&mut socket, stamp)
        || !alive()
        || actual.0 != expected.0
    {
        return None;
    }
    if actual.1 != expected.1 {
        // Only intentional output zero/away transitions can write mute.
        // Exact volume has already been confirmed and target revalidated.
        // A failed/hidden volume write, cancellation, or unexpected coupled
        // change in the independent case cannot authorize an unmute.
        if direction != Direction::Output || before.1 == expected.1 || !alive() {
            return None;
        }
        get(
            &mut run,
            &["set-mute", &id, if expected.1 { "1" } else { "0" }],
        )?;
        if !same_socket(&mut socket, stamp) || !alive() {
            return None;
        }
        actual = get(&mut run, &["get-volume", &id])
            .as_deref()
            .and_then(parse_volume)?;
        if !same_node(&mut run, direction, alias, wanted)
            || !same_socket(&mut socket, stamp)
            || !alive()
        {
            return None;
        }
    }
    if actual != expected {
        return None;
    }
    let mut updated = presented.clone();
    let endpoint = match direction {
        Direction::Output => updated.state.output.as_mut()?,
        Direction::Input => updated.state.input.as_mut()?,
    };
    endpoint.volume_percent = Some(actual.0);
    endpoint.muted = Some(actual.1);
    Some(updated)
}

pub(crate) fn apply(action: Action, presented: &Reading) -> bool {
    let started = Instant::now();
    apply_with(
        action,
        presented,
        |exe, args| bounded_command(started, APPLY_BUDGET, exe, args),
        current_socket,
        || thread::sleep(Duration::from_millis(25)),
    )
}

fn apply_with(
    action: Action,
    presented: &Reading,
    mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
    mut socket: impl FnMut() -> Option<SocketStamp>,
    mut pause: impl FnMut(),
) -> bool {
    let Some(stamp) = presented.socket else {
        return false;
    };
    let Some((direction, wanted, operation)) = target(action, presented) else {
        return false;
    };
    if !same_socket(&mut socket, stamp) {
        return false;
    }
    let Some(rows) = list(&mut run, direction) else {
        return false;
    };
    if !rows.iter().any(|row| row.id == wanted.key.id) {
        return false;
    }
    let id = wanted.key.id.to_string();
    if !same_node(&mut run, direction, &id, wanted) {
        return false;
    }

    match operation {
        Operation::Default => {
            // A redundant selection is benign but still requires exact
            // live confirmation, rather than just trusting the snapshot.
            if same_node(&mut run, direction, direction.default_alias(), wanted)
                && same_socket(&mut socket, stamp)
            {
                return true;
            }
            if !same_node(&mut run, direction, &id, wanted)
                || !same_socket(&mut socket, stamp)
                || get(&mut run, &["set-default", &id]).is_none()
            {
                return false;
            }
            // Some policy versions update the default metadata shortly
            // after the command returns. Observe it, but never retry a write.
            for attempt in 0..3 {
                if !same_socket(&mut socket, stamp) {
                    return false;
                }
                if same_node(&mut run, direction, direction.default_alias(), wanted)
                    && same_socket(&mut socket, stamp)
                {
                    return true;
                }
                if attempt < 2 {
                    pause();
                }
            }
            false
        }
        Operation::Volume(_) | Operation::Mute(_) => {
            let alias = direction.default_alias();
            if !same_node(&mut run, direction, alias, wanted) {
                return false;
            }
            let Some(before) = get(&mut run, &["get-volume", &id])
                .as_deref()
                .and_then(parse_volume)
            else {
                return false;
            };
            // This last inspect of the actual default verifies ID, serial,
            // media class and node name after the initial numeric getter.
            if !same_node(&mut run, direction, alias, wanted) || !same_socket(&mut socket, stamp) {
                return false;
            }
            let (expected_volume, expected_mute, command) = match operation {
                Operation::Volume(percent) => {
                    let value = format!("{percent}%");
                    let result = if before.0 == u16::from(percent) {
                        Some(String::new())
                    } else {
                        get(&mut run, &["set-volume", "--limit", "1.0", &id, &value])
                    };
                    (u16::from(percent), before.1, result)
                }
                Operation::Mute(value) => {
                    let result = if before.1 == value {
                        Some(String::new())
                    } else {
                        get(&mut run, &["set-mute", &id, if value { "1" } else { "0" }])
                    };
                    (before.0, value, result)
                }
                Operation::Default => unreachable!(),
            };
            if command.is_none() || !same_socket(&mut socket, stamp) {
                return false;
            }
            if !same_node(&mut run, direction, alias, wanted) {
                return false;
            }
            let actual = get(&mut run, &["get-volume", &id])
                .as_deref()
                .and_then(parse_volume);
            // No implicit unmute, no implicit volume change on mute, no
            // optimistic confirmation if a device was replaced mid-query.
            same_node(&mut run, direction, alias, wanted)
                && same_socket(&mut socket, stamp)
                && actual == Some((expected_volume, expected_mute))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(value: u64) -> SocketStamp {
        SocketStamp {
            dev: 7,
            ino: value,
            ctime: 11,
            ctime_nsec: 22,
        }
    }

    #[derive(Clone)]
    struct Node {
        id: u32,
        serial: u64,
        direction: Direction,
        name: String,
        label: String,
        volume: u16,
        muted: bool,
    }

    impl Node {
        fn new(id: u32, direction: Direction, volume: u16, muted: bool) -> Self {
            Self {
                id,
                serial: 10_000 + u64::from(id),
                direction,
                name: format!("fixture.{id}"),
                label: format!("Fixture device {id}"),
                volume,
                muted,
            }
        }

        fn inspect(&self) -> String {
            format!(
                "id {}, type PipeWire:Interface:Node\n    * media.class = \"{}\"\n    * node.name = \"{}\"\n    * node.description = \"{}\"\n    * object.serial = \"{}\"\n",
                self.id,
                self.direction.media_class(),
                self.name,
                self.label,
                self.serial,
            )
        }

        fn key(&self) -> DeviceKey {
            DeviceKey {
                id: self.id,
                serial: self.serial,
            }
        }
    }

    struct Graph {
        nodes: Vec<Node>,
        output: u32,
        input: u32,
        writes: Vec<Vec<String>>,
        // Emulate a setter reported successful without actually applying,
        // an unrequested coupled change, or a graph race during verification.
        ignore_write: bool,
        unexpected_unmute: bool,
        reuse_after_get: bool,
        reject_next_readback: bool,
    }

    impl Default for Graph {
        fn default() -> Self {
            Self {
                nodes: vec![
                    Node::new(10, Direction::Output, 42, true),
                    Node::new(11, Direction::Output, 65, false),
                    Node::new(20, Direction::Input, 27, false),
                    Node::new(21, Direction::Input, 52, true),
                ],
                output: 10,
                input: 20,
                writes: Vec::new(),
                ignore_write: false,
                unexpected_unmute: false,
                reuse_after_get: false,
                reject_next_readback: false,
            }
        }
    }

    impl Graph {
        fn node(&self, id: u32) -> &Node {
            self.nodes.iter().find(|node| node.id == id).unwrap()
        }

        fn node_mut(&mut self, id: u32) -> &mut Node {
            self.nodes.iter_mut().find(|node| node.id == id).unwrap()
        }

        fn default_id(&self, direction: Direction) -> u32 {
            match direction {
                Direction::Output => self.output,
                Direction::Input => self.input,
            }
        }

        fn resolve(&self, target: &str) -> Option<u32> {
            match target {
                "@DEFAULT_AUDIO_SINK@" => Some(self.output),
                "@DEFAULT_AUDIO_SOURCE@" => Some(self.input),
                id => positive_id(id),
            }
        }

        fn run(&mut self, exe: &str, args: &[&str]) -> io::Result<String> {
            assert_eq!(exe, WPCTL);
            if self.reject_next_readback
                && !self.writes.is_empty()
                && args.first() == Some(&"inspect")
            {
                return Err(io::Error::other("fixture device removed"));
            }
            match args {
                ["list", "audio", kind @ ("sinks" | "sources")] => {
                    let direction = if *kind == "sinks" {
                        Direction::Output
                    } else {
                        Direction::Input
                    };
                    let default = self.default_id(direction);
                    Ok(self
                        .nodes
                        .iter()
                        .filter(|n| n.direction == direction)
                        .map(|n| {
                            format!(
                                "{}\t{}\t{}\t{}\n",
                                n.id,
                                n.label,
                                direction.list_class(),
                                if n.id == default { "*" } else { " " }
                            )
                        })
                        .collect())
                }
                ["inspect", target] => {
                    let id = self
                        .resolve(target)
                        .ok_or_else(|| io::Error::other("bad fixture target"))?;
                    self.nodes
                        .iter()
                        .find(|node| node.id == id)
                        .map(Node::inspect)
                        .ok_or_else(|| io::Error::other("fixture device removed"))
                }
                ["get-volume", target] => {
                    let id =
                        positive_id(target).expect("real backend should read exact numeric node");
                    let node = self.node(id);
                    let line = format!(
                        "Volume: {:.2}{}\n",
                        f64::from(node.volume) / 100.,
                        if node.muted { " [MUTED]" } else { "" }
                    );
                    if self.reuse_after_get {
                        self.node_mut(id).serial += 1;
                        self.reuse_after_get = false;
                    }
                    Ok(line)
                }
                ["set-volume", "--limit", "1.0", target, percent] => {
                    let id = positive_id(target).expect("never set through changing alias");
                    let value = percent.strip_suffix('%').unwrap().parse::<u8>().unwrap();
                    assert!(value <= 100);
                    self.writes
                        .push(args.iter().map(|s| s.to_string()).collect());
                    if !self.ignore_write {
                        let unmute = self.unexpected_unmute;
                        let node = self.node_mut(id);
                        node.volume = u16::from(value);
                        if unmute {
                            node.muted = false;
                        }
                    }
                    Ok(String::new())
                }
                ["set-mute", target, value @ ("0" | "1")] => {
                    let id = positive_id(target).expect("never set through changing alias");
                    self.writes
                        .push(args.iter().map(|s| s.to_string()).collect());
                    if !self.ignore_write {
                        self.node_mut(id).muted = *value == "1";
                    }
                    Ok(String::new())
                }
                ["set-default", target] => {
                    let id = positive_id(target).expect("default setter must target verified node");
                    self.writes
                        .push(args.iter().map(|s| s.to_string()).collect());
                    if !self.ignore_write {
                        match self.node(id).direction {
                            Direction::Output => self.output = id,
                            Direction::Input => self.input = id,
                        }
                    }
                    Ok(String::new())
                }
                _ => panic!("unexpected audio command shape"),
            }
        }

        fn read(&mut self, stamp: SocketStamp) -> Reading {
            read_with(|exe, args| self.run(exe, args), || Some(stamp))
        }

        fn apply(&mut self, action: Action, presented: &Reading, stamp: SocketStamp) -> bool {
            apply_with(
                action,
                presented,
                |exe, args| self.run(exe, args),
                || Some(stamp),
                || {},
            )
        }
    }

    #[test]
    fn parse_exact_catalog_classes_and_verified_identity() {
        let output = Direction::Output;
        let node = Node::new(54, output, 167, true);
        let inspect = parse_inspect(&node.inspect(), output).unwrap();
        assert_eq!(inspect.token.key, node.key());
        assert_eq!(inspect.token.node_name, node.name);
        assert_eq!(inspect.label, Some(node.label.clone()));
        assert!(parse_inspect(&node.inspect(), Direction::Input).is_none());
        for invalid in [
            node.inspect()
                .replace("PipeWire:Interface:Node", "PipeWire:Interface:Device"),
            node.inspect().replace("Audio/Sink", "Stream/Output/Audio"),
            node.inspect().replace("10054", "0"),
            node.inspect().replace("node.name", "not-node-name"),
            format!("{}\n  object.serial = \"10054\"\n", node.inspect()),
        ] {
            assert!(parse_inspect(&invalid, output).is_none());
        }
        let list = parse_list(
            "54\tUSB sound\taudio/sink\t*\n55\tSpeakers\taudio/sink\t \n",
            output,
        )
        .unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].is_default);
        assert_eq!(list[1].id, 55);
        assert!(parse_list("54\tone\taudio/source\t*\n", output).is_none());
        assert!(parse_list("54\tone\taudio/sink\t*\n54\ttwo\taudio/sink\t \n", output).is_none());
        assert!(parse_list("054\tone\taudio/sink\t \n", output).is_none());
        assert!(parse_list("54\tone\taudio/sink\t*\n55\ttwo\taudio/sink\t*\n", output).is_none());
        assert!(parse_list("54\tbad\tfield\taudio/sink\t \n", output).is_none());
        let rows = (1..=MAX_NODES + 1)
            .map(|id| format!("{id}\tDevice {id}\taudio/sink\t \n"))
            .collect::<String>();
        assert!(parse_list(&rows, output).is_none());
        assert_eq!(parse_volume("Volume: 1.67 [MUTED]"), Some((167, true)));
        assert_eq!(parse_volume("Volume: 0.00"), Some((0, false)));
        for malformed in [
            "Volume: NaN",
            "Volume: -1",
            "Volume: 11",
            "Volume: 0.5 [MUTED] extra",
        ] {
            assert!(parse_volume(malformed).is_none());
        }
    }

    #[test]
    fn bounded_public_labels_never_serialize_technical_names_or_mac() {
        assert!(clean_label("Device AA:11:22:33:44:55").is_none());
        assert!(clean_label("AA1122334455").is_none());
        assert!(clean_label("bluez_00_11_22_33_44_55").is_none());
        assert_eq!(clean_label("A\u{202e}B\nC").as_deref(), Some("ABC"));
        assert!(clean_label(&"Наушники".repeat(100)).unwrap().len() <= MAX_LABEL_BYTES);
        let mut graph = Graph::default();
        graph.node_mut(10).label = "00:11:22:33:44:55".into();
        let reading = graph.read(stamp(1));
        assert_eq!(
            reading.state.output.as_ref().and_then(|e| e.name.as_ref()),
            None
        );
        assert!(reading.state.output.as_ref().and_then(|e| e.key).is_some());
        assert!(reading.state.outputs.is_none());
        assert!(!format!("{:?}", reading.state).contains("fixture."));
    }

    #[test]
    fn verified_snapshot_reads_real_directions_and_socket_generation_without_mutation() {
        let mut graph = Graph::default();
        let first = graph.read(stamp(1));
        assert!(graph.writes.is_empty());
        assert_eq!(first.state.outputs.as_ref().unwrap().len(), 2);
        assert_eq!(first.state.inputs.as_ref().unwrap().len(), 2);
        let out = first.state.output.as_ref().unwrap();
        let input = first.state.input.as_ref().unwrap();
        assert_eq!(out.key, Some(graph.node(10).key()));
        assert_eq!(out.volume_percent, Some(42));
        assert_eq!(out.muted, Some(true));
        assert_eq!(input.key, Some(graph.node(20).key()));
        assert_eq!(input.volume_percent, Some(27));
        assert_eq!(input.muted, Some(false));
        let restarted = graph.read(stamp(2));
        assert_eq!(first.state, restarted.state);
        assert!(first != restarted); // worker generation must change too
        let mut calls = 0;
        let raced = read_with(
            |exe, args| graph.run(exe, args),
            || {
                calls += 1;
                Some(stamp(calls))
            },
        );
        assert!(raced == Reading::default());
        assert!(graph.writes.is_empty());
    }

    #[test]
    fn absolute_output_volume_preserves_mute_and_input_is_independent() {
        let mut graph = Graph::default();
        let snapshot = graph.read(stamp(1));
        assert!(graph.apply(Action::OutputVolume(38), &snapshot, stamp(1)));
        assert_eq!(graph.writes.len(), 1);
        assert_eq!(
            graph.writes[0],
            ["set-volume", "--limit", "1.0", "10", "38%"].map(String::from)
        );
        assert_eq!(graph.node(10).volume, 38);
        assert!(graph.node(10).muted);
        assert_eq!(graph.node(20).volume, 27);
        let snapshot = graph.read(stamp(1));
        assert!(graph.apply(Action::InputVolume(0), &snapshot, stamp(1)));
        assert_eq!(
            graph.writes[1],
            ["set-volume", "--limit", "1.0", "20", "0%"].map(String::from)
        );
        assert_eq!(graph.node(20).volume, 0);
        assert!(!graph.node(20).muted);
        assert_eq!(graph.node(10).volume, 38);
        let snapshot = graph.read(stamp(1));
        assert!(!graph.apply(Action::InputVolume(101), &snapshot, stamp(1)));
        assert_eq!(graph.writes.len(), 2);
    }

    #[test]
    fn explicit_mute_never_changes_volume_and_redundancy_does_not_write() {
        let mut graph = Graph::default();
        let snapshot = graph.read(stamp(1));
        assert!(graph.apply(Action::OutputMute(false), &snapshot, stamp(1)));
        assert_eq!(graph.writes[0], ["set-mute", "10", "0"].map(String::from));
        assert!(!graph.node(10).muted);
        assert_eq!(graph.node(10).volume, 42);
        let snapshot = graph.read(stamp(1));
        assert!(graph.apply(Action::InputMute(true), &snapshot, stamp(1)));
        assert_eq!(graph.writes[1], ["set-mute", "20", "1"].map(String::from));
        assert_eq!(graph.node(20).volume, 27);
        let snapshot = graph.read(stamp(1));
        assert!(graph.apply(Action::InputMute(true), &snapshot, stamp(1)));
        assert!(graph.apply(Action::OutputVolume(42), &snapshot, stamp(1)));
        assert_eq!(graph.writes.len(), 2);
    }

    #[test]
    fn default_selection_accepts_only_presented_kind_exact_key_and_requeries() {
        let mut graph = Graph::default();
        let snapshot = graph.read(stamp(1));
        let sink = graph.node(11).key();
        let source = graph.node(21).key();
        assert!(!graph.apply(Action::OutputDevice(source), &snapshot, stamp(1)));
        assert!(!graph.apply(Action::InputDevice(sink), &snapshot, stamp(1)));
        assert!(!graph.apply(
            Action::OutputDevice(DeviceKey {
                id: 11,
                serial: sink.serial + 1
            }),
            &snapshot,
            stamp(1)
        ));
        assert!(graph.writes.is_empty());
        assert!(graph.apply(Action::OutputDevice(sink), &snapshot, stamp(1)));
        assert_eq!(graph.writes[0], ["set-default", "11"].map(String::from));
        assert_eq!(graph.output, 11);
        assert_eq!(graph.input, 20);
        let next = graph.read(stamp(1));
        assert!(graph.apply(Action::InputDevice(source), &next, stamp(1)));
        assert_eq!(graph.writes[1], ["set-default", "21"].map(String::from));
        assert_eq!(graph.input, 21);
        assert_eq!(graph.output, 11);
        let next = graph.read(stamp(1));
        assert!(graph.apply(Action::InputDevice(source), &next, stamp(1)));
        assert_eq!(graph.writes.len(), 2);
    }

    #[test]
    fn stale_reused_id_serial_name_class_or_restarted_daemon_never_mutates() {
        let mut graph = Graph::default();
        let snapshot = graph.read(stamp(1));
        let original = graph.node(11).clone();
        let key = original.key();
        assert!(!graph.apply(Action::OutputDevice(key), &snapshot, stamp(2)));
        graph.node_mut(11).serial += 1;
        assert!(!graph.apply(Action::OutputDevice(key), &snapshot, stamp(1)));
        *graph.node_mut(11) = original.clone();
        graph.node_mut(11).name = "different.reused.node".into();
        assert!(!graph.apply(Action::OutputDevice(key), &snapshot, stamp(1)));
        *graph.node_mut(11) = original.clone();
        graph.node_mut(11).direction = Direction::Input;
        assert!(!graph.apply(Action::OutputDevice(key), &snapshot, stamp(1)));
        *graph.node_mut(11) = original;
        graph.output = 11; // external default switch after UI presentation
        assert!(!graph.apply(Action::OutputVolume(25), &snapshot, stamp(1)));
        assert!(!graph.apply(Action::OutputMute(false), &snapshot, stamp(1)));
        assert!(graph.writes.is_empty());
    }

    #[test]
    fn graph_change_after_numeric_pre_read_is_caught_before_mutation() {
        let mut graph = Graph::default();
        let snapshot = graph.read(stamp(1));
        graph.reuse_after_get = true;
        assert!(!graph.apply(Action::OutputVolume(10), &snapshot, stamp(1)));
        assert!(graph.writes.is_empty());
    }

    #[test]
    fn public_snapshot_or_new_catalog_item_cannot_forge_private_authority() {
        let mut graph = Graph::default();
        let mut snapshot = graph.read(stamp(1));
        let extra = Node::new(99, Direction::Output, 15, false);
        let key = extra.key();
        graph.nodes.push(extra);
        snapshot.state.outputs.as_mut().unwrap().push(Device {
            key,
            label: "Injected".into(),
        });
        assert!(!graph.apply(Action::OutputDevice(key), &snapshot, stamp(1)));
        let unverified = Reading {
            state: snapshot.state.clone(),
            ..Default::default()
        };
        assert!(!graph.apply(Action::OutputVolume(5), &unverified, stamp(1)));
        assert!(graph.writes.is_empty());
    }

    #[test]
    fn unconfirmed_write_does_not_repeat_or_compensate_and_readback_reports_real_state() {
        let mut graph = Graph::default();
        let snapshot = graph.read(stamp(1));
        graph.ignore_write = true;
        assert!(!graph.apply(Action::OutputVolume(50), &snapshot, stamp(1)));
        assert_eq!(graph.writes.len(), 1);
        assert_eq!(graph.node(10).volume, 42);
        assert!(!graph.apply(
            Action::OutputDevice(graph.node(11).key()),
            &snapshot,
            stamp(1)
        ));
        assert_eq!(graph.writes.len(), 2); // only one setter, not one per poll
        assert_eq!(graph.output, 10);
        graph.ignore_write = false;
        graph.unexpected_unmute = true;
        assert!(!graph.apply(Action::OutputVolume(60), &snapshot, stamp(1)));
        assert_eq!(graph.writes.len(), 3); // no compensating mute write
        assert!(!graph.node(10).muted);
        let actual = graph.read(stamp(1));
        assert_eq!(
            actual.state.output.as_ref().unwrap().volume_percent,
            Some(60)
        );
        assert_eq!(actual.state.output.as_ref().unwrap().muted, Some(false));
        graph.reject_next_readback = true;
        assert!(!graph.apply(Action::OutputMute(true), &actual, stamp(1)));
        // It failed in a verification step; it must not send an alternate
        // command to an unrelated node/default alias.
        assert_eq!(graph.writes.len(), 3);
    }

    #[test]
    fn drag_readback_reuses_catalog_and_preserves_mute_and_authority() {
        let mut graph = Graph::default();
        let original = graph.read(stamp(1));
        let mut presented = original.clone();
        for (value, muted) in [
            (22, true),
            (35, true),
            (0, true),
            (100, false),
            (100, false),
            (48, false),
        ] {
            let mut calls = Vec::new();
            let result = drag_with(
                Action::OutputVolume(value),
                &presented,
                |exe, args| {
                    calls.push(args[0].to_owned());
                    graph.run(exe, args)
                },
                || Some(stamp(1)),
                &|| true,
            )
            .unwrap();
            assert!(!calls.iter().any(|c| c == "list"));
            assert!(calls.len() <= 8);
            assert_eq!(
                result.state.output.as_ref().unwrap().volume_percent,
                Some(value.into())
            );
            assert_eq!(result.state.output.as_ref().unwrap().muted, Some(muted));
            assert!(original.same_endpoint_identity(&result, Kind::OutputVolume));
            assert_eq!(graph.node(20).volume, 27);
            presented = result;
        }
        assert_eq!(graph.writes.len(), 6);
        let input = drag_with(
            Action::InputVolume(0),
            &presented,
            |exe, args| graph.run(exe, args),
            || Some(stamp(1)),
            &|| true,
        )
        .unwrap();
        assert_eq!(input.state.input.as_ref().unwrap().muted, Some(false));
        assert!(original.same_endpoint_identity(&input, Kind::InputVolume));
    }

    #[test]
    fn drag_exact_speaker_zero_and_zero_away_mute_transitions_only() {
        let mut graph = Graph::default();
        graph.node_mut(10).muted = false;
        let original = graph.read(stamp(1));
        let zero = drag_with(
            Action::OutputVolume(0),
            &original,
            |exe, args| graph.run(exe, args),
            || Some(stamp(1)),
            &|| true,
        )
        .unwrap();
        assert_eq!(zero.state.output.as_ref().unwrap().muted, Some(true));
        assert_eq!(graph.writes[0][0], "set-volume");
        assert_eq!(graph.writes[1], ["set-mute", "10", "1"]);
        let away = drag_with(
            Action::OutputVolume(55),
            &zero,
            |exe, args| graph.run(exe, args),
            || Some(stamp(1)),
            &|| true,
        )
        .unwrap();
        assert_eq!(away.state.output.as_ref().unwrap().muted, Some(false));
        assert_eq!(graph.writes[2][0], "set-volume");
        assert_eq!(graph.writes[3], ["set-mute", "10", "0"]);
        // Manual mute at a positive setting remains unchanged when dragging
        // to another positive; no inference beyond observed pointer behavior.
        graph.node_mut(10).muted = true;
        let manual = graph.read(stamp(1));
        let next = drag_with(
            Action::OutputVolume(60),
            &manual,
            |exe, args| graph.run(exe, args),
            || Some(stamp(1)),
            &|| true,
        )
        .unwrap();
        assert_eq!(next.state.output.as_ref().unwrap().muted, Some(true));
        assert_eq!(graph.writes.len(), 5);
        graph.node_mut(20).muted = true;
        let input = graph.read(stamp(1));
        let silent = drag_with(
            Action::InputVolume(0),
            &input,
            |exe, args| graph.run(exe, args),
            || Some(stamp(1)),
            &|| true,
        )
        .unwrap();
        let louder = drag_with(
            Action::InputVolume(50),
            &silent,
            |exe, args| graph.run(exe, args),
            || Some(stamp(1)),
            &|| true,
        )
        .unwrap();
        assert_eq!(louder.state.input.as_ref().unwrap().muted, Some(true));
        assert!(graph.writes[5..].iter().all(|w| w[0] == "set-volume"));
    }

    #[test]
    fn drag_never_mutes_or_unmutes_after_failed_volume_or_canceled_target() {
        use std::cell::Cell;
        let mut graph = Graph::default();
        graph.node_mut(10).volume = 0;
        let zero = graph.read(stamp(1));
        graph.ignore_write = true;
        assert!(
            drag_with(
                Action::OutputVolume(40),
                &zero,
                |exe, args| graph.run(exe, args),
                || Some(stamp(1)),
                &|| true
            )
            .is_none()
        );
        assert_eq!(graph.writes.len(), 1);
        assert!(graph.node(10).muted);
        graph.ignore_write = false;
        let alive = Cell::new(true);
        assert!(
            drag_with(
                Action::OutputVolume(40),
                &zero,
                |exe, args| {
                    let result = graph.run(exe, args);
                    if args.first() == Some(&"set-volume") {
                        alive.set(false);
                    }
                    result
                },
                || Some(stamp(1)),
                &|| alive.get()
            )
            .is_none()
        );
        assert_eq!(graph.writes.len(), 2);
        assert!(graph.node(10).muted);
        assert_eq!(graph.node(10).volume, 40); // accepted volume is not rolled back
    }

    #[test]
    fn drag_stale_wrong_default_reused_socket_or_cancel_never_writes() {
        use std::cell::Cell;
        let mut graph = Graph::default();
        let original = graph.read(stamp(1));
        graph.output = 11;
        assert!(
            drag_with(
                Action::OutputVolume(5),
                &original,
                |exe, args| graph.run(exe, args),
                || Some(stamp(1)),
                &|| true
            )
            .is_none()
        );
        graph.output = 10;
        assert!(
            drag_with(
                Action::OutputVolume(5),
                &original,
                |exe, args| graph.run(exe, args),
                || Some(stamp(2)),
                &|| true
            )
            .is_none()
        );
        graph.reuse_after_get = true;
        assert!(
            drag_with(
                Action::OutputVolume(5),
                &original,
                |exe, args| graph.run(exe, args),
                || Some(stamp(1)),
                &|| true
            )
            .is_none()
        );
        let fresh = graph.read(stamp(1));
        assert!(!original.same_endpoint_identity(&fresh, Kind::OutputVolume));
        let alive = Cell::new(true);
        assert!(
            drag_with(
                Action::OutputVolume(55),
                &fresh,
                |exe, args| {
                    let reply = graph.run(exe, args);
                    if args.first() == Some(&"inspect") {
                        alive.set(false);
                    }
                    reply
                },
                || Some(stamp(1)),
                &|| alive.get()
            )
            .is_none()
        );
        assert!(graph.writes.is_empty());
    }

    #[test]
    fn drag_unconfirmed_or_coupled_mutation_never_retries() {
        let mut graph = Graph::default();
        let original = graph.read(stamp(1));
        graph.ignore_write = true;
        assert!(
            drag_with(
                Action::OutputVolume(76),
                &original,
                |exe, args| graph.run(exe, args),
                || Some(stamp(1)),
                &|| true
            )
            .is_none()
        );
        assert_eq!(graph.writes.len(), 1);
        graph.ignore_write = false;
        graph.unexpected_unmute = true;
        assert!(
            drag_with(
                Action::OutputVolume(76),
                &original,
                |exe, args| graph.run(exe, args),
                || Some(stamp(1)),
                &|| true
            )
            .is_none()
        );
        assert_eq!(graph.writes.len(), 2);
    }

    #[test]
    #[ignore = "explicit local read-only timing; no mutation or call to apply_drag"]
    fn drag_getter_timing_redacted() {
        let started = Instant::now();
        let reading = read();
        let catalog_ms = started.elapsed().as_secs_f64() * 1000.;
        let Some(stamp) = reading.socket else {
            return;
        };
        let Some((direction, wanted, _)) = target(Action::OutputVolume(0), &reading) else {
            return;
        };
        let id = wanted.key.id.to_string();
        let mut sample = Vec::new();
        // This is strictly the four successful-path getter calls, NEVER a
        // setter even if the current level or default changes concurrently.
        for _ in 0..7 {
            let begin = Instant::now();
            let mut run =
                |exe: &str, args: &[&str]| service_command::run_bounded(exe, args, STEP_CALL_LIMIT);
            let before = get(&mut run, &["get-volume", &id])
                .as_deref()
                .and_then(parse_volume);
            let matched_before = same_node(&mut run, direction, direction.default_alias(), wanted);
            let after = get(&mut run, &["get-volume", &id])
                .as_deref()
                .and_then(parse_volume);
            let matched_after = same_node(&mut run, direction, direction.default_alias(), wanted);
            if before.is_none()
                || after.is_none()
                || !matched_before
                || !matched_after
                || current_socket() != Some(stamp)
            {
                break;
            }
            sample.push(begin.elapsed().as_secs_f64() * 1000.);
        }
        sample.sort_by(f64::total_cmp);
        if let Some(max) = sample.last() {
            eprintln!(
                "redacted audio full_catalog_ms={catalog_ms:.1} four_getters_samples={} median_ms={:.1} max_ms={max:.1}",
                sample.len(),
                sample[sample.len() / 2]
            );
        }
    }

    #[test]
    #[ignore = "Explicit local PipeWire read-only probe; never executes setter"]
    fn live_audio_read_only_redacted() {
        let observed = read();
        let label_presence = |endpoint: Option<&Endpoint>| {
            endpoint.map(|e| {
                (
                    e.key.is_some(),
                    e.name.is_some(),
                    e.volume_percent.is_some(),
                    e.muted.is_some(),
                )
            })
        };
        println!(
            "audio output={:?} input={:?} outputs={:?} inputs={:?} verified_socket={}",
            label_presence(observed.state.output.as_ref()),
            label_presence(observed.state.input.as_ref()),
            observed.state.outputs.as_ref().map(Vec::len),
            observed.state.inputs.as_ref().map(Vec::len),
            observed.socket.is_some(),
        );
    }
}
