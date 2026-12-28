use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use sysora_telemetry::lossy_f64;

use super::stat::Stat;

#[derive(Debug, Default)]
pub(crate) struct Interner {
    texts: HashSet<Arc<str>>,
}

impl Interner {
    pub(crate) fn intern(&mut self, text: &str) -> Arc<str> {
        if let Some(found) = self.texts.get(text) {
            return Arc::clone(found);
        }
        let shared: Arc<str> = Arc::from(text);
        self.texts.insert(Arc::clone(&shared));
        shared
    }

    pub(crate) fn prune(&mut self) {
        self.texts.retain(|text| Arc::strong_count(text) > 1);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.texts.len()
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Units {
    pub(crate) ticks_per_second: u64,
    pub(crate) page_bytes: u64,
    pub(crate) window: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IoCounters {
    pub(crate) read: u64,
    pub(crate) write: u64,
    pub(crate) at: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IoRates {
    pub(crate) read: f64,
    pub(crate) write: f64,
}

#[derive(Debug)]
pub(crate) struct Tracked {
    pub(crate) start: u64,
    pub(crate) name: Arc<str>,
    pub(crate) cpu_ticks: u64,
    pub(crate) observed: Duration,
    pub(crate) rss: u64,
    pub(crate) threads: u32,
    pub(crate) cores: Option<f64>,
    pub(crate) growth: Option<f64>,
    pub(crate) cgroup: Option<Arc<str>>,
    pub(crate) cgroup_age: u32,
    pub(crate) net: Option<u64>,
    pub(crate) mnt: Option<u64>,
    pub(crate) namespaces_read: bool,
    pub(crate) io: Option<IoCounters>,
    pub(crate) io_rates: Option<IoRates>,
    pub(crate) fds: Option<u32>,
    pub(crate) pss: Option<u64>,
    pub(crate) examined: u64,
    pub(crate) detailed: u64,
    pub(crate) weighed: u64,
    pub(crate) pss_resume: u64,
}

pub(crate) fn cpu_cores(delta_ticks: u64, ticks_per_second: u64, seconds: f64) -> Option<f64> {
    if ticks_per_second == 0 || seconds <= 0.0 {
        return None;
    }
    Some(lossy_f64(delta_ticks) / lossy_f64(ticks_per_second) / seconds)
}

pub(crate) fn smooth(previous: Option<f64>, instant: f64, seconds: f64, window: Duration) -> f64 {
    let Some(previous) = previous else { return instant };
    let weight = 1.0 - (-seconds / window.as_secs_f64().max(f64::MIN_POSITIVE)).exp();
    previous + weight * (instant - previous)
}

impl Tracked {
    pub(crate) fn first(
        stat: &Stat,
        name: Arc<str>,
        now: Duration,
        units: &Units,
        pass: u64,
    ) -> Self {
        Self {
            start: stat.start_ticks,
            name,
            cpu_ticks: stat.cpu_ticks,
            observed: now,
            rss: stat.rss_pages.saturating_mul(units.page_bytes),
            threads: stat.threads,
            cores: None,
            growth: None,
            cgroup: None,
            cgroup_age: 0,
            net: None,
            mnt: None,
            namespaces_read: false,
            io: None,
            io_rates: None,
            fds: None,
            pss: None,
            examined: pass,
            detailed: 0,
            weighed: 0,
            pss_resume: 0,
        }
    }

    pub(crate) fn advance(&mut self, stat: &Stat, name: Arc<str>, now: Duration, units: &Units) {
        let seconds = now.saturating_sub(self.observed).as_secs_f64();
        let rss = stat.rss_pages.saturating_mul(units.page_bytes);
        self.cores = stat
            .cpu_ticks
            .checked_sub(self.cpu_ticks)
            .and_then(|delta| cpu_cores(delta, units.ticks_per_second, seconds));
        if seconds > 0.0 {
            let instant = (lossy_f64(rss) - lossy_f64(self.rss)) / seconds;
            self.growth = Some(smooth(self.growth, instant, seconds, units.window));
        }
        self.name = name;
        self.cpu_ticks = stat.cpu_ticks;
        self.observed = now;
        self.rss = rss;
        self.threads = stat.threads;
    }

    pub(crate) fn observe_io(&mut self, read: u64, write: u64, now: Duration) {
        let rates = self.io.and_then(|previous| {
            let seconds = now.saturating_sub(previous.at).as_secs_f64();
            if seconds <= 0.0 {
                return None;
            }
            let read = read.checked_sub(previous.read)?;
            let write = write.checked_sub(previous.write)?;
            Some(IoRates { read: lossy_f64(read) / seconds, write: lossy_f64(write) / seconds })
        });
        self.io_rates = rates;
        self.io = Some(IoCounters { read, write, at: now });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Interner, IoRates, Tracked, Units, cpu_cores, smooth};
    use crate::scan::stat::Stat;

    const UNITS: Units =
        Units { ticks_per_second: 100, page_bytes: 4_096, window: Duration::from_secs(300) };

    fn stat(cpu: u64, rss_pages: u64) -> Stat {
        Stat {
            pid: 7,
            comm: "w".into(),
            state: 'S',
            parent: 1,
            cpu_ticks: cpu,
            threads: 2,
            start_ticks: 500,
            rss_pages,
        }
    }

    fn tracked(cpu: u64, rss_pages: u64, now: u64) -> Tracked {
        Tracked::first(&stat(cpu, rss_pages), "w".into(), Duration::from_secs(now), &UNITS, 1)
    }

    #[test]
    fn the_first_observation_has_no_rates() {
        let entry = tracked(100, 10, 0);
        assert_eq!(entry.cores, None);
        assert_eq!(entry.growth, None);
        assert_eq!(entry.rss, 40_960);
    }

    #[test]
    fn cpu_is_cpu_seconds_per_wall_second() {
        let mut entry = tracked(100, 10, 0);
        entry.advance(&stat(600, 10), "w".into(), Duration::from_secs(10), &UNITS);
        let cores = entry.cores.unwrap();
        assert!((cores - 0.5).abs() < 1e-9, "{cores}");
    }

    #[test]
    fn a_cpu_counter_that_goes_backwards_or_a_zero_interval_gives_no_rate() {
        let mut entry = tracked(500, 10, 0);
        entry.advance(&stat(100, 10), "w".into(), Duration::from_secs(10), &UNITS);
        assert_eq!(entry.cores, None);
        entry.advance(&stat(900, 10), "w".into(), Duration::from_secs(10), &UNITS);
        assert_eq!(entry.cores, None);
        assert_eq!(cpu_cores(10, 0, 1.0), None);
        assert_eq!(cpu_cores(10, 100, 0.0), None);
    }

    #[test]
    fn growth_starts_at_the_instant_rate_and_then_smooths_towards_new_rates() {
        let mut entry = tracked(0, 100, 0);
        entry.advance(&stat(0, 200), "w".into(), Duration::from_secs(10), &UNITS);
        let first = entry.growth.unwrap();
        assert!((first - 40_960.0).abs() < 1e-6, "{first}");
        entry.advance(&stat(0, 200), "w".into(), Duration::from_secs(20), &UNITS);
        let second = entry.growth.unwrap();
        assert!(second > 0.0 && second < first, "{second}");
        let weight = 1.0 - (-10.0_f64 / 300.0).exp();
        assert!((second - first * (1.0 - weight)).abs() < 1e-6);
    }

    #[test]
    fn shrinking_memory_is_negative_growth() {
        let mut entry = tracked(0, 200, 0);
        entry.advance(&stat(0, 100), "w".into(), Duration::from_secs(10), &UNITS);
        assert!(entry.growth.unwrap() < 0.0);
    }

    #[test]
    fn smoothing_moves_a_fraction_of_the_way_per_time_constant() {
        let value = smooth(Some(0.0), 100.0, 300.0, Duration::from_secs(300));
        assert!((value - 100.0 * (1.0 - (-1.0_f64).exp())).abs() < 1e-9);
        assert!((smooth(None, 5.0, 10.0, Duration::from_secs(300)) - 5.0).abs() < f64::EPSILON);
        assert!((smooth(Some(3.0), 3.0, 10.0, Duration::from_secs(300)) - 3.0).abs() < 1e-12);
    }

    #[test]
    fn io_rates_need_two_observations_and_ignore_counter_resets() {
        let mut entry = tracked(0, 1, 0);
        entry.observe_io(1_000, 2_000, Duration::from_secs(0));
        assert_eq!(entry.io_rates, None);
        entry.observe_io(11_000, 2_500, Duration::from_secs(10));
        assert_eq!(entry.io_rates, Some(IoRates { read: 1_000.0, write: 50.0 }));
        entry.observe_io(100, 100, Duration::from_secs(20));
        assert_eq!(entry.io_rates, None);
        entry.observe_io(200, 200, Duration::from_secs(20));
        assert_eq!(entry.io_rates, None);
    }

    #[test]
    fn interned_texts_are_shared_and_pruned_when_unused() {
        let mut interner = Interner::default();
        let first = interner.intern("/system.slice/a.service");
        let second = interner.intern("/system.slice/a.service");
        assert!(std::sync::Arc::ptr_eq(&first, &second));
        assert_eq!(interner.len(), 1);
        interner.prune();
        assert_eq!(interner.len(), 1);
        drop((first, second));
        interner.prune();
        assert_eq!(interner.len(), 0);
    }
}
