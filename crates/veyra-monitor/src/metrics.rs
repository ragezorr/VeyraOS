//! Bounded, read-only counters. No environment, command line, executable
//! paths, network sockets, users, or persisted process history.
use std::{
    collections::HashMap,
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant},
};

const MAX_PROCESSES: usize = 2048;
const MAX_DIRENTS: usize = 4096;
const MAX_READ_TIME: Duration = Duration::from_millis(35);
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub(crate) enum Sort {
    Cpu,
    Memory,
}
#[derive(Clone, Debug)]
pub(crate) struct Process {
    pub pid: u32,
    pub name: String,
    pub cpu: Option<f64>,
    pub rss: u64,
}
#[derive(Default, Debug)]
pub(crate) struct Snapshot {
    pub observed: Option<Duration>,
    pub gpu_source: Option<(u32, u64, u64)>,
    pub cpu: Option<f64>,
    pub ram_used: Option<u64>,
    pub ram_total: Option<u64>,
    pub gpu: Option<u8>,
    pub rows: Vec<Process>,
    pub limited: bool,
}
impl Snapshot {
    pub fn order(&mut self, sort: Sort) {
        self.rows.sort_unstable_by(|a, b| {
            match sort {
                Sort::Cpu => b
                    .cpu
                    .unwrap_or(-1.)
                    .total_cmp(&a.cpu.unwrap_or(-1.))
                    .then_with(|| b.rss.cmp(&a.rss)),
                Sort::Memory => b.rss.cmp(&a.rss),
            }
            .then_with(|| a.pid.cmp(&b.pid))
        });
    }
}
#[derive(Default)]
pub(crate) struct Collector {
    observed: Option<Duration>,
    cpu: Option<(u64, u64)>,         // aggregate ticks, idle+iowait
    ticks: HashMap<u32, (u64, u64)>, // pid -> (start, user+system)
}
fn read(path: &Path, cap: usize) -> Option<Vec<u8>> {
    let mut b = Vec::with_capacity(cap.min(4096));
    fs::File::open(path)
        .ok()?
        .take(cap as u64)
        .read_to_end(&mut b)
        .ok()?;
    Some(b)
}
fn cpu_line(bytes: &[u8]) -> Option<(u64, u64)> {
    let mut bits = std::str::from_utf8(bytes.split(|b| *b == b'\n').next()?)
        .ok()?
        .split_ascii_whitespace();
    if bits.next() != Some("cpu") {
        return None;
    }
    let mut counts = [0u64; 8];
    for (i, v) in counts.iter_mut().enumerate() {
        *v = match bits.next() {
            Some(s) => s.parse().ok()?,
            None if i >= 4 => 0,
            None => return None,
        };
    }
    Some((
        counts.into_iter().try_fold(0u64, u64::checked_add)?,
        counts[3].checked_add(counts[4])?,
    ))
}
fn ram(bytes: &[u8]) -> Option<(u64, u64)> {
    let mut total = None;
    let mut avail = None;
    for l in std::str::from_utf8(bytes).ok()?.lines() {
        let mut f = l.split_ascii_whitespace();
        let slot = match f.next() {
            Some("MemTotal:") => &mut total,
            Some("MemAvailable:") => &mut avail,
            _ => continue,
        };
        let k: u64 = f.next()?.parse().ok()?;
        if f.next() != Some("kB") {
            return None;
        }
        *slot = Some(k.checked_mul(1024)?);
    }
    let t = total?;
    Some((t.checked_sub(avail?)?, t))
}
struct Reading {
    row: Process,
    start: u64,
    ticks: u64,
}
fn decode_stat(bytes: &[u8], pid: u32, page: u64) -> Option<Reading> {
    // comm may contain parens/non-UTF8; fields begin after its final ')'.
    let a = bytes.iter().position(|b| *b == b'(')?;
    let b = bytes.iter().rposition(|b| *b == b')')?;
    if a >= b
        || std::str::from_utf8(&bytes[..a])
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()?
            != pid
    {
        return None;
    }
    let mut tail = std::str::from_utf8(&bytes[b + 1..])
        .ok()?
        .split_ascii_whitespace();
    let u: u64 = tail.nth(11)?.parse().ok()?;
    let s: u64 = tail.next()?.parse().ok()?;
    let start = tail.nth(6)?.parse().ok()?;
    let pages: u64 = tail.nth(1)?.parse().ok()?;
    let raw = String::from_utf8_lossy(&bytes[a + 1..b]);
    let name: String = raw
        .chars()
        .take(32)
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .collect();
    Some(Reading {
        row: Process {
            pid,
            name,
            cpu: None,
            rss: pages.checked_mul(page)?,
        },
        start,
        ticks: u.checked_add(s)?,
    })
}
fn gpu(dir: &Path) -> Option<(u8, (u32, u64, u64))> {
    let mut cards: Vec<_> = fs::read_dir(dir)
        .ok()?
        .take(256)
        .filter_map(Result::ok)
        .filter_map(|e| {
            let n = e.file_name();
            let s = n.to_str()?.strip_prefix("card")?.parse::<u32>().ok()?;
            Some((s, e.path()))
        })
        .collect();
    cards.sort_by_key(|c| c.0);
    cards.into_iter().find_map(|(n, c)| {
        let file = fs::File::open(c.join("device/gpu_busy_percent")).ok()?;
        let md = file.metadata().ok()?;
        let mut b = Vec::with_capacity(32);
        file.take(32).read_to_end(&mut b).ok()?;
        std::str::from_utf8(&b)
            .ok()?
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|&x| x <= 100)
            .map(|v| (v, (n, md.dev(), md.ino())))
    })
}
impl Collector {
    pub fn sample(&mut self) -> Snapshot {
        // POSIX page size is a runtime constant, not necessarily 4096.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        self.collect_from(
            Path::new("/proc"),
            Path::new("/sys/class/drm"),
            u64::try_from(page).ok(),
        )
    }
    fn collect_from(&mut self, procs: &Path, drm: &Path, page: Option<u64>) -> Snapshot {
        self.collect_at(procs, drm, page, crate::history::now())
    }
    fn collect_at(
        &mut self,
        procs: &Path,
        drm: &Path,
        page: Option<u64>,
        observed: Option<Duration>,
    ) -> Snapshot {
        let begin = Instant::now();
        let prior = std::mem::replace(&mut self.observed, observed);
        let timely = observed
            .zip(prior)
            .and_then(|(now, old)| now.checked_sub(old))
            .is_some_and(|elapsed| {
                !elapsed.is_zero() && elapsed <= crate::history::MAX_CPU_INTERVAL
            });

        let curr = read(&procs.join("stat"), 1024).and_then(|b| cpu_line(&b));
        let prev = std::mem::replace(&mut self.cpu, curr);
        let d = curr
            .zip(prev)
            .filter(|_| timely)
            .and_then(|(new, old)| Some((new.0.checked_sub(old.0)?, new.1.checked_sub(old.1)?)))
            .filter(|&(total, idle)| total > 0 && idle <= total);
        let memory = read(&procs.join("meminfo"), 16_384).and_then(|b| ram(&b));
        let gpu = gpu(drm);
        let mut snap = Snapshot {
            observed,
            gpu_source: gpu.map(|v| v.1),
            cpu: d.map(|(t, i)| 100. * (t - i) as f64 / t as f64),
            ram_used: memory.map(|m| m.0),
            ram_total: memory.map(|m| m.1),
            gpu: gpu.map(|v| v.0),
            ..Default::default()
        };
        let mut next = HashMap::new();
        if let (Ok(entries), Some(page)) = (fs::read_dir(procs), page.filter(|&p| p > 0)) {
            let mut attempted = 0;
            for (i, entry) in entries.enumerate() {
                if i >= MAX_DIRENTS || attempted >= MAX_PROCESSES || begin.elapsed() > MAX_READ_TIME
                {
                    snap.limited = true;
                    break;
                }
                let Ok(e) = entry else {
                    snap.limited = true;
                    continue;
                };
                let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                    continue;
                };
                attempted += 1;
                let Some(mut r) =
                    read(&e.path().join("stat"), 4096).and_then(|b| decode_stat(&b, pid, page))
                else {
                    continue;
                };
                if let Some(&(_, ticks)) =
                    self.ticks.get(&pid).filter(|(start, _)| *start == r.start)
                {
                    r.row.cpu = r
                        .ticks
                        .checked_sub(ticks)
                        .zip(d)
                        .filter(|(n, (total, _))| n <= total)
                        .map(|(n, (total, _))| 100. * n as f64 / total as f64);
                }
                next.insert(pid, (r.start, r.ticks));
                snap.rows.push(r.row);
            }
        } else {
            snap.limited = true;
        }
        self.ticks = next;
        snap
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn stat(pid: u32, comm: &str, utime: u64, start: u64, rss: u64) -> String {
        format!(
            "{pid} ({comm}) S 1 1 1 0 -1 0 0 0 0 0 {utime} 2 0 0 20 0 1 0 {start} 500000 {rss}\n"
        )
    }
    #[test]
    fn real_units_delta_pid_reuse_and_absent_counters() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir(p.join("20")).unwrap();
        fs::write(p.join("stat"), "cpu 100 0 10 90 0 0 0 0 100 0\n").unwrap();
        fs::write(
            p.join("meminfo"),
            "MemTotal: 1000 kB\nMemFree: 30 kB\nMemAvailable: 400 kB\n",
        )
        .unwrap();
        fs::write(p.join("20/stat"), stat(20, "(a b)", 10, 70, 5)).unwrap();
        let mut c = Collector::default();
        let x = c.collect_from(p, p, Some(8192));
        assert_eq!((x.cpu, x.gpu), (None, None));
        assert_eq!(x.ram_used, Some(614400));
        assert_eq!(x.rows[0].name, "(a b)");
        assert_eq!(x.rows[0].rss, 40960);
        fs::write(p.join("stat"), "cpu 110 0 10 100 0 0 0 0 110 0\n").unwrap();
        fs::write(p.join("20/stat"), stat(20, "b", 14, 70, 5)).unwrap();
        let y = c.collect_from(p, p, Some(8192));
        assert_eq!(y.cpu, Some(50.));
        assert_eq!(y.rows[0].cpu, Some(20.));
        fs::write(p.join("stat"), "cpu 120 0 10 110 0 0 0 0\n").unwrap();
        fs::write(p.join("20/stat"), stat(20, "other", 20, 71, 5)).unwrap();
        assert!(c.collect_from(p, p, Some(8192)).rows[0].cpu.is_none());
    }
    #[test]
    fn pause_invalidates_both_cpu_deltas_but_not_instantaneous_ram_or_gpu() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        fs::create_dir(p.join("42")).unwrap();
        fs::create_dir_all(p.join("card0/device")).unwrap();
        fs::write(p.join("card0/device/gpu_busy_percent"), "0").unwrap();
        fs::write(p.join("meminfo"), "MemTotal: 42 kB\nMemAvailable: 12 kB\n").unwrap();
        let mut c = Collector::default();
        for (i, (when, valid)) in [(0, false), (2, true), (12, false), (14, true)]
            .into_iter()
            .enumerate()
        {
            fs::write(
                p.join("stat"),
                format!("cpu {} 0 0 {} 0 0 0 0\n", 100 + 10 * i, 100 + 10 * i),
            )
            .unwrap();
            fs::write(p.join("42/stat"), stat(42, "sample", 10 + i as u64, 50, 3)).unwrap();
            let snap = c.collect_at(p, p, Some(4096), Some(Duration::from_secs(when)));
            assert_eq!(
                (snap.cpu.is_some(), snap.rows[0].cpu.is_some()),
                (valid, valid)
            );
            assert_eq!(
                (snap.ram_used, snap.gpu, snap.rows[0].rss),
                (Some(30720), Some(0), 12288)
            );
        }
    }
    #[test]
    fn no_fabricated_memory_or_gpu() {
        assert_eq!(ram(b"MemTotal: 44 kB"), None);
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("card0/device");
        fs::create_dir_all(&dir).unwrap();
        for (value, expected) in [
            ("47", Some(47)),
            ("255", None),
            ("-1", None),
            ("unknown", None),
        ] {
            fs::write(dir.join("gpu_busy_percent"), value).unwrap();
            assert_eq!(gpu(d.path()).map(|g| g.0), expected);
        }
    }
    #[test]
    fn local_aggregate_sample_without_publishing_processes() {
        let mut c = Collector::default();
        let _ = c.sample();
        std::thread::sleep(Duration::from_millis(100));
        let s = c.sample();
        assert!(s.cpu.is_some());
        assert!(s.ram_total.is_some_and(|v| v > 0));
        assert!(!s.rows.is_empty());
    }
}
