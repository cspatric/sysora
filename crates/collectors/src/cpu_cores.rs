use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sysora_telemetry::{GapReason, Labels, Metric, Reason, ReasonCode, Sample, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::cpu::{CpuTimes, core_index};
use crate::optional_metric::{
    CPU_BUSIEST_CORE_PERCENT, CPU_CORE_SOFTIRQ_PERCENT, CPU_CORE_STEAL_PERCENT,
    CPU_CORE_USAGE_PERCENT,
};
use crate::parse::read_text;
use crate::sources_metric::CPU_CORE_IOWAIT_PERCENT;
use crate::{CollectContext, CollectError, Collector};

const MAX_TRACKED_CORES: usize = 4096;

const CORE_METRICS: [&Metric; 3] =
    [&CPU_CORE_USAGE_PERCENT, &CPU_CORE_SOFTIRQ_PERCENT, &CPU_CORE_STEAL_PERCENT];

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CpuCoresSettings {
    pub max_cpus: usize,
}

impl Default for CpuCoresSettings {
    fn default() -> Self {
        Self { max_cpus: 32 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CpuCoresCollector {
    settings: CpuCoresSettings,
    previous: BTreeMap<usize, CpuTimes>,
}

impl CpuCoresCollector {
    pub fn new(settings: CpuCoresSettings) -> Self {
        Self { settings, previous: BTreeMap::new() }
    }
}

struct Cores {
    times: BTreeMap<usize, CpuTimes>,
    truncated: bool,
}

fn parse_cores(path: &Path, text: &str) -> Result<Cores, CollectError> {
    let mut times = BTreeMap::new();
    let mut truncated = false;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(index) = fields.next().and_then(core_index) else { continue };
        if times.len() >= MAX_TRACKED_CORES {
            truncated = true;
            break;
        }
        let counters: Vec<&str> = fields.collect();
        times.insert(index, CpuTimes::from_fields(path, &counters)?);
    }
    if times.is_empty() {
        return Err(CollectError::parse(path, "there is no per-cpu line"));
    }
    Ok(Cores { times, truncated })
}

fn shares(delta: CpuTimes) -> Option<[f64; 3]> {
    let total = delta.total();
    if total == 0 {
        return None;
    }
    let share = |part: u64| lossy_f64(part) / lossy_f64(total) * 100.0;
    let idle = delta.idle.saturating_add(delta.iowait);
    Some([share(total.saturating_sub(idle)), share(delta.softirq), share(delta.steal)])
}

fn iowait_share(delta: CpuTimes, now: CpuTimes, earlier: CpuTimes) -> Option<f64> {
    let total = delta.total();
    if total == 0 || now.iowait < earlier.iowait {
        return None;
    }
    Some(lossy_f64(delta.iowait) / lossy_f64(total) * 100.0)
}

impl Collector for CpuCoresCollector {
    fn name(&self) -> &'static str {
        "cpu-cores"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("stat");
        let cores = parse_cores(&path, &read_text(&path)?)?;
        let mut buffer = SampleBuffer::new(context.at);
        let mut busiest: Option<f64> = None;
        let mut interrupted = false;
        let total = cores.times.len();
        let mut previous = std::mem::take(&mut self.previous);
        for (position, (index, times)) in cores.times.iter().enumerate() {
            let labeled = position < self.settings.max_cpus;
            let labels = Labels::single("cpu", index.to_string());
            match previous.remove(index) {
                None => {}
                Some(earlier) => match times.since(earlier) {
                    None => {
                        interrupted = true;
                        if labeled {
                            for metric in CORE_METRICS.iter().chain([&&CPU_CORE_IOWAIT_PERCENT]) {
                                context.notes().interrupt(metric, &labels, GapReason::CounterReset);
                            }
                        }
                    }
                    Some(delta) => {
                        if let Some(values) = shares(delta) {
                            busiest = Some(busiest.map_or(values[0], |top| top.max(values[0])));
                            if labeled {
                                for (metric, value) in CORE_METRICS.iter().zip(values) {
                                    buffer.labeled(metric, &labels, value);
                                }
                                match iowait_share(delta, *times, earlier) {
                                    Some(share) => {
                                        buffer.labeled(&CPU_CORE_IOWAIT_PERCENT, &labels, share);
                                    }
                                    None => context.notes().interrupt(
                                        &CPU_CORE_IOWAIT_PERCENT,
                                        &labels,
                                        GapReason::CounterReset,
                                    ),
                                }
                            }
                        }
                    }
                },
            }
        }
        self.previous = cores.times;
        if interrupted {
            context.notes().interrupt(
                &CPU_BUSIEST_CORE_PERCENT,
                &Labels::new(),
                GapReason::CounterReset,
            );
        } else if let Some(top) = busiest {
            buffer.gauge(&CPU_BUSIEST_CORE_PERCENT, top);
        }
        if cores.truncated {
            context.notes().degrade(Reason::new(
                ReasonCode::Limited,
                format!("only the first {MAX_TRACKED_CORES} per-cpu lines are read"),
            ));
        } else if total > self.settings.max_cpus {
            context.notes().degrade(Reason::new(
                ReasonCode::Limited,
                format!(
                    "{total} cpus are listed and collectors.cpu_cores.max_cpus is {}, so the \
                     per-core series cover the lowest numbered ones; the busiest core covers all",
                    self.settings.max_cpus
                ),
            ));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{GapReason, ReasonCode};

    use super::{CpuCoresCollector, CpuCoresSettings};
    use crate::Collector;
    use crate::testing::{
        FakeHost, assert_close, count, degradations, has, interruptions, value_where,
    };

    fn line(index: usize, times: [u64; 8]) -> String {
        let [user, nice, system, idle, iowait, irq, softirq, steal] = times;
        format!("cpu{index} {user} {nice} {system} {idle} {iowait} {irq} {softirq} {steal} 0 0\n")
    }

    fn stat(cores: &[[u64; 8]]) -> String {
        let mut text = String::from("cpu  1 2 3 4 5 6 7 8 0 0\n");
        for (index, times) in cores.iter().enumerate() {
            text.push_str(&line(index, *times));
        }
        text.push_str("intr 1\nctxt 5\n");
        text
    }

    fn settings(max_cpus: usize) -> CpuCoresSettings {
        CpuCoresSettings { max_cpus }
    }

    #[test]
    fn the_first_round_has_no_percentages() {
        let host = FakeHost::new();
        host.proc("stat", &stat(&[[100, 0, 50, 800, 50, 0, 0, 0]]));
        let samples = CpuCoresCollector::new(settings(8)).collect(&host.context(0)).unwrap();
        assert_eq!(samples, []);
    }

    #[test]
    fn later_rounds_report_exact_shares_for_each_core() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(8));
        host.proc("stat", &stat(&[[100, 0, 50, 800, 50, 0, 0, 0], [10, 0, 10, 900, 0, 0, 0, 0]]));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat(&[[125, 10, 60, 840, 55, 0, 5, 5], [10, 0, 10, 1000, 0, 0, 0, 0]]));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value_where(&samples, "cpu.core_usage_percent", "cpu", "0"), 55.0);
        assert_close(value_where(&samples, "cpu.core_softirq_percent", "cpu", "0"), 5.0);
        assert_close(value_where(&samples, "cpu.core_steal_percent", "cpu", "0"), 5.0);
        assert_close(value_where(&samples, "cpu.core_iowait_percent", "cpu", "0"), 5.0);
        assert_close(value_where(&samples, "cpu.core_iowait_percent", "cpu", "1"), 0.0);
        assert_close(value_where(&samples, "cpu.core_usage_percent", "cpu", "1"), 0.0);
        let busiest: Vec<_> =
            samples.iter().filter(|s| s.metric.name() == "cpu.busiest_core_percent").collect();
        assert_eq!(busiest.len(), 1);
        assert_close(busiest[0].value, 55.0);
    }

    #[test]
    fn the_busiest_core_is_a_series_without_labels() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(8));
        host.proc("stat", &stat(&[[0, 0, 0, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0, 0, 0]]));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat(&[[10, 0, 0, 90, 0, 0, 0, 0], [90, 0, 0, 10, 0, 0, 0, 0]]));
        let samples = collector.collect(&host.context(10)).unwrap();
        let busiest: Vec<_> =
            samples.iter().filter(|s| s.metric.name() == "cpu.busiest_core_percent").collect();
        assert_eq!(busiest.len(), 1);
        assert_close(busiest[0].value, 90.0);
        assert!(busiest[0].labels.is_empty());
    }

    #[test]
    fn cores_beyond_the_limit_have_no_series_but_still_count_for_the_busiest() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(1));
        host.proc("stat", &stat(&[[0; 8], [0; 8], [0; 8]]));
        collector.collect(&host.context(0)).unwrap();
        host.proc(
            "stat",
            &stat(&[
                [10, 0, 0, 90, 0, 0, 0, 0],
                [20, 0, 0, 80, 0, 0, 0, 0],
                [95, 0, 0, 5, 0, 0, 0, 0],
            ]),
        );
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert_eq!(count(&samples, "cpu.core_usage_percent"), 1);
        assert_eq!(count(&samples, "cpu.core_iowait_percent"), 1);
        assert!(has(&samples, "cpu.core_usage_percent"));
        let top = samples.iter().find(|s| s.metric.name() == "cpu.busiest_core_percent").unwrap();
        assert_close(top.value, 95.0);
        let reasons = degradations(&context);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].code, ReasonCode::Limited);
    }

    #[test]
    fn a_limit_of_zero_keeps_only_the_busiest_core() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(0));
        host.proc("stat", &stat(&[[0; 8]]));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat(&[[50, 0, 0, 50, 0, 0, 0, 0]]));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "cpu.core_usage_percent"), 0);
        assert_eq!(count(&samples, "cpu.core_iowait_percent"), 0);
        assert_eq!(count(&samples, "cpu.busiest_core_percent"), 1);
    }

    #[test]
    fn a_core_whose_counters_go_backwards_is_interrupted_and_the_busiest_with_it() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(8));
        host.proc("stat", &stat(&[[500, 0, 500, 5_000, 0, 0, 0, 0], [0; 8]]));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat(&[[10, 0, 10, 100, 0, 0, 0, 0], [10, 0, 0, 90, 0, 0, 0, 0]]));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!samples.iter().any(|s| s.labels.get("cpu") == Some("0")));
        assert!(!has(&samples, "cpu.busiest_core_percent"));
        assert_close(value_where(&samples, "cpu.core_usage_percent", "cpu", "1"), 10.0);
        let interrupted = interruptions(&context);
        assert_eq!(interrupted.len(), 5);
        assert!(interrupted.iter().all(|(_, reason)| *reason == GapReason::CounterReset));
    }

    #[test]
    fn an_iowait_counter_that_goes_backwards_leaves_its_series_out_and_nothing_else() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(8));
        host.proc(
            "stat",
            &stat(&[[100, 0, 100, 700, 100, 0, 0, 0], [100, 0, 100, 700, 100, 0, 0, 0]]),
        );
        collector.collect(&host.context(0)).unwrap();
        host.proc(
            "stat",
            &stat(&[[150, 0, 150, 750, 40, 0, 0, 0], [150, 0, 150, 750, 150, 0, 0, 0]]),
        );
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!samples.iter().any(|s| {
            s.metric.name() == "cpu.core_iowait_percent" && s.labels.get("cpu") == Some("0")
        }));
        assert_close(value_where(&samples, "cpu.core_iowait_percent", "cpu", "1"), 25.0);
        assert!(has(&samples, "cpu.busiest_core_percent"));
        assert_eq!(count(&samples, "cpu.core_usage_percent"), 2);
        let interrupted = interruptions(&context);
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].1, GapReason::CounterReset);
        assert!(interrupted[0].0.contains("cpu.core_iowait_percent"));
    }

    #[test]
    fn a_core_that_goes_offline_and_returns_starts_again() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(8));
        host.proc("stat", &stat(&[[0; 8], [0; 8]]));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat(&[[10, 0, 0, 90, 0, 0, 0, 0]]));
        collector.collect(&host.context(10)).unwrap();
        host.proc("stat", &stat(&[[20, 0, 0, 180, 0, 0, 0, 0], [5, 0, 0, 5, 0, 0, 0, 0]]));
        let samples = collector.collect(&host.context(20)).unwrap();
        assert!(has(&samples, "cpu.busiest_core_percent"));
        assert_eq!(count(&samples, "cpu.core_usage_percent"), 1);
    }

    #[test]
    fn an_idle_interval_without_progress_has_no_percentages() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(8));
        host.proc("stat", &stat(&[[1; 8]]));
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(samples, []);
    }

    #[test]
    fn cores_are_labeled_by_their_number_and_only_by_digits() {
        let host = FakeHost::new();
        let mut collector = CpuCoresCollector::new(settings(8));
        let text =
            "cpu  1 1 1 1 0 0 0 0\ncpu0 0 0 0 0 0 0 0 0\ncpu12 0 0 0 0 0 0 0 0\ncpux 1 1\ncpu 9\n";
        host.proc("stat", text);
        collector.collect(&host.context(0)).unwrap();
        host.proc(
            "stat",
            "cpu  1 1 1 1 0 0 0 0\ncpu0 5 0 0 5 0 0 0 0\ncpu12 5 0 0 5 0 0 0 0\ncpux 1 1\ncpu 9\n",
        );
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value_where(&samples, "cpu.core_usage_percent", "cpu", "12"), 50.0);
        assert_eq!(count(&samples, "cpu.core_usage_percent"), 2);
    }

    #[test]
    fn a_file_without_per_cpu_lines_or_with_bad_counters_is_a_parse_error() {
        let host = FakeHost::new();
        for content in ["", "cpu  1 2 3 4\n", "cpu0 1 2 3\n", "cpu0 a b c d\n"] {
            host.proc("stat", content);
            let error = CpuCoresCollector::new(settings(8)).collect(&host.context(0)).unwrap_err();
            assert!(!error.is_unavailable(), "{content:?}");
        }
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        let error = CpuCoresCollector::new(settings(8)).collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn the_limit_is_part_of_the_strict_settings() {
        let settings: CpuCoresSettings = toml::from_str("max_cpus = 4").unwrap();
        assert_eq!(settings.max_cpus, 4);
        assert_eq!(toml::from_str::<CpuCoresSettings>("").unwrap(), CpuCoresSettings::default());
        assert!(toml::from_str::<CpuCoresSettings>("max_cpu = 4").is_err());
    }

    #[test]
    fn the_collector_is_named_for_the_registry() {
        assert_eq!(CpuCoresCollector::default().name(), "cpu-cores");
    }
}
