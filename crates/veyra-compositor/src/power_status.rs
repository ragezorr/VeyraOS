//! Read-only Linux power state. Slow sysfs reads and Veyra-private history writes never run in the render loop.
use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::{self, Thread},
    time::Duration,
};
use veyra_ui::battery_history::{self, Sample, SampleState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    Unknown,
    Charging,
    Discharging,
    Full,
    NotCharging,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryStatus {
    pub percent: u8,
    pub state: ChargeState,
    pub plugged: Option<bool>,
}

impl BatteryStatus {
    fn encode(self) -> u32 {
        1 | (u32::from(self.percent) << 1)
            | ((self.state as u32) << 8)
            | (match self.plugged {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            } << 11)
    }
    fn decode(data: u32) -> Option<Self> {
        if data == 0 {
            return None;
        }
        Some(Self {
            percent: ((data >> 1) & 127) as u8,
            state: match (data >> 8) & 7 {
                1 => ChargeState::Charging,
                2 => ChargeState::Discharging,
                3 => ChargeState::Full,
                4 => ChargeState::NotCharging,
                _ => ChargeState::Unknown,
            },
            plugged: match (data >> 11) & 3 {
                1 => Some(false),
                2 => Some(true),
                _ => None,
            },
        })
    }
}

pub struct Monitor {
    snapshot: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    worker: Thread,
    reader: UnixStream,
}
impl Monitor {
    pub fn start() -> io::Result<Self> {
        let snapshot = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (reader, mut writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let value = snapshot.clone();
        let end = stop.clone();
        let worker = thread::Builder::new()
            .name("veyra-power-status".into())
            .spawn(move || {
                // The existing 20-second wake supplies the real sample. No
                // background timer or host power setting changes are introduced.
                let history_root = if cfg!(test) {
                    None
                } else {
                    battery_history::state_root()
                };
                let mut last_attempt = None;
                while !end.load(Ordering::Acquire) {
                    let status = read_status(Path::new("/sys/class/power_supply"));
                    let next = status.map_or(0, BatteryStatus::encode);
                    if value.swap(next, Ordering::AcqRel) != next {
                        let _ = writer.write(&[1]);
                    }
                    if let (Some(root), Some(status), Some(timestamp)) =
                        (&history_root, status, battery_history::unix_now())
                    {
                        let sample = Sample {
                            timestamp,
                            percent: status.percent,
                            state: match status.state {
                                ChargeState::Unknown => SampleState::Unknown,
                                ChargeState::Charging => SampleState::Charging,
                                ChargeState::Discharging => SampleState::Discharging,
                                ChargeState::Full => SampleState::Full,
                                ChargeState::NotCharging => SampleState::NotCharging,
                            },
                            plugged: status.plugged,
                        };
                        if battery_history::sample_due(last_attempt, sample) {
                            // Even failed storage attempts are rate-limited.
                            // Failure never prevents the status bar updating.
                            last_attempt = Some(sample);
                            let _ = battery_history::record_at(root, sample);
                        }
                    }
                    thread::park_timeout(Duration::from_secs(20));
                }
            })?;
        Ok(Self {
            snapshot,
            stop,
            worker: worker.thread().clone(),
            reader,
        })
    }
    pub fn snapshot(&self) -> Option<BatteryStatus> {
        BatteryStatus::decode(self.snapshot.load(Ordering::Acquire))
    }
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }
    /// True when the wake fd can stay in the event loop.
    pub fn drain(&self) -> bool {
        let mut reader = &self.reader;
        let mut buffer = [0; 64];
        loop {
            match reader.read(&mut buffer) {
                Ok(n) if n > 0 => (),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => return true,
                _ => {
                    self.snapshot.store(0, Ordering::Release);
                    return false;
                }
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

fn attr(dir: &Path, name: &str) -> Option<String> {
    let mut out = String::new();
    fs::File::open(dir.join(name))
        .ok()?
        .take(128)
        .read_to_string(&mut out)
        .ok()?;
    Some(out.trim().to_owned())
}
fn read_status(root: &Path) -> Option<BatteryStatus> {
    let mut candidate = None;
    let mut external = None;
    for entry in fs::read_dir(root).ok()?.take(128).flatten() {
        let dir = entry.path();
        let Some(kind) = attr(&dir, "type") else {
            continue;
        };
        let scope = attr(&dir, "scope");
        if scope.as_deref() == Some("Device") {
            continue;
        }
        if kind == "Battery" {
            let name = entry.file_name();
            // System scope wins; otherwise permit conventional internal BAT*
            // names (drivers such as i915/ACPI omit the optional scope field).
            let priority = if scope.as_deref() == Some("System") {
                0
            } else if name.to_string_lossy().starts_with("BAT") {
                1
            } else {
                continue;
            };
            if attr(&dir, "present").as_deref() == Some("0") {
                continue;
            }
            let Some(percent) = attr(&dir, "capacity")
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|v| *v <= 100)
            else {
                continue;
            };
            let state = match attr(&dir, "status").as_deref() {
                Some("Charging") => ChargeState::Charging,
                Some("Discharging") => ChargeState::Discharging,
                Some("Full") => ChargeState::Full,
                Some("Not charging") => ChargeState::NotCharging,
                _ => ChargeState::Unknown,
            };
            // Multi-battery system: report a deterministic primary pack;
            // do not invent a combined percentage without energy weights.
            let key = (priority, name);
            if candidate.as_ref().is_none_or(|(prev, _, _)| &key < prev) {
                candidate = Some((key, percent, state));
            }
        } else if kind == "Mains" || (kind.starts_with("USB") && scope.as_deref() == Some("System"))
        {
            if let Some(on) = match attr(&dir, "online").as_deref() {
                Some("0") => Some(false),
                Some("1") => Some(true),
                _ => None,
            } {
                external = Some(external.unwrap_or(false) || on);
            }
        }
    }
    let (_, percent, state) = candidate?;
    let plugged = if state == ChargeState::Charging {
        Some(true)
    } else {
        external
    };
    Some(BatteryStatus {
        percent,
        state,
        plugged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_system_battery_and_real_charge_states() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let put = |dir: &str, name: &str, value: &str| -> io::Result<()> {
            let dir = tmp.path().join(dir);
            fs::create_dir_all(&dir)?;
            fs::write(dir.join(name), value)
        };
        put("mouse", "type", "Battery")?;
        put("mouse", "scope", "Device")?;
        put("mouse", "capacity", "1")?;
        assert_eq!(read_status(tmp.path()), None);
        put("BAT1", "type", "Battery")?;
        put("BAT1", "capacity", "57")?;
        put("BAT1", "status", "Discharging")?;
        put("AC", "type", "Mains")?;
        put("AC", "online", "0")?;
        let b = read_status(tmp.path()).unwrap();
        assert_eq!(
            b,
            BatteryStatus {
                percent: 57,
                state: ChargeState::Discharging,
                plugged: Some(false)
            }
        );
        assert_eq!(BatteryStatus::decode(b.encode()), Some(b));
        put("AC", "online", "1")?;
        put("BAT1", "status", "Charging")?;
        assert_eq!(
            read_status(tmp.path()).unwrap().state,
            ChargeState::Charging
        );
        put("BAT1", "status", "Full")?;
        put("BAT1", "capacity", "100")?;
        let b = read_status(tmp.path()).unwrap();
        assert_eq!(
            b,
            BatteryStatus {
                percent: 100,
                state: ChargeState::Full,
                plugged: Some(true)
            }
        );
        put("BAT1", "status", "Not charging")?;
        assert_eq!(
            read_status(tmp.path()).unwrap().state,
            ChargeState::NotCharging
        );
        put("BAT1", "capacity", "101")?;
        assert_eq!(read_status(tmp.path()), None);
        Ok(())
    }
}
