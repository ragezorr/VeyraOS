//! Per-window history of aggregate readings only. No persistence, timer,
//! process names, interpolation, or attempts to reconstruct missed samples.
use crate::metrics::Snapshot;
use std::{collections::VecDeque, time::Duration};
pub(crate) const SPAN: Duration = Duration::from_secs(60);
const CAP: usize = 31; // one real sample per two seconds, endpoints included
pub(crate) const MAX_CPU_INTERVAL: Duration = Duration::from_secs(3);

/// Linux boot-time monotonic clock includes suspend. A failed clock read
/// makes history unavailable rather than inventing an observation time.
pub(crate) fn now() -> Option<Duration> {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes a timespec into valid local storage.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut t) } != 0
        || !(0..1_000_000_000).contains(&t.tv_nsec)
    {
        return None;
    }
    Some(Duration::new(t.tv_sec.try_into().ok()?, t.tv_nsec as u32))
}

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Cpu,
    Ram,
    Gpu,
}
#[derive(Clone, Copy)]
struct Point {
    when: Duration,
    fractions: [Option<f32>; 3],
}
#[derive(Default)]
pub(crate) struct History {
    points: VecDeque<Point>,
    gpu_source: Option<(u32, u64, u64)>,
}
impl History {
    pub(crate) fn record(&mut self, s: &Snapshot) {
        let Some(when) = s.observed else {
            *self = Self::default();
            return;
        };
        if let Some(last) = self.points.back() {
            if when == last.when {
                return;
            }
            if when < last.when {
                *self = Self::default();
            }
        }
        let previous = self.points.back().map(|p| p.when);
        while self.points.front().is_some_and(|p| when - p.when > SPAN) || self.points.len() >= CAP
        {
            self.points.pop_front();
        }
        // DRM enumeration order may change on hotplug/error. Do not combine
        // a different card or a recreated sysfs counter with its predecessor.
        if let Some(source) = s.gpu_source {
            if self.gpu_source.is_some_and(|old| old != source) {
                for point in &mut self.points {
                    point.fractions[2] = None;
                }
            }
            self.gpu_source = Some(source);
        }
        // CPU is a delta over TWO samples, not an instantaneous reading. A
        // long gap's average must not be graphed as a regular two-second load.
        let cpu = previous
            .filter(|p| when - *p <= MAX_CPU_INTERVAL)
            .and(s.cpu)
            .filter(|n| n.is_finite() && (0. ..=100.).contains(n))
            .map(|n| (n / 100.) as f32);
        let ram = s
            .ram_used
            .zip(s.ram_total)
            .filter(|(u, t)| *t > 0 && u <= t)
            .map(|(u, t)| (u as f64 / t as f64) as f32);
        let gpu = s
            .gpu_source
            .and(s.gpu)
            .filter(|&v| v <= 100)
            .map(|v| f32::from(v) / 100.);
        self.points.push_back(Point {
            when,
            fractions: [cpu, ram, gpu],
        });
    }
    pub(crate) fn view(&self, at: Option<Duration>) -> Plot<'_> {
        Plot { history: self, at }
    }
    pub(crate) fn len(&self) -> usize {
        self.points.len()
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Plot<'a> {
    history: &'a History,
    at: Option<Duration>,
}
impl<'a> Plot<'a> {
    /// X is normalized elapsed time in the last minute, not an array index.
    /// Only measured samples appear. The painter must not join their dots.
    pub(crate) fn samples(self, kind: Kind) -> impl Iterator<Item = (f32, f32)> + 'a {
        let end = self.at;
        self.history.points.iter().filter_map(move |p| {
            let age = end?.checked_sub(p.when)?;
            if age > SPAN {
                return None;
            }
            Some((
                1. - age.as_secs_f32() / SPAN.as_secs_f32(),
                p.fractions[kind as usize]?,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(t: u64) -> Duration {
        Duration::from_secs(t)
    }
    fn sample(t: u64, c: Option<f64>, g: Option<u8>) -> Snapshot {
        Snapshot {
            observed: Some(at(t)),
            cpu: c,
            ram_used: Some(4),
            ram_total: Some(8),
            gpu: g,
            gpu_source: g.map(|_| (0, 5, 9)),
            ..Default::default()
        }
    }
    #[test]
    fn starts_empty_and_unknown_is_not_zero() {
        let mut h = History::default();
        assert_eq!(h.view(Some(at(0))).samples(Kind::Ram).count(), 0);
        h.record(&sample(0, Some(70.), None));
        h.record(&sample(2, Some(0.), Some(0)));
        h.record(&sample(4, Some(f64::NAN), None));
        h.record(&sample(6, None, Some(40)));
        let p = h.view(Some(at(6)));
        assert_eq!(
            p.samples(Kind::Cpu).map(|x| x.1).collect::<Vec<_>>(),
            vec![0.]
        );
        assert_eq!(
            p.samples(Kind::Gpu).map(|x| x.1).collect::<Vec<_>>(),
            vec![0., 0.4]
        );
        assert_eq!(p.samples(Kind::Ram).count(), 4);
        assert_eq!(h.view(None).samples(Kind::Ram).count(), 0);
    }
    #[test]
    fn elapsed_time_not_slots_and_suspension_is_a_gap() {
        let mut h = History::default();
        for t in [0, 2, 42, 44] {
            h.record(&sample(t, Some(20.), Some(50)));
        }
        let p = h.view(Some(at(44)));
        let cpu: Vec<_> = p.samples(Kind::Cpu).collect();
        assert_eq!(cpu.len(), 2);
        assert!((cpu[1].0 - cpu[0].0 - 0.7).abs() < 0.001);
        assert_eq!(p.samples(Kind::Ram).count(), 4);
        assert_eq!(h.view(Some(at(105))).samples(Kind::Ram).count(), 0);
        h.record(&sample(200, Some(88.), None));
        assert_eq!(h.len(), 1);
        assert_eq!(h.view(Some(at(200))).samples(Kind::Cpu).count(), 0);
    }
    #[test]
    fn cap_and_source_change_never_join_different_gpu_counters() {
        let mut h = History::default();
        for t in 0..1000 {
            h.record(&sample(t, Some(20.), Some(50)));
        }
        assert_eq!(h.len(), CAP);
        let mut s = sample(1001, Some(15.), Some(80));
        s.gpu_source = Some((1, 5, 17));
        h.record(&s);
        let p = h.view(Some(at(1001)));
        assert_eq!(p.samples(Kind::Gpu).map(|x| x.1).collect::<Vec<_>>(), [0.8]);
        assert_eq!(p.samples(Kind::Ram).count(), CAP);
        h.record(&s);
        assert_eq!(h.len(), CAP);
        s.observed = Some(at(3));
        h.record(&s);
        assert_eq!(h.len(), 1);
        s.observed = None;
        h.record(&s);
        assert_eq!(h.len(), 0);
    }
}
