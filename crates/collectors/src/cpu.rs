use std::path::Path;

use sysora_telemetry::{GapReason, Labels, Metric, Sample, count_as_f64, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::metric::{
    CPU_CONTEXT_SWITCHES_PER_SECOND, CPU_CORES, CPU_IOWAIT_PERCENT, CPU_PROCS_BLOCKED,
    CPU_PROCS_RUNNING, CPU_STEAL_PERCENT, CPU_SYSTEM_PERCENT, CPU_USAGE_PERCENT, CPU_USER_PERCENT,
};
use crate::parse::{parse_number, read_text};
use crate::{CollectContext, CollectError, Collector, RateTracker, Step};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CpuTimes {
    pub(crate) user: u64,
    pub(crate) nice: u64,
    pub(crate) system: u64,
    pub(crate) idle: u64,
    pub(crate) iowait: u64,
    pub(crate) irq: u64,
    pub(crate) softirq: u64,
    pub(crate) steal: u64,
}

impl CpuTimes {
    pub(crate) fn from_fields(path: &Path, fields: &[&str]) -> Result<Self, CollectError> {
        if fields.len() < 4 {
            return Err(CollectError::parse(path, "the cpu line has fewer than four counters"));
        }
        let mut values = [0_u64; 8];
        for (slot, field) in values.iter_mut().zip(fields) {
            *slot = parse_number(path, "a cpu counter", field)?;
        }
        let [user, nice, system, idle, iowait, irq, softirq, steal] = values;
        Ok(Self { user, nice, system, idle, iowait, irq, softirq, steal })
    }

    pub(crate) fn total(self) -> u64 {
        [
            self.user,
            self.nice,
            self.system,
            self.idle,
            self.iowait,
            self.irq,
            self.softirq,
            self.steal,
        ]
        .into_iter()
        .fold(0, u64::saturating_add)
    }

    pub(crate) fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            user: self.user.checked_sub(earlier.user)?,
            nice: self.nice.checked_sub(earlier.nice)?,
            system: self.system.checked_sub(earlier.system)?,
            idle: self.idle.saturating_sub(earlier.idle),
            iowait: self.iowait.saturating_sub(earlier.iowait),
            irq: self.irq.checked_sub(earlier.irq)?,
            softirq: self.softirq.checked_sub(earlier.softirq)?,
            steal: self.steal.checked_sub(earlier.steal)?,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Stat {
    times: CpuTimes,
    cores: usize,
    context_switches: Option<u64>,
    procs_running: Option<u64>,
    procs_blocked: Option<u64>,
}

pub(crate) fn core_index(label: &str) -> Option<usize> {
    let rest = label.strip_prefix("cpu")?;
    if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

fn parse_stat(path: &Path, text: &str) -> Result<Stat, CollectError> {
    let mut times = None;
    let mut cores = 0;
    let mut context_switches = None;
    let mut procs_running = None;
    let mut procs_blocked = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(label) = fields.next() else { continue };
        match label {
            "cpu" => {
                let counters: Vec<&str> = fields.collect();
                times = Some(CpuTimes::from_fields(path, &counters)?);
            }
            "ctxt" => context_switches = fields.next().and_then(|value| value.parse().ok()),
            "procs_running" => procs_running = fields.next().and_then(|value| value.parse().ok()),
            "procs_blocked" => procs_blocked = fields.next().and_then(|value| value.parse().ok()),
            _ if core_index(label).is_some() => cores += 1,
            _ => {}
        }
    }
    let times = times.ok_or_else(|| CollectError::parse(path, "there is no aggregate cpu line"))?;
    Ok(Stat { times, cores, context_switches, procs_running, procs_blocked })
}

#[derive(Clone, Debug, Default)]
pub struct CpuCollector {
    previous: Option<CpuTimes>,
    rates: RateTracker,
}

impl CpuCollector {
    pub fn new() -> Self {
        Self::default()
    }
}

const SHARE_METRICS: [&Metric; 5] = [
    &CPU_USAGE_PERCENT,
    &CPU_USER_PERCENT,
    &CPU_SYSTEM_PERCENT,
    &CPU_IOWAIT_PERCENT,
    &CPU_STEAL_PERCENT,
];

fn emit_shares(buffer: &mut SampleBuffer, delta: CpuTimes) {
    let total = delta.total();
    if total == 0 {
        return;
    }
    let share = |part: u64| lossy_f64(part) / lossy_f64(total) * 100.0;
    let idle = delta.idle.saturating_add(delta.iowait);
    buffer.gauge(&CPU_USAGE_PERCENT, share(total.saturating_sub(idle)));
    buffer.gauge(&CPU_USER_PERCENT, share(delta.user.saturating_add(delta.nice)));
    let kernel = delta.system.saturating_add(delta.irq).saturating_add(delta.softirq);
    buffer.gauge(&CPU_SYSTEM_PERCENT, share(kernel));
    buffer.gauge(&CPU_IOWAIT_PERCENT, share(delta.iowait));
    buffer.gauge(&CPU_STEAL_PERCENT, share(delta.steal));
}

impl Collector for CpuCollector {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("stat");
        let stat = parse_stat(&path, &read_text(&path)?)?;
        let mut buffer = SampleBuffer::new(context.at);
        if stat.cores > 0 {
            buffer.gauge(&CPU_CORES, count_as_f64(stat.cores));
        }
        let unlabeled = Labels::new();
        let step = match self.previous {
            None => Step::Warming,
            Some(earlier) => stat.times.since(earlier).map_or(Step::Reset, Step::Value),
        };
        self.previous = Some(stat.times);
        match step {
            Step::Value(delta) => emit_shares(&mut buffer, delta),
            Step::Reset => {
                for metric in SHARE_METRICS {
                    context.notes().interrupt(metric, &unlabeled, GapReason::CounterReset);
                }
            }
            Step::Warming | Step::Stalled => {}
        }
        if let Some(total) = stat.context_switches {
            let step = self.rates.rate("ctxt", total, context.elapsed);
            let metric = &CPU_CONTEXT_SWITCHES_PER_SECOND;
            if let Some(rate) = context.settle(metric, &unlabeled, step) {
                buffer.gauge(metric, rate);
            }
        }
        if let Some(running) = stat.procs_running {
            buffer.count(&CPU_PROCS_RUNNING, running);
        }
        if let Some(blocked) = stat.procs_blocked {
            buffer.count(&CPU_PROCS_BLOCKED, blocked);
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::GapReason;

    use super::CpuCollector;
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, interruptions, value};

    fn stat(cpu: [u64; 8], ctxt: u64) -> String {
        let [user, nice, system, idle, iowait, irq, softirq, steal] = cpu;
        format!(
            "cpu  {user} {nice} {system} {idle} {iowait} {irq} {softirq} {steal} 0 0\n\
             cpu0 1 0 1 1 0 0 0 0 0 0\ncpu1 1 0 1 1 0 0 0 0 0 0\n\
             cpu2 1 0 1 1 0 0 0 0 0 0\ncpu3 1 0 1 1 0 0 0 0 0 0\n\
             intr 100 1 2 3\nctxt {ctxt}\nbtime 1700000000\nprocesses 3000\n\
             procs_running 3\nprocs_blocked 1\nsoftirq 10 1 2 3\n"
        )
    }

    #[test]
    fn the_first_round_has_no_percentages() {
        let host = FakeHost::new();
        host.proc("stat", &stat([100, 0, 50, 800, 50, 0, 0, 0], 1_000));
        let samples = CpuCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "cpu.cores"), 4.0);
        assert_close(value(&samples, "cpu.procs_running"), 3.0);
        assert_close(value(&samples, "cpu.procs_blocked"), 1.0);
        assert!(!has(&samples, "cpu.usage_percent"));
        assert!(!has(&samples, "cpu.context_switches_per_second"));
    }

    #[test]
    fn later_rounds_report_exact_shares_of_the_interval() {
        let host = FakeHost::new();
        let mut collector = CpuCollector::new();
        host.proc("stat", &stat([100, 0, 50, 800, 50, 0, 0, 0], 1_000));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat([130, 10, 60, 840, 55, 0, 0, 5], 3_000));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value(&samples, "cpu.usage_percent"), 55.0);
        assert_close(value(&samples, "cpu.user_percent"), 40.0);
        assert_close(value(&samples, "cpu.system_percent"), 10.0);
        assert_close(value(&samples, "cpu.iowait_percent"), 5.0);
        assert_close(value(&samples, "cpu.steal_percent"), 5.0);
        assert_close(value(&samples, "cpu.context_switches_per_second"), 200.0);
    }

    #[test]
    fn an_idle_interval_without_progress_has_no_percentages() {
        let host = FakeHost::new();
        let mut collector = CpuCollector::new();
        host.proc("stat", &stat([1, 1, 1, 1, 1, 1, 1, 1], 1));
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert!(!has(&samples, "cpu.usage_percent"));
    }

    #[test]
    fn counter_resets_skip_the_percentages_for_one_round_and_interrupt_them() {
        let host = FakeHost::new();
        let mut collector = CpuCollector::new();
        host.proc("stat", &stat([500, 0, 500, 5_000, 0, 0, 0, 0], 10));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat([10, 0, 10, 100, 0, 0, 0, 0], 20));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "cpu.usage_percent"));
        let interrupted: Vec<String> =
            interruptions(&context).into_iter().map(|(name, _)| name).collect();
        assert_eq!(
            interrupted,
            [
                "cpu.usage_percent",
                "cpu.user_percent",
                "cpu.system_percent",
                "cpu.iowait_percent",
                "cpu.steal_percent"
            ]
        );
        host.proc("stat", &stat([20, 0, 20, 200, 0, 0, 0, 0], 30));
        let samples = collector.collect(&host.context(20)).unwrap();
        assert_close(value(&samples, "cpu.usage_percent"), 100.0 * 20.0 / 120.0);
    }

    #[test]
    fn idle_and_iowait_may_go_backwards_without_losing_the_round() {
        let host = FakeHost::new();
        let mut collector = CpuCollector::new();
        host.proc("stat", &stat([100, 0, 50, 800, 50, 0, 0, 0], 1_000));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat([140, 0, 60, 790, 40, 0, 0, 0], 2_000));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert_close(value(&samples, "cpu.usage_percent"), 100.0);
        assert_close(value(&samples, "cpu.iowait_percent"), 0.0);
        assert_eq!(interruptions(&context), []);
    }

    #[test]
    fn a_context_switch_counter_reset_interrupts_its_series() {
        let host = FakeHost::new();
        let mut collector = CpuCollector::new();
        host.proc("stat", &stat([100, 0, 50, 800, 50, 0, 0, 0], 5_000));
        collector.collect(&host.context(0)).unwrap();
        host.proc("stat", &stat([110, 0, 55, 850, 50, 0, 0, 0], 100));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "cpu.context_switches_per_second"));
        assert_eq!(
            interruptions(&context),
            [("cpu.context_switches_per_second".to_owned(), GapReason::CounterReset)]
        );
    }

    #[test]
    fn old_kernels_with_four_counters_are_supported() {
        let host = FakeHost::new();
        host.proc("stat", "cpu  10 0 5 85\ncpu0 10 0 5 85\n");
        let samples = CpuCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "cpu.cores"), 1.0);
    }

    #[test]
    fn missing_or_short_cpu_lines_are_parse_errors() {
        let host = FakeHost::new();
        for content in ["", "intr 1 2 3\n", "cpu  1 2 3\n", "cpu  a b c d\n"] {
            host.proc("stat", content);
            let error = CpuCollector::new().collect(&host.context(0)).unwrap_err();
            assert!(!error.is_unavailable(), "{content:?}");
        }
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        assert!(CpuCollector::new().collect(&host.context(0)).unwrap_err().is_unavailable());
    }
}
