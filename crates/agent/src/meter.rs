use std::time::Duration;

use sysora_collectors::own;
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;
use tracing::warn;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Usage {
    pub(crate) cpu_seconds: Option<f64>,
    pub(crate) wall: Duration,
    pub(crate) rss_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    at: Timestamp,
    cpu_seconds: f64,
}

#[derive(Debug)]
pub(crate) struct SelfMeter {
    paths: HostPaths,
    mark: Option<Mark>,
    cpu_failing: bool,
    memory_failing: bool,
}

impl SelfMeter {
    pub(crate) fn new(paths: HostPaths) -> Self {
        Self { paths, mark: None, cpu_failing: false, memory_failing: false }
    }

    pub(crate) fn read(&mut self, at: Timestamp) -> Usage {
        let cpu = match own::cpu_seconds(&self.paths) {
            Ok(seconds) => {
                self.cpu_failing = false;
                Some(seconds)
            }
            Err(error) => {
                if !self.cpu_failing {
                    warn!(%error, "the agent cannot measure its own CPU time, the governor ignores CPU");
                    self.cpu_failing = true;
                }
                None
            }
        };
        let rss_bytes = match own::resident_memory(&self.paths) {
            Ok(bytes) => {
                self.memory_failing = false;
                Some(bytes)
            }
            Err(error) => {
                if !self.memory_failing {
                    warn!(%error, "the agent cannot measure its own memory, the governor ignores memory");
                    self.memory_failing = true;
                }
                None
            }
        };
        let previous = self.mark;
        self.mark = cpu.map(|cpu_seconds| Mark { at, cpu_seconds });
        let (cpu_seconds, wall) = match (previous, self.mark) {
            (Some(before), Some(now))
                if now.at > before.at && now.cpu_seconds >= before.cpu_seconds =>
            {
                (Some(now.cpu_seconds - before.cpu_seconds), now.at.duration_since(before.at))
            }
            _ => (None, Duration::ZERO),
        };
        Usage { cpu_seconds, wall, rss_bytes }
    }

    pub(crate) fn measures_cpu(&self) -> bool {
        !self.cpu_failing
    }

    pub(crate) fn measures_memory(&self) -> bool {
        !self.memory_failing
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use rustix::param::{clock_ticks_per_second, page_size};
    use sysora_host::HostPaths;
    use sysora_telemetry::Timestamp;

    use super::SelfMeter;

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    fn write(root: &tempfile::TempDir, cpu_seconds: u64, pages: u64) {
        let dir = root.path().join("proc/self");
        fs::create_dir_all(&dir).unwrap();
        let ticks = cpu_seconds * clock_ticks_per_second();
        fs::write(
            dir.join("stat"),
            format!("1 (sysora) S 0 0 0 0 0 0 0 0 0 0 {ticks} 0 0 0 0 0 0 0 0 0 0 0\n"),
        )
        .unwrap();
        fs::write(dir.join("statm"), format!("100 {pages} 0 0 0 0 0\n")).unwrap();
    }

    #[test]
    fn the_first_reading_has_no_cpu_because_it_has_nothing_to_subtract() {
        let root = tempfile::tempdir().unwrap();
        write(&root, 5, 200);
        let mut meter = SelfMeter::new(HostPaths::under(root.path()));
        let usage = meter.read(at(100));
        assert_eq!(usage.cpu_seconds, None);
        assert_eq!(usage.wall, Duration::ZERO);
        assert_eq!(usage.rss_bytes, Some(200 * u64::try_from(page_size()).unwrap()));
    }

    #[test]
    fn later_readings_report_the_cpu_spent_and_the_time_it_took() {
        let root = tempfile::tempdir().unwrap();
        write(&root, 5, 200);
        let mut meter = SelfMeter::new(HostPaths::under(root.path()));
        meter.read(at(100));
        write(&root, 7, 300);
        let usage = meter.read(at(110));
        assert_eq!(usage.cpu_seconds, Some(2.0));
        assert_eq!(usage.wall, Duration::from_secs(10));
        assert_eq!(usage.rss_bytes, Some(300 * u64::try_from(page_size()).unwrap()));
    }

    #[test]
    fn a_clock_that_went_backwards_yields_no_cpu_figure_for_that_round() {
        let root = tempfile::tempdir().unwrap();
        write(&root, 5, 200);
        let mut meter = SelfMeter::new(HostPaths::under(root.path()));
        meter.read(at(100));
        write(&root, 6, 200);
        let usage = meter.read(at(90));
        assert_eq!(usage.cpu_seconds, None);
        write(&root, 8, 200);
        assert_eq!(meter.read(at(100)).cpu_seconds, Some(2.0));
    }

    #[test]
    fn a_cpu_counter_that_went_backwards_is_not_read_as_a_negative_use() {
        let root = tempfile::tempdir().unwrap();
        write(&root, 9, 200);
        let mut meter = SelfMeter::new(HostPaths::under(root.path()));
        meter.read(at(100));
        write(&root, 3, 200);
        assert_eq!(meter.read(at(110)).cpu_seconds, None);
    }

    #[test]
    fn an_unreadable_proc_is_reported_as_unknown_and_never_as_zero() {
        let root = tempfile::tempdir().unwrap();
        let mut meter = SelfMeter::new(HostPaths::under(root.path()));
        let usage = meter.read(at(100));
        assert_eq!(usage.cpu_seconds, None);
        assert_eq!(usage.rss_bytes, None);
        assert!(!meter.measures_cpu());
        assert!(!meter.measures_memory());
        write(&root, 1, 10);
        meter.read(at(110));
        assert!(meter.measures_cpu());
        assert!(meter.measures_memory());
    }

    #[test]
    fn memory_can_be_measured_when_cpu_cannot() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("proc/self");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("statm"), "100 50 0 0 0 0 0\n").unwrap();
        let mut meter = SelfMeter::new(HostPaths::under(root.path()));
        let usage = meter.read(at(100));
        assert_eq!(usage.cpu_seconds, None);
        assert!(usage.rss_bytes.is_some());
        assert!(!meter.measures_cpu());
        assert!(meter.measures_memory());
    }
}
