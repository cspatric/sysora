use std::fs;
use std::path::Path;

use rustix::param::{clock_ticks_per_second, page_size};
use sysora_telemetry::{
    CapabilityState, Labels, Reason, ReasonCode, Sample, count_as_f64, lossy_f64,
};

use crate::buffer::SampleBuffer;
use crate::metric::{AGENT_CPU_PERCENT, AGENT_MEMORY_RSS_BYTES, AGENT_OPEN_FILES, AGENT_THREADS};
use crate::parse::{colon_pairs, parse_number, read_noted, read_text};
use crate::{CollectContext, CollectError, Collector, RateTracker};

pub(crate) fn resident_bytes(path: &Path, text: &str) -> Result<u64, CollectError> {
    let resident = text
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| CollectError::parse(path, "the resident page count is missing"))?;
    let pages: u64 = parse_number(path, "the resident page count", resident)?;
    let page_bytes = u64::try_from(page_size()).unwrap_or(u64::MAX);
    Ok(pages.saturating_mul(page_bytes))
}

pub(crate) fn cpu_ticks(path: &Path, text: &str) -> Result<u64, CollectError> {
    let (_, after_command) = text
        .rsplit_once(')')
        .ok_or_else(|| CollectError::parse(path, "the command name is not closed"))?;
    let fields: Vec<&str> = after_command.split_whitespace().collect();
    let field = |index: usize, name: &str| -> Result<u64, CollectError> {
        let token = fields
            .get(index)
            .ok_or_else(|| CollectError::parse(path, format!("{name} is missing")))?;
        parse_number(path, name, token)
    };
    Ok(field(11, "utime")?.saturating_add(field(12, "stime")?))
}

fn thread_count(text: &str) -> Option<u64> {
    colon_pairs(text).find(|(key, _)| *key == "Threads").and_then(|(_, value)| value.parse().ok())
}

#[derive(Clone, Debug, Default)]
pub struct ProcessCollector {
    rates: RateTracker,
}

impl ProcessCollector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Collector for ProcessCollector {
    fn name(&self) -> &'static str {
        "process"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let statm = context.paths.proc_path("self/statm");
        let stat = context.paths.proc_path("self/stat");
        let rss = resident_bytes(&statm, &read_text(&statm)?)?;
        let ticks = cpu_ticks(&stat, &read_text(&stat)?)?;
        let mut buffer = SampleBuffer::new(context.at);
        buffer.count(&AGENT_MEMORY_RSS_BYTES, rss);
        let unlabeled = Labels::new();
        let step = self.rates.rate("cpu_ticks", ticks, context.elapsed);
        let rate = context.settle(&AGENT_CPU_PERCENT, &unlabeled, step);
        match (clock_ticks_per_second(), rate) {
            (0, _) => context.notes().signal(
                &AGENT_CPU_PERCENT,
                &unlabeled,
                CapabilityState::Unsupported,
                Reason::new(
                    ReasonCode::NotPresent,
                    "the kernel did not report the clock tick rate",
                ),
            ),
            (ticks_per_second, Some(rate)) => {
                buffer.gauge(&AGENT_CPU_PERCENT, rate / lossy_f64(ticks_per_second) * 100.0);
            }
            (_, None) => {}
        }
        let status = context.paths.proc_path("self/status");
        if let Some(threads) = read_noted(context, &status, &AGENT_THREADS, &unlabeled)?
            .as_deref()
            .and_then(thread_count)
        {
            buffer.count(&AGENT_THREADS, threads);
        }
        if let Ok(entries) = fs::read_dir(context.paths.proc_path("self/fd")) {
            let own_listing_descriptor = 1;
            buffer.gauge(
                &AGENT_OPEN_FILES,
                count_as_f64(entries.count().saturating_sub(own_listing_descriptor)),
            );
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use rustix::param::{clock_ticks_per_second, page_size};

    use super::{ProcessCollector, cpu_ticks, thread_count};
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, value};

    fn stat(utime: u64, stime: u64) -> String {
        format!(
            "1234 (my (odd) agent) S 1 1234 1234 0 -1 4194560 500 0 0 0 {utime} {stime} 0 0 \
             20 0 8 0 100 1000000 1000 18446744073709551615\n"
        )
    }

    #[test]
    fn the_command_name_may_contain_spaces_and_parentheses() {
        let ticks = cpu_ticks(std::path::Path::new("/proc/self/stat"), &stat(700, 300)).unwrap();
        assert_eq!(ticks, 1000);
    }

    #[test]
    fn threads_come_from_the_status_file() {
        assert_eq!(thread_count("Name:\tsysora\nThreads:\t4\nVmRSS:\t100 kB\n"), Some(4));
        assert_eq!(thread_count("Name:\tsysora\n"), None);
    }

    #[test]
    fn reports_memory_files_and_threads() {
        let host = FakeHost::new();
        host.proc("self/statm", "5000 1000 200 50 0 800 0\n")
            .proc("self/stat", &stat(10, 5))
            .proc("self/status", "Name:\tsysora\nThreads:\t6\n")
            .proc("self/fd/0", "")
            .proc("self/fd/1", "")
            .proc("self/fd/2", "")
            .proc("self/fd/3", "");
        let samples = ProcessCollector::new().collect(&host.context(0)).unwrap();
        let page = u32::try_from(page_size()).unwrap();
        assert_close(value(&samples, "agent.memory_rss_bytes"), 1000.0 * f64::from(page));
        assert_close(value(&samples, "agent.threads"), 6.0);
        assert_close(value(&samples, "agent.open_files"), 3.0);
        assert!(!has(&samples, "agent.cpu_percent"));
    }

    #[test]
    fn the_descriptor_that_lists_the_directory_is_not_counted() {
        let host = FakeHost::new();
        host.proc("self/statm", "5000 1000 200 50 0 800 0\n")
            .proc("self/stat", &stat(1, 1))
            .proc("self/fd/0", "");
        let samples = ProcessCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "agent.open_files"), 0.0);
    }

    #[test]
    fn the_cpu_percentage_is_cpu_seconds_per_wall_second() {
        let host = FakeHost::new();
        let mut collector = ProcessCollector::new();
        host.proc("self/statm", "5000 1000 200 50 0 800 0\n").proc("self/stat", &stat(100, 50));
        collector.collect(&host.context(0)).unwrap();
        let busy_ticks = clock_ticks_per_second() * 5;
        host.proc("self/stat", &stat(100 + busy_ticks, 50));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value(&samples, "agent.cpu_percent"), 50.0);
    }

    #[test]
    fn optional_files_may_be_missing() {
        let host = FakeHost::new();
        host.proc("self/statm", "5000 1000 200 50 0 800 0\n").proc("self/stat", &stat(1, 1));
        let samples = ProcessCollector::new().collect(&host.context(0)).unwrap();
        assert!(has(&samples, "agent.memory_rss_bytes"));
        assert!(!has(&samples, "agent.threads"));
        assert!(!has(&samples, "agent.open_files"));
    }

    #[test]
    fn malformed_files_are_parse_errors() {
        let host = FakeHost::new();
        host.proc("self/statm", "5000\n").proc("self/stat", &stat(1, 1));
        assert!(!ProcessCollector::new().collect(&host.context(0)).unwrap_err().is_unavailable());
        host.proc("self/statm", "5000 1000\n").proc("self/stat", "1234 (agent S 1\n");
        assert!(ProcessCollector::new().collect(&host.context(0)).is_err());
        host.proc("self/stat", "1234 (agent) S 1 2\n");
        assert!(ProcessCollector::new().collect(&host.context(0)).is_err());
    }

    #[test]
    fn missing_core_files_are_unavailable() {
        let host = FakeHost::new();
        assert!(ProcessCollector::new().collect(&host.context(0)).unwrap_err().is_unavailable());
    }
}
