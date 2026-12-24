//! Actual, bounded battery-history reads. Only the Battery page worker calls
//! this. UPower is queried without autostart or interactive authorization;
//! a Veyra-private log of observations is the honest fallback.
use crate::hardware_data::{self, Availability, BatteryState};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use veyra_ui::battery_history::{self, Sample, SampleState};

const SERVICE: &str = "org.freedesktop.UPower";
const ROOT: &str = "/org/freedesktop/UPower";
const IFACE: &str = "org.freedesktop.UPower.Device";
const BUSCTL: &str = "/usr/bin/busctl";
const FLAGS: [&str; 6] = [
    "--system",
    "--no-pager",
    "--full",
    "--auto-start=no",
    "--allow-interactive-authorization=no",
    "--timeout=1s",
];
const DAY: u64 = 86_400;
const TEN_DAYS: u64 = 864_000;
const MAX_POINTS: usize = 2048; // UPower resolution is approximate, not a hard output bound.
const MAX_DEVICES: usize = 24;
const PROBE_BUDGET: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HistoryPeriod {
    #[default]
    Day,
    TenDays,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HistoryStatus {
    #[default]
    Unavailable,
    Absent,
    Empty,
    Present,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HistorySource {
    #[default]
    Unavailable,
    UPower,
    Veyra,
    Fixture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HistoryPoint {
    pub timestamp: u64,
    /// milli-percent for charge; milli-watts (signed) for instantaneous rate.
    /// Never interpret the rate as accumulated energy (Wh).
    pub value_milli: i64,
    pub state: BatteryState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HistorySeries {
    pub status: HistoryStatus,
    pub source: HistorySource,
    pub start: u64,
    pub end: u64,
    pub points: Vec<HistoryPoint>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BatteryHistory {
    pub charge_24h: HistorySeries,
    pub charge_10d: HistorySeries,
    pub rate_24h: HistorySeries,
    pub rate_10d: HistorySeries,
}

fn series(
    now: u64,
    span: u64,
    source: HistorySource,
    status: HistoryStatus,
    points: Vec<HistoryPoint>,
) -> HistorySeries {
    HistorySeries {
        start: now.saturating_sub(span),
        end: now,
        source,
        status,
        points,
    }
}

fn no_series(now: u64, span: u64, status: HistoryStatus) -> HistorySeries {
    series(now, span, HistorySource::Unavailable, status, Vec::new())
}

#[derive(Clone, Copy)]
enum Kind {
    Charge,
    Rate,
}

impl Kind {
    fn tag(self) -> &'static str {
        match self {
            Self::Charge => "charge",
            Self::Rate => "rate",
        }
    }
    fn milli(self, v: f64) -> Option<i64> {
        if !v.is_finite() {
            return None;
        }
        // 0..=100% is a genuine battery percentage; reject invalid values.
        // Watt rates may be signed, but a million-Watt laptop is not credible.
        let range = match self {
            Self::Charge => 0. ..=100.,
            Self::Rate => -100_000. ..=100_000.,
        };
        range.contains(&v).then(|| (v * 1000.).round() as i64)
    }
}

fn state(raw: u32) -> Option<BatteryState> {
    Some(match raw {
        // UPower stores Unknown state markers, including restart markers.
        // They are not measurements and cannot be plotted as synthetic zero.
        1 => BatteryState::Charging,
        2 => BatteryState::Discharging,
        3 => BatteryState::Empty,
        4 => BatteryState::Full,
        5 => BatteryState::PendingCharge,
        6 => BatteryState::PendingDischarge,
        _ => return None,
    })
}

fn parse_history(raw: &str, kind: Kind, now: u64, span: u64) -> Option<HistorySeries> {
    let mut tokens = raw.split_ascii_whitespace();
    if tokens.next()? != "a(udu)" {
        return None;
    }
    let count = tokens.next()?.parse::<usize>().ok()?;
    if count > MAX_POINTS {
        return None;
    }
    let lower = now.saturating_sub(span);
    let mut points = Vec::with_capacity(count);
    for _ in 0..count {
        let timestamp = u64::from(tokens.next()?.parse::<u32>().ok()?);
        let val = tokens.next()?.parse::<f64>().ok()?;
        let raw_state = tokens.next()?.parse::<u32>().ok()?;
        let (Some(value_milli), Some(state)) = (kind.milli(val), state(raw_state)) else {
            continue;
        };
        if timestamp > 0 && timestamp >= lower && timestamp <= now {
            points.push(HistoryPoint {
                timestamp,
                value_milli,
                state,
            });
        }
    }
    if tokens.next().is_some() {
        return None;
    }
    // Keep one real observation for duplicate timestamps, no interpolation.
    points.sort_by_key(|p| p.timestamp);
    points.dedup_by_key(|p| p.timestamp);
    let status = if points.is_empty() {
        HistoryStatus::Empty
    } else {
        HistoryStatus::Present
    };
    Some(series(now, span, HistorySource::UPower, status, points))
}

fn query(started: Instant, args: &[&str]) -> Option<String> {
    if started.elapsed() >= PROBE_BUDGET {
        return None;
    }
    let mut full = FLAGS.to_vec();
    full.extend(args);
    let result = hardware_data::read_command(BUSCTL, &full).ok()?;
    String::from_utf8(result).ok()
}

fn path_valid(p: &str) -> bool {
    let Some(suffix) = p.strip_prefix("/org/freedesktop/UPower/devices/") else {
        return false;
    };
    !suffix.is_empty()
        && suffix.len() <= 128
        && suffix != "DisplayDevice"
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn parse_devices(raw: &str) -> Option<Vec<String>> {
    let mut tokens = raw.split_ascii_whitespace();
    if tokens.next()? != "ao" {
        return None;
    }
    let count = tokens.next()?.parse::<usize>().ok()?;
    if count > MAX_DEVICES {
        return None;
    }
    let mut paths = Vec::with_capacity(count);
    for _ in 0..count {
        let token = tokens.next()?;
        let p = token
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(token);
        if !path_valid(p) || paths.iter().any(|q| q == p) {
            return None;
        }
        paths.push(p.to_owned());
    }
    if tokens.next().is_some() {
        return None;
    }
    Some(paths)
}

fn system_device(started: Instant) -> Option<String> {
    let owned = query(
        started,
        &[
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            "s",
            SERVICE,
        ],
    )?;
    if owned.trim() != "b true" {
        return None;
    }
    let paths = parse_devices(&query(
        started,
        &["call", SERVICE, ROOT, SERVICE, "EnumerateDevices"],
    )?)?;
    let mut candidates = Vec::new();
    for path in paths {
        let properties = query(
            started,
            &[
                "get-property",
                SERVICE,
                &path,
                IFACE,
                "Type",
                "PowerSupply",
                "IsPresent",
                "HasHistory",
            ],
        )?;
        let values: Vec<_> = properties.lines().map(str::trim).collect();
        if values.len() != 4
            || !values[0].starts_with("u ")
            || !values[1..]
                .iter()
                .all(|v| matches!(*v, "b true" | "b false"))
        {
            return None;
        }
        if values[0] == "u 2" && values[1] == "b true" && values[2] == "b true" {
            candidates.push((path, values[3] == "b true"));
        }
    }
    // Do not mislabel a peripheral, UPS, or one unknown pack in a multi-pack
    // machine as the whole system. Veyra fallback follows its real primary pack.
    if candidates.len() != 1 {
        return None;
    }
    let (path, has_history) = candidates.pop()?;
    has_history.then_some(path)
}

fn get_history(started: Instant, path: &str, kind: Kind, now: u64, span: u64) -> HistorySeries {
    let (duration, resolution) = if span == DAY {
        ("86400", "96")
    } else {
        ("864000", "240")
    };
    query(
        started,
        &[
            "call",
            SERVICE,
            path,
            IFACE,
            "GetHistory",
            "suu",
            kind.tag(),
            duration,
            resolution,
        ],
    )
    .and_then(|raw| parse_history(&raw, kind, now, span))
    .unwrap_or_else(|| no_series(now, span, HistoryStatus::Unavailable))
}

fn upower(now: u64) -> BatteryHistory {
    let started = Instant::now();
    let Some(path) = system_device(started) else {
        return missing(now, HistoryStatus::Unavailable);
    };
    BatteryHistory {
        charge_24h: get_history(started, &path, Kind::Charge, now, DAY),
        charge_10d: get_history(started, &path, Kind::Charge, now, TEN_DAYS),
        rate_24h: get_history(started, &path, Kind::Rate, now, DAY),
        rate_10d: get_history(started, &path, Kind::Rate, now, TEN_DAYS),
    }
}

fn missing(now: u64, status: HistoryStatus) -> BatteryHistory {
    BatteryHistory {
        charge_24h: no_series(now, DAY, status),
        charge_10d: no_series(now, TEN_DAYS, status),
        rate_24h: no_series(now, DAY, status),
        rate_10d: no_series(now, TEN_DAYS, status),
    }
}

fn veyra_state(state: SampleState) -> BatteryState {
    match state {
        SampleState::Unknown => BatteryState::Unknown,
        SampleState::Charging => BatteryState::Charging,
        SampleState::Discharging => BatteryState::Discharging,
        SampleState::Full => BatteryState::Full,
        SampleState::NotCharging => BatteryState::NotCharging,
    }
}

fn veyra_series(samples: &[Sample], now: u64, span: u64) -> HistorySeries {
    let start = now.saturating_sub(span);
    let points: Vec<_> = samples
        .iter()
        .filter(|p| (start..=now).contains(&p.timestamp))
        .map(|p| HistoryPoint {
            timestamp: p.timestamp,
            value_milli: i64::from(p.percent) * 1000,
            state: veyra_state(p.state),
        })
        .collect();
    let status = if points.is_empty() {
        HistoryStatus::Empty
    } else {
        HistoryStatus::Present
    };
    series(now, span, HistorySource::Veyra, status, points)
}

fn fallback(history: &mut BatteryHistory, root: &Path, now: u64) {
    let (day_needed, ten_needed) = (
        history.charge_24h.status != HistoryStatus::Present,
        history.charge_10d.status != HistoryStatus::Present,
    );
    if !day_needed && !ten_needed {
        return;
    }
    // Do not combine two sources in a series or pretend the Veyra samples are
    // UPower history. Veyra has measured charge only, not energy or screen time.
    let Ok(samples) = battery_history::read_at(root, now) else {
        return;
    };
    if day_needed {
        history.charge_24h = veyra_series(&samples, now, DAY);
    }
    if ten_needed {
        history.charge_10d = veyra_series(&samples, now, TEN_DAYS);
    }
}

pub(crate) fn read_battery_history(availability: Availability) -> BatteryHistory {
    let Some(now) = battery_history::unix_now() else {
        return BatteryHistory::default();
    };
    if availability == Availability::Absent {
        return missing(now, HistoryStatus::Absent);
    }
    let mut history = upower(now);
    if let Some(root) = battery_history::state_root() {
        fallback(&mut history, &root, now);
    }
    history
}

/// Explicit data for the existing gated nested QA source only. No real
/// device reads, no file writes, and never used for normal Settings.
pub(crate) fn fixture_history(now: u64, status: HistoryStatus) -> BatteryHistory {
    if matches!(status, HistoryStatus::Absent | HistoryStatus::Unavailable) {
        return missing(now, status);
    }
    let make = |span: u64, step: u64, rate: bool| {
        let start = now.saturating_sub(span);
        let points = if status == HistoryStatus::Present {
            (0..span / step)
                .filter(|i| !matches!(*i % 11, 3 | 4))
                .map(|i| HistoryPoint {
                    timestamp: start + i * step + step / 2,
                    value_milli: if rate {
                        4500 + (i % 12) as i64 * 875
                    } else {
                        30_000 + (i % 23) as i64 * 2_500
                    },
                    state: if i % 23 < 12 {
                        BatteryState::Charging
                    } else {
                        BatteryState::Discharging
                    },
                })
                .collect()
        } else {
            Vec::new()
        };
        series(now, span, HistorySource::Fixture, status, points)
    };
    BatteryHistory {
        charge_24h: make(DAY, 900, false),
        charge_10d: make(TEN_DAYS, 3600 * 6, false),
        rate_24h: make(DAY, 900, true),
        rate_10d: make(TEN_DAYS, 3600 * 6, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_parser_filters_invalid_unknown_future_and_preserves_gaps() {
        let raw = "a(udu) 10 100000 43.125 2 101000 0 0 103000 0 3 104000 110 2 105000 NaN 2 106000 83.5 1 106000 84 1 200000 99 4 0 90 2 1 70 2";
        let s = parse_history(raw, Kind::Charge, 110000, DAY).unwrap();
        assert_eq!(s.source, HistorySource::UPower);
        assert_eq!(s.status, HistoryStatus::Present);
        assert_eq!(
            s.points
                .iter()
                .map(|p| (p.timestamp, p.value_milli))
                .collect::<Vec<_>>(),
            vec![(100000, 43125), (103000, 0), (106000, 83500)]
        );
        assert!(parse_history("a(udu) 1 10 20", Kind::Charge, 100, DAY).is_none());
        assert!(parse_history("a(udu) 0 trailing", Kind::Charge, 100, DAY).is_none());
        assert!(parse_history("a(udu) 2147483647", Kind::Charge, 100, DAY).is_none());
        assert_eq!(
            parse_history("a(udu) 0", Kind::Charge, 100, DAY)
                .unwrap()
                .status,
            HistoryStatus::Empty
        );
    }

    #[test]
    fn only_explicit_fixture_has_test_label_and_gaps() {
        let now = 1_800_000_000;
        let h = fixture_history(now, HistoryStatus::Present);
        assert_eq!(h.charge_24h.source, HistorySource::Fixture);
        assert_eq!(h.charge_24h.status, HistoryStatus::Present);
        assert!(h.charge_24h.points.len() < 96);
        assert!(
            h.charge_24h
                .points
                .windows(2)
                .any(|v| v[1].timestamp - v[0].timestamp > 900)
        );
        assert_eq!(
            fixture_history(now, HistoryStatus::Empty).charge_24h.status,
            HistoryStatus::Empty
        );
        assert_eq!(
            fixture_history(now, HistoryStatus::Absent)
                .charge_24h
                .source,
            HistorySource::Unavailable
        );
    }

    #[test]
    fn signed_rate_has_distinct_units_and_is_not_energy() {
        let s = parse_history(
            "a(udu) 3 100 -5.25 2 200 0 4 300 15.5 1",
            Kind::Rate,
            500,
            DAY,
        )
        .unwrap();
        assert_eq!(
            s.points.iter().map(|p| p.value_milli).collect::<Vec<_>>(),
            vec![-5250, 0, 15500]
        );
        assert_eq!(s.points[0].state, BatteryState::Discharging);
    }

    #[test]
    fn strict_paths_and_bounded_device_enumeration() {
        assert_eq!(parse_devices("ao 2 \"/org/freedesktop/UPower/devices/battery_BAT0\" \"/org/freedesktop/UPower/devices/mouse_test\"").unwrap().len(),2);
        assert!(parse_devices("ao 1 /org/freedesktop/UPower/devices/../bad").is_none());
        assert!(parse_devices("ao 1 /org/freedesktop/UPower/devices/DisplayDevice").is_none());
        assert!(parse_devices("ao 100").is_none());
    }

    #[test]
    fn fallback_uses_only_observed_values_and_preserves_preferred_source() {
        let a = Sample {
            timestamp: 10000,
            percent: 75,
            state: SampleState::Charging,
            plugged: Some(true),
        };
        let b = Sample {
            timestamp: 100000,
            percent: 51,
            state: SampleState::Discharging,
            plugged: Some(false),
        };
        let now = 110000;
        assert_eq!(veyra_series(&[a, b], now, DAY).points.len(), 1);
        assert_eq!(veyra_series(&[a, b], now, TEN_DAYS).points.len(), 2);
        assert_eq!(veyra_series(&[], now, DAY).status, HistoryStatus::Empty);
        let tmp = tempfile_for_test();
        let root = tmp.path();
        battery_history::record_at(root, a).unwrap();
        battery_history::record_at(root, b).unwrap();
        let mut h = missing(now, HistoryStatus::Unavailable);
        h.charge_24h = parse_history("a(udu) 1 100000 78 2", Kind::Charge, now, DAY).unwrap();
        fallback(&mut h, root, now);
        assert_eq!(h.charge_24h.source, HistorySource::UPower);
        assert_eq!(h.charge_10d.source, HistorySource::Veyra);
        assert_eq!(h.rate_10d.status, HistoryStatus::Unavailable);
    }

    // No external dev dependency: private directory under /tmp and cleanup of
    // just this fixture. A collision causes an error rather than opening it.
    fn tempfile_for_test() -> TestDirectory {
        use std::os::unix::fs::DirBuilderExt;
        let p = std::env::temp_dir().join(format!(
            "veyra-battery-history-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        TestDirectory(p)
    }
    struct TestDirectory(std::path::PathBuf);
    impl TestDirectory {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
