use sysora_host::HostPaths;
use sysora_telemetry::{CapabilityState, Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::load::parse_loadavg;
use crate::math::percent_of;
use crate::metric::{
    KERNEL_CONNTRACK_PERCENT, KERNEL_FILE_HANDLES_PERCENT, KERNEL_TASKS, KERNEL_TASKS_PERCENT,
};
use crate::parse::{parse_number, read_number, read_optional};
use crate::{CollectContext, CollectError, Collector};

#[derive(Clone, Copy, Debug, Default)]
pub struct LimitsCollector;

impl LimitsCollector {
    pub fn new() -> Self {
        Self
    }
}

fn file_handles(paths: &HostPaths) -> Result<Option<(u64, u64)>, CollectError> {
    let path = paths.proc_path("sys/fs/file-nr");
    let Some(text) = read_optional(&path)? else { return Ok(None) };
    let numbers = text
        .split_whitespace()
        .map(|field| parse_number::<u64>(&path, "a file-nr field", field))
        .collect::<Result<Vec<_>, _>>()?;
    let [allocated, _, maximum] = numbers.as_slice() else {
        return Err(CollectError::parse(&path, "expected three fields"));
    };
    Ok(Some((*allocated, *maximum)))
}

fn is_unlimited(maximum: u64) -> bool {
    maximum >= i64::MAX.unsigned_abs()
}

fn conntrack(paths: &HostPaths) -> Result<Option<f64>, CollectError> {
    let count = read_number(&paths.proc_path("sys/net/netfilter/nf_conntrack_count"))?;
    let maximum = read_number(&paths.proc_path("sys/net/netfilter/nf_conntrack_max"))?;
    Ok(count.zip(maximum).and_then(|(count, maximum)| percent_of(count, maximum)))
}

fn total_tasks(paths: &HostPaths) -> Result<Option<u64>, CollectError> {
    let path = paths.proc_path("loadavg");
    let Some(text) = read_optional(&path)? else { return Ok(None) };
    Ok(parse_loadavg(&path, &text)?.total_tasks)
}

fn task_limit(paths: &HostPaths) -> Result<Option<u64>, CollectError> {
    let pid_max = read_number(&paths.proc_path("sys/kernel/pid_max"))?;
    let threads_max = read_number(&paths.proc_path("sys/kernel/threads-max"))?;
    Ok([pid_max, threads_max].into_iter().flatten().min())
}

impl Collector for LimitsCollector {
    fn name(&self) -> &'static str {
        "limits"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let paths = context.paths;
        let mut buffer = SampleBuffer::new(context.at);
        let mut readable = 0_usize;
        if let Some((allocated, maximum)) = file_handles(paths)? {
            readable += 1;
            if is_unlimited(maximum) {
                let reason = Reason::new(
                    ReasonCode::NotPresent,
                    "fs.file-max is unlimited, so the file table has no fill level",
                );
                let metric = &KERNEL_FILE_HANDLES_PERCENT;
                let state = CapabilityState::Unsupported;
                context.notes().signal(metric, &Labels::new(), state, reason);
            } else if let Some(percent) = percent_of(allocated, maximum) {
                buffer.gauge(&KERNEL_FILE_HANDLES_PERCENT, percent);
            }
        }
        if let Some(percent) = conntrack(paths)? {
            readable += 1;
            buffer.gauge(&KERNEL_CONNTRACK_PERCENT, percent);
        }
        if let Some(tasks) = total_tasks(paths)? {
            readable += 1;
            buffer.count(&KERNEL_TASKS, tasks);
            if let Some(percent) = task_limit(paths)?.and_then(|limit| percent_of(tasks, limit)) {
                buffer.gauge(&KERNEL_TASKS_PERCENT, percent);
            }
        }
        if readable == 0 {
            return Err(CollectError::Unsupported("no kernel limit source is readable".to_owned()));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::CapabilityState;

    use super::LimitsCollector;
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, signals, value};

    fn host() -> FakeHost {
        let host = FakeHost::new();
        host.proc("sys/fs/file-nr", "1000\t0\t4000\n")
            .proc("sys/net/netfilter/nf_conntrack_count", "250\n")
            .proc("sys/net/netfilter/nf_conntrack_max", "1000\n")
            .proc("loadavg", "0.1 0.2 0.3 2/500 77\n")
            .proc("sys/kernel/pid_max", "4194304\n")
            .proc("sys/kernel/threads-max", "1000\n");
        host
    }

    #[test]
    fn an_unlimited_file_table_has_no_fill_level_and_says_so() {
        let host = host();
        host.proc("sys/fs/file-nr", "1000\t0\t9223372036854775807\n");
        let context = host.context(0);
        let samples = LimitsCollector::new().collect(&context).unwrap();
        assert!(!has(&samples, "kernel.file_handles_percent"));
        assert_close(value(&samples, "kernel.tasks"), 500.0);
        assert_eq!(
            signals(&context),
            [("kernel.file_handles_percent".to_owned(), CapabilityState::Unsupported)]
        );
    }

    #[test]
    fn reports_how_close_the_kernel_is_to_its_limits() {
        let samples = LimitsCollector::new().collect(&host().context(0)).unwrap();
        assert_close(value(&samples, "kernel.file_handles_percent"), 25.0);
        assert_close(value(&samples, "kernel.conntrack_percent"), 25.0);
        assert_close(value(&samples, "kernel.tasks"), 500.0);
        assert_close(value(&samples, "kernel.tasks_percent"), 50.0);
    }

    #[test]
    fn the_task_limit_is_the_smaller_of_pid_max_and_threads_max() {
        let host = host();
        host.proc("sys/kernel/pid_max", "250\n");
        let samples = LimitsCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "kernel.tasks_percent"), 200.0);
    }

    #[test]
    fn hosts_without_conntrack_skip_it() {
        let host = FakeHost::new();
        host.proc("sys/fs/file-nr", "10 0 100\n");
        let samples = LimitsCollector::new().collect(&host.context(0)).unwrap();
        assert!(!has(&samples, "kernel.conntrack_percent"));
        assert_close(value(&samples, "kernel.file_handles_percent"), 10.0);
    }

    #[test]
    fn tasks_without_a_limit_have_no_percentage() {
        let host = FakeHost::new();
        host.proc("loadavg", "0.1 0.2 0.3 2/500 77\n");
        let samples = LimitsCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "kernel.tasks"), 500.0);
        assert!(!has(&samples, "kernel.tasks_percent"));
    }

    #[test]
    fn no_readable_source_means_unavailable() {
        let host = FakeHost::new();
        let error = LimitsCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn malformed_sources_are_parse_errors() {
        let host = FakeHost::new();
        host.proc("sys/fs/file-nr", "1 2\n");
        assert!(!LimitsCollector::new().collect(&host.context(0)).unwrap_err().is_unavailable());
        host.proc("sys/fs/file-nr", "a b c\n");
        assert!(LimitsCollector::new().collect(&host.context(0)).is_err());
    }
}
