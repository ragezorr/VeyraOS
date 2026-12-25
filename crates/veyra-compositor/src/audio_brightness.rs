//! Verified audio endpoints and one verified local panel backlight.
//! Reads never change device settings. Setters are called only by the
//! explicitly enabled Control Center worker after a user action.

use crate::{audio_devices, network_bus::Bus, service_command};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use veyra_ui::system_control_ipc::Action;

const BUSCTL: &str = "/usr/bin/busctl";
const LOGIN1: &str = "org.freedesktop.login1";
const SESSION: &str = "/org/freedesktop/login1/session/auto";
const SESSION_IFACE: &str = "org.freedesktop.login1.Session";
const SYSFS_CLASS: &str = "/sys/class/backlight";
const SYSFS_DEVICES: &str = "/sys/devices";
const FLOOR: u8 = 5;
const MAX_DEVICES: usize = 64;

pub(crate) fn read_audio() -> audio_devices::Reading {
    audio_devices::read()
}

pub(crate) fn apply_drag_audio(
    action: Action,
    presented: &audio_devices::Reading,
    alive: &dyn Fn() -> bool,
) -> Option<audio_devices::Reading> {
    audio_devices::apply_drag(action, presented, alive)
}

const LOGIN_ROOT: &str = "/org/freedesktop/login1";
const LOGIN_MANAGER: &str = "org.freedesktop.login1.Manager";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const SESSION_CALL_LIMIT: Duration = Duration::from_millis(250);

/// A brightness level is meaningful only for this exact sysfs panel and
/// local active session. Private authority is retained across a gesture,
/// never derived from a percentage or arbitrary client-supplied device name.
#[derive(Clone, PartialEq, Eq)]
struct PanelToken {
    name: String,
    node: PathBuf,
    dev: u64,
    ino: u64,
    ctime: i64,
    ctime_nsec: i64,
    maximum: u32,
}
impl PanelToken {
    fn get(panel: &Backlight) -> Option<Self> {
        let m = fs::symlink_metadata(&panel.node).ok()?;
        if !m.is_dir() {
            return None;
        }
        Some(Self {
            name: panel.name.clone(),
            node: panel.node.clone(),
            dev: m.dev(),
            ino: m.ino(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
            maximum: panel.maximum,
        })
    }
}
#[derive(Clone, PartialEq, Eq)]
struct DisplaySession {
    bus_id: String,
    owner: String,
    path: String,
}
#[derive(Clone, PartialEq, Eq)]
struct BrightnessAuthority {
    panel: PanelToken,
    session: DisplaySession,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct BrightnessReading {
    pub percent: Option<u8>,
    authority: Option<BrightnessAuthority>,
}
impl BrightnessReading {
    pub(crate) fn can_adjust(&self) -> bool {
        self.authority.is_some() && self.percent.is_some()
    }
    pub(crate) fn same_authority(&self, other: &Self) -> bool {
        self.authority.is_some() && self.authority == other.authority
    }
}

fn session_path_valid(path: &str) -> bool {
    path.strip_prefix("/org/freedesktop/login1/session/")
        .is_some_and(|s| {
            !s.is_empty()
                && s != "auto"
                && s != "self"
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}
fn bool_property(bus: &Bus, owner: &str, path: &str, property: &str) -> Option<bool> {
    let mut m = bus
        .call(owner, path, PROPERTIES, "Get", SESSION_CALL_LIMIT, |m| {
            m.append_str(SESSION_IFACE)?;
            m.append_str(property)
        })
        .ok()?;
    if !m.enter(b'v', "b").ok()? {
        return None;
    }
    let value = m.read_bool().ok()?;
    if !m.end().ok()? {
        return None;
    }
    m.exit().ok()?;
    m.end().ok()?.then_some(value)
}
fn current_session(bus: &Bus) -> Option<DisplaySession> {
    let owner = bus.owner(LOGIN1).ok()??;
    let bus_id = bus.id().ok()?;
    // Resolve the /auto alias *on this caller's bus* to one actual session
    // before authorizing its setter. Never send a mutation through /auto.
    let mut reply = bus
        .call(
            &owner,
            LOGIN_ROOT,
            LOGIN_MANAGER,
            "GetSession",
            SESSION_CALL_LIMIT,
            |m| m.append_str("auto"),
        )
        .ok()?;
    let path = reply.read_path(128).ok()?;
    if !reply.end().ok()? || !session_path_valid(&path) {
        return None;
    }
    if bool_property(bus, &owner, &path, "Active") != Some(true)
        || bool_property(bus, &owner, &path, "Remote") != Some(false)
    {
        return None;
    }
    let mut user = bus
        .call(&owner, &path, PROPERTIES, "Get", SESSION_CALL_LIMIT, |m| {
            m.append_str(SESSION_IFACE)?;
            m.append_str("User")
        })
        .ok()?;
    if !user.enter(b'v', "(uo)").ok()? || !user.enter(b'r', "uo").ok()? {
        return None;
    }
    let uid = user.read_u32().ok()?;
    // SAFETY: current effective uid getter, no pointers.
    if uid != unsafe { libc::geteuid() } {
        return None;
    }
    let _ = user.read_path(128).ok()?;
    if !user.end().ok()? {
        return None;
    }
    user.exit().ok()?;
    if !user.end().ok()? {
        return None;
    }
    user.exit().ok()?;
    if !user.end().ok()? || bus.owner(LOGIN1).ok()?? != owner {
        return None;
    }
    Some(DisplaySession {
        bus_id,
        owner,
        path,
    })
}
pub(crate) fn active_local_session(bus:&Bus)->bool { current_session(bus).is_some() }
fn read_brightness_on(bus: Option<&Bus>) -> Option<(Backlight, BrightnessReading)> {
    let panel = find_backlight(Path::new(SYSFS_CLASS), Path::new(SYSFS_DEVICES)).ok()?;
    let token = PanelToken::get(&panel);
    let session = bus.and_then(current_session);
    let authority = token
        .zip(session)
        .map(|(panel, session)| BrightnessAuthority { panel, session });
    let percent = Some(panel.percentage());
    Some((panel, BrightnessReading { percent, authority }))
}
pub(crate) fn read_brightness_authority() -> BrightnessReading {
    let bus = Bus::open().ok();
    read_brightness_on(bus.as_ref())
        .map(|(_, r)| r)
        .unwrap_or_default()
}
fn brightness_target(
    percent: u8,
    panel: &Backlight,
    presented: &BrightnessReading,
    actual: &BrightnessReading,
    alive: &dyn Fn() -> bool,
) -> Option<u32> {
    (percent <= 100 && presented.same_authority(actual) && alive())
        .then(|| panel.native_level(percent))
}
fn dispatch_brightness(
    bus: &Bus,
    authority: &BrightnessAuthority,
    value: u32,
    alive: &dyn Fn() -> bool,
) -> Option<()> {
    // Recheck exact active local session and panel's generation immediately
    // before dispatch. logind performs final kernel-user-session authorization.
    let (observed, reading) = read_brightness_on(Some(bus))?;
    if reading.authority.as_ref() != Some(authority) || value > observed.maximum || !alive() {
        return None;
    }
    let mut message = bus
        .new_call(
            &authority.session.owner,
            &authority.session.path,
            SESSION_IFACE,
            "SetBrightness",
        )
        .ok()?;
    message.append_str("backlight").ok()?;
    message.append_str(&authority.panel.name).ok()?;
    message.append_u32(value).ok()?;
    if !alive() {
        return None;
    }
    let mut reply = bus.call_message(&message, SESSION_CALL_LIMIT).ok()?;
    reply.end().ok()?.then_some(())
}
pub(crate) fn apply_drag_brightness(
    percent: u8,
    presented: &BrightnessReading,
    alive: &dyn Fn() -> bool,
) -> Option<BrightnessReading> {
    if !alive() || !presented.can_adjust() || percent > 100 {
        return None;
    }
    let bus = Bus::open().ok()?;
    let (panel, observed) = read_brightness_on(Some(&bus))?;
    let value = brightness_target(percent, &panel, presented, &observed, alive)?;
    let authority = observed.authority.as_ref()?;
    // Exactly one absolute request per accepted distinct native level;
    // no writes if the driver's requested native value is already correct.
    if sysfs_number(panel.node.join("brightness")).ok()? != value {
        dispatch_brightness(&bus, authority, value, alive)?;
    }
    // Read the actual quantized level, not the client's desired percentage.
    // If the panel or active session changes, cancel rather than retargeting.
    for attempt in 0..5 {
        if !alive() {
            return None;
        }
        let (fresh, reading) = read_brightness_on(Some(&bus))?;
        if !presented.same_authority(&reading) {
            return None;
        }
        if sysfs_number(fresh.node.join("brightness")).ok()? == value
            && (fresh.current == value || attempt == 4)
        {
            return Some(reading);
        }
        if attempt < 4 {
            thread::sleep(Duration::from_millis(10));
        }
    }
    None
}

#[cfg(test)]
fn parse_volume(line: &str) -> Option<(u8, bool)> {
    // Legacy shell maps an actual amplified reading to its 0–100 slider.
    audio_devices::parse_volume(line).map(|(percent, muted)| (percent.min(100) as u8, muted))
}

pub(crate) fn apply(action: Action, presented: &audio_devices::Reading) -> bool {
    match action {
        Action::Brightness(percent) if percent <= 100 => set_brightness(percent).is_ok(),
        Action::Brightness(_) => false,
        audio => audio_devices::apply(audio, presented),
    }
}

#[derive(Debug)]
struct Backlight {
    name: String,
    node: PathBuf,
    current: u32,
    maximum: u32,
}

impl Backlight {
    fn percentage(&self) -> u8 {
        let max = u64::from(self.maximum);
        ((u64::from(self.current) * 100 + max / 2) / max) as u8
    }

    fn native_level(&self, percent: u8) -> u32 {
        let max = u64::from(self.maximum);
        let requested = (max * u64::from(percent.clamp(FLOOR, 100)) + 50) / 100;
        // At least five percent of the driver's range, with ceiling so a
        // coarse backlight never rounds the safe floor down to zero.
        let safe_floor = (max * u64::from(FLOOR)).div_ceil(100);
        requested.max(safe_floor).min(max) as u32
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn sysfs_text(path: PathBuf) -> io::Result<String> {
    if !fs::symlink_metadata(&path)?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "untrusted backlight property",
        ));
    }
    let mut line = String::new();
    File::open(path)?.take(65).read_to_string(&mut line)?;
    if line.len() > 64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "overlong backlight property",
        ));
    }
    Ok(line)
}

fn sysfs_number(path: PathBuf) -> io::Result<u32> {
    sysfs_text(path)?
        .trim()
        .parse()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn inspect_device(entry: fs::DirEntry, devices: &Path) -> Option<(u8, Backlight)> {
    let name = entry.file_name().into_string().ok()?;
    if !safe_name(&name) || !entry.file_type().ok()?.is_symlink() {
        return None;
    }
    let node = entry.path().canonicalize().ok()?;
    if !node.starts_with(devices) || node.file_name()? != name.as_str() || !node.is_dir() {
        return None;
    }
    let rank = match sysfs_text(node.join("type")).ok()?.trim() {
        "raw" => 3,
        "platform" => 2,
        "firmware" => 1,
        _ => return None,
    };
    let maximum = sysfs_number(node.join("max_brightness")).ok()?;
    if maximum == 0 {
        return None;
    }
    let level = sysfs_number(node.join("actual_brightness"));
    let current = match level {
        Ok(actual) => actual,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            sysfs_number(node.join("brightness")).ok()?
        }
        _ => return None,
    };
    (current <= maximum).then_some((
        rank,
        Backlight {
            name,
            node,
            current,
            maximum,
        },
    ))
}

fn find_backlight(class: &Path, devices: &Path) -> io::Result<Backlight> {
    let mut best: Option<(u8, Backlight)> = None;
    let mut ambiguous = false;
    for (index, entry) in fs::read_dir(class)?.enumerate() {
        if index >= MAX_DEVICES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "too many local backlight devices",
            ));
        }
        let Some((rank, panel)) = inspect_device(entry?, devices) else {
            continue;
        };
        match best.as_ref() {
            Some((best_rank, _)) if rank == *best_rank => ambiguous = true,
            Some((best_rank, _)) if rank < *best_rank => {}
            _ => {
                best = Some((rank, panel));
                ambiguous = false;
            }
        }
    }
    if ambiguous {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "multiple equally preferred backlight devices",
        ));
    }
    best.map(|(_, panel)| panel)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no verified panel backlight"))
}

pub(crate) fn set_brightness(percent: u8) -> io::Result<()> {
    let panel = find_backlight(Path::new(SYSFS_CLASS), Path::new(SYSFS_DEVICES))?;
    apply_brightness(&panel, percent, service_command::run, |expected| {
        verify_brightness(&panel, expected)
    })
}

fn apply_brightness(
    panel: &Backlight,
    percent: u8,
    mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
    verify: impl FnOnce(u32) -> io::Result<()>,
) -> io::Result<()> {
    let bus_options = [
        "--system",
        "--no-pager",
        "--allow-interactive-authorization=no",
        "--timeout=1s",
    ];
    // The /auto alias resolves to calling session or current user's graphical
    // session, unlike /self for a nested compositor launched as a user unit.
    let state = run(
        BUSCTL,
        &[
            &bus_options[..],
            &["get-property", LOGIN1, SESSION, SESSION_IFACE, "Active"],
        ]
        .concat(),
    )?;
    if state.trim() != "b true" {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "no active local display session",
        ));
    }
    let expected = panel.native_level(percent);
    let level = expected.to_string();
    // No sudo, direct sysfs writes, controller takeover or authorization dialog.
    // Logind retains final policy enforcement for this session/device pair.
    run(
        BUSCTL,
        &[
            &bus_options[..],
            &[
                "call",
                LOGIN1,
                SESSION,
                SESSION_IFACE,
                "SetBrightness",
                "ssu",
                "backlight",
                &panel.name,
                &level,
            ],
        ]
        .concat(),
    )?;
    verify(expected)
}

fn verify_brightness(panel: &Backlight, expected: u32) -> io::Result<()> {
    let class_entry = Path::new(SYSFS_CLASS).join(&panel.name);
    for attempt in 0..5 {
        // Reject a device replaced since selection. Check requested driver
        // units here; the subsequent UI refresh uses actual_brightness.
        if class_entry.canonicalize()? != panel.node
            || sysfs_number(panel.node.join("max_brightness"))? != panel.maximum
        {
            return Err(io::Error::other("panel changed during brightness update"));
        }
        if sysfs_number(panel.node.join("brightness"))? == expected {
            return Ok(());
        }
        if attempt < 4 {
            thread::sleep(Duration::from_millis(20));
        }
    }
    Err(io::Error::other(
        "panel did not confirm requested brightness",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn volume_handles_mute_and_does_not_amplify_output() {
        assert_eq!(parse_volume("Volume: 0.31 [MUTED]\n"), Some((31, true)));
        assert_eq!(parse_volume("Volume: 1.67\n"), Some((100, false)));
        for invalid in [
            "Volume: NaN",
            "Volume: inf",
            "Volume: -0.1",
            "Volume: 0.5\nUnrecognized",
            "other: 0.5",
        ] {
            assert!(parse_volume(invalid).is_none(), "{invalid}");
        }
        // Legacy presentation is bounded; the new audio backend tests
        // absolute setters and exact verified readback separately.
    }

    fn fixture_device(
        class: &Path,
        devices: &Path,
        name: &str,
        kind: &str,
        actual: Option<&str>,
        maximum: &str,
    ) {
        let node = devices.join(name);
        fs::create_dir_all(&node).unwrap();
        fs::write(node.join("type"), kind).unwrap();
        fs::write(node.join("max_brightness"), maximum).unwrap();
        fs::write(node.join("brightness"), "10\n").unwrap();
        if let Some(value) = actual {
            fs::write(node.join("actual_brightness"), value).unwrap();
        }
        symlink(&node, class.join(name)).unwrap();
    }

    #[test]
    fn verifies_sysfs_device_and_refuses_ambiguous_or_escaped_targets() {
        let root = tempfile::tempdir().unwrap();
        let class = root.path().join("backlight");
        let devices = root.path().join("devices");
        let escaped = root.path().join("untrusted");
        fs::create_dir(&class).unwrap();
        fixture_device(&class, &devices, "acpi_video0", "firmware\n", None, "20\n");
        fixture_device(&class, &escaped, "fake", "raw\n", Some("60\n"), "100\n");
        assert_eq!(find_backlight(&class, &devices).unwrap().percentage(), 50);
        fixture_device(
            &class,
            &devices,
            "intel_backlight",
            "raw\n",
            Some("61\n"),
            "100\n",
        );
        let panel = find_backlight(&class, &devices).unwrap();
        assert_eq!(panel.name, "intel_backlight");
        assert_eq!(panel.percentage(), 61);
        fixture_device(&class, &devices, "other", "raw\n", Some("9\n"), "10\n");
        assert_eq!(
            find_backlight(&class, &devices).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn drag_brightness_binds_exact_panel_and_active_session_and_quantizes() {
        let root = tempfile::tempdir().unwrap();
        let class = root.path().join("backlight");
        let devices = root.path().join("devices");
        fs::create_dir(&class).unwrap();
        fixture_device(&class, &devices, "fixture", "raw", Some("8"), "24");
        let panel = find_backlight(&class, &devices).unwrap();
        let authority = BrightnessAuthority {
            panel: PanelToken::get(&panel).unwrap(),
            session: DisplaySession {
                bus_id: "fixture".into(),
                owner: ":1.5".into(),
                path: "/org/freedesktop/login1/session/_32".into(),
            },
        };
        let presented = BrightnessReading {
            percent: Some(panel.percentage()),
            authority: Some(authority),
        };
        assert!(presented.can_adjust());
        assert_eq!(
            brightness_target(0, &panel, &presented, &presented, &|| true),
            Some(2)
        );
        assert_eq!(
            brightness_target(100, &panel, &presented, &presented, &|| true),
            Some(24)
        );
        assert_eq!(
            brightness_target(101, &panel, &presented, &presented, &|| true),
            None
        );
        assert_eq!(
            brightness_target(70, &panel, &presented, &presented, &|| false),
            None
        );
        let mut changed = presented.clone();
        changed.authority.as_mut().unwrap().panel.ino += 1;
        assert_eq!(
            brightness_target(75, &panel, &presented, &changed, &|| true),
            None
        );
        let mut changed = presented.clone();
        changed.authority.as_mut().unwrap().session.owner = ":1.6".into();
        assert_eq!(
            brightness_target(75, &panel, &presented, &changed, &|| true),
            None
        );
        let mut changed = presented.clone();
        changed.percent = Some(45);
        assert!(presented.same_authority(&changed));
        assert_eq!(
            brightness_target(50, &panel, &presented, &changed, &|| true),
            Some(12)
        );
        assert!(session_path_valid("/org/freedesktop/login1/session/_32"));
        assert!(!session_path_valid("/org/freedesktop/login1/session/auto"));
        assert!(!session_path_valid("/org/freedesktop/login1/session/self"));
    }

    #[test]
    #[ignore = "explicit local display read-only probe, never changes settings"]
    fn drag_brightness_local_read_only_redacted() {
        let start = std::time::Instant::now();
        let data = read_brightness_authority();
        eprintln!(
            "panel_present={} exact_active_local_session={} read_ms={:.1}",
            data.percent.is_some(),
            data.can_adjust(),
            start.elapsed().as_secs_f64() * 1000.
        );
    }

    #[test]
    fn brightness_requires_active_session_and_has_safe_floor() {
        let panel = Backlight {
            name: "test_backlight".into(),
            node: "/nonexistent".into(),
            current: 8,
            maximum: 24,
        };
        let mut calls = 0;
        let err = apply_brightness(
            &panel,
            0,
            |exe, args| {
                calls += 1;
                assert_eq!(exe, BUSCTL);
                assert_eq!(args.last(), Some(&"Active"));
                Ok("b false\n".into())
            },
            |_| panic!("inactive session must not try to verify a write"),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(calls, 1);
        calls = 0;
        apply_brightness(
            &panel,
            0,
            |exe, args| {
                calls += 1;
                assert_eq!(exe, BUSCTL);
                assert!(args.contains(&"--allow-interactive-authorization=no"));
                assert!(args.contains(&SESSION));
                if calls == 1 {
                    assert_eq!(args.last(), Some(&"Active"));
                    return Ok("b true\n".into());
                }
                assert!(args.ends_with(&[
                    "SetBrightness",
                    "ssu",
                    "backlight",
                    "test_backlight",
                    "2"
                ]));
                Ok(String::new())
            },
            |target| {
                assert_eq!(target, 2);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(panel.native_level(255), 24);
        let coarse = Backlight {
            name: "coarse".into(),
            node: "/nonexistent".into(),
            current: 0,
            maximum: 1,
        };
        assert_eq!(coarse.native_level(0), 1);
    }
}
