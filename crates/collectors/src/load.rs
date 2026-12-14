use std::path::Path;

use sysora_telemetry::{Labels, Sample, count_as_f64};

use crate::buffer::SampleBuffer;
use crate::metric::{LOAD_1M, LOAD_5M, LOAD_15M, LOAD_PER_CORE_1M};
use crate::parse::{parse_finite, read_noted, read_text};
use crate::{CollectContext, CollectError, Collector};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LoadAverages {
    pub(crate) one: f64,
    pub(crate) five: f64,
    pub(crate) fifteen: f64,
    pub(crate) total_tasks: Option<u64>,
}

pub(crate) fn parse_loadavg(path: &Path, text: &str) -> Result<LoadAverages, CollectError> {
    let mut fields = text.split_whitespace();
    let mut average = |name: &str| -> Result<f64, CollectError> {
        let token =
            fields.next().ok_or_else(|| CollectError::parse(path, format!("{name} is missing")))?;
        let value = parse_finite(path, name, token)?;
        if value < 0.0 {
            return Err(CollectError::parse(path, format!("{name} is negative: {token:?}")));
        }
        Ok(value)
    };
    let one = average("the 1 minute average")?;
    let five = average("the 5 minute average")?;
    let fifteen = average("the 15 minute average")?;
    let total_tasks = fields
        .next()
        .and_then(|tasks| tasks.split_once('/'))
        .and_then(|(_, total)| total.parse().ok());
    Ok(LoadAverages { one, five, fifteen, total_tasks })
}

fn count_cpus(list: &str) -> Option<usize> {
    let mut total = 0_usize;
    for part in list.trim().split(',') {
        let (start, end) = if let Some((start, end)) = part.split_once('-') {
            (start.trim().parse::<usize>().ok()?, end.trim().parse::<usize>().ok()?)
        } else {
            let single = part.trim().parse::<usize>().ok()?;
            (single, single)
        };
        if end < start {
            return None;
        }
        total = total.checked_add(end - start + 1)?;
    }
    (total > 0).then_some(total)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LoadCollector;

impl LoadCollector {
    pub fn new() -> Self {
        Self
    }
}

impl Collector for LoadCollector {
    fn name(&self) -> &'static str {
        "load"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("loadavg");
        let load = parse_loadavg(&path, &read_text(&path)?)?;
        let mut buffer = SampleBuffer::new(context.at);
        buffer.gauge(&LOAD_1M, load.one);
        buffer.gauge(&LOAD_5M, load.five);
        buffer.gauge(&LOAD_15M, load.fifteen);
        let online = context.paths.sys_path("devices/system/cpu/online");
        let cores = read_noted(context, &online, &LOAD_PER_CORE_1M, &Labels::new())?
            .and_then(|list| count_cpus(&list));
        if let Some(cores) = cores {
            buffer.gauge(&LOAD_PER_CORE_1M, load.one / count_as_f64(cores));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{LoadCollector, count_cpus, parse_loadavg};
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, signals, value};

    const LOADAVG: &str = "2.00 1.50 1.00 3/467 12345\n";

    #[test]
    fn averages_that_are_not_finite_or_are_negative_are_rejected() {
        for text in ["inf 1.00 1.00 1/1 1\n", "1.00 NaN 1.00 1/1 1\n", "1.00 1.00 -0.5 1/1 1\n"] {
            assert!(parse_loadavg(Path::new("/proc/loadavg"), text).is_err(), "{text}");
        }
    }

    #[test]
    fn parses_the_averages_and_the_task_count() {
        let load = parse_loadavg(Path::new("/proc/loadavg"), LOADAVG).unwrap();
        assert_close(load.one, 2.0);
        assert_close(load.five, 1.5);
        assert_close(load.fifteen, 1.0);
        assert_eq!(load.total_tasks, Some(467));
    }

    #[test]
    fn the_task_field_is_optional() {
        let load = parse_loadavg(Path::new("/proc/loadavg"), "0.1 0.2 0.3\n").unwrap();
        assert_eq!(load.total_tasks, None);
    }

    #[test]
    fn short_or_malformed_files_are_parse_errors() {
        let path = Path::new("/proc/loadavg");
        assert!(parse_loadavg(path, "0.1 0.2\n").is_err());
        assert!(parse_loadavg(path, "a b c\n").is_err());
        assert!(parse_loadavg(path, "").is_err());
    }

    #[test]
    fn cpu_lists_count_every_core() {
        assert_eq!(count_cpus("0-3\n"), Some(4));
        assert_eq!(count_cpus("0-3,5,7-8"), Some(7));
        assert_eq!(count_cpus("0"), Some(1));
        assert_eq!(count_cpus(""), None);
        assert_eq!(count_cpus("3-1"), None);
        assert_eq!(count_cpus("a-b"), None);
    }

    #[test]
    fn reports_the_averages_and_the_load_per_core() {
        let host = FakeHost::new();
        host.proc("loadavg", LOADAVG).sys("devices/system/cpu/online", "0-3\n");
        let samples = LoadCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "load.1m"), 2.0);
        assert_close(value(&samples, "load.5m"), 1.5);
        assert_close(value(&samples, "load.15m"), 1.0);
        assert_close(value(&samples, "load.per_core_1m"), 0.5);
    }

    #[test]
    fn without_the_online_cpu_list_there_is_no_per_core_series() {
        let host = FakeHost::new();
        host.proc("loadavg", LOADAVG);
        let samples = LoadCollector::new().collect(&host.context(0)).unwrap();
        assert!(!has(&samples, "load.per_core_1m"));
        assert_eq!(samples.len(), 3);
    }

    #[test]
    fn a_denied_cpu_list_is_reported_and_the_averages_survive() {
        let host = FakeHost::new();
        host.proc("loadavg", LOADAVG).sys("devices/system/cpu/online", "0-3\n");
        if !host.deny_sys("devices/system/cpu/online") {
            return;
        }
        let context = host.context(0);
        let samples = LoadCollector::new().collect(&context).unwrap();
        assert!(!has(&samples, "load.per_core_1m"));
        assert_eq!(samples.len(), 3);
        assert_eq!(
            signals(&context),
            [("load.per_core_1m".to_owned(), sysora_telemetry::CapabilityState::Denied)]
        );
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        assert!(LoadCollector::new().collect(&host.context(0)).unwrap_err().is_unavailable());
    }
}
