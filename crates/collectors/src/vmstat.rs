use sysora_telemetry::{CapabilityState, Labels, Metric, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::metric::{
    VM_MAJOR_FAULTS_PER_SECOND, VM_OOM_KILLS_TOTAL, VM_RECLAIM_STALLS_PER_SECOND,
    VM_SWAP_IN_PAGES_PER_SECOND, VM_SWAP_OUT_PAGES_PER_SECOND,
};
use crate::parse::{read_text, space_pairs};
use crate::{CollectContext, CollectError, Collector, RateTracker};

#[derive(Clone, Debug, Default)]
pub struct VmstatCollector {
    rates: RateTracker,
}

impl VmstatCollector {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Counters {
    oom_kills: Option<u64>,
    major_faults: Option<u64>,
    swap_in: Option<u64>,
    swap_out: Option<u64>,
    reclaim_stalls: Option<u64>,
}

impl Counters {
    fn parse(text: &str) -> Self {
        let mut counters = Self::default();
        for (key, value) in space_pairs(text) {
            let Ok(number) = value.parse::<u64>() else { continue };
            match key {
                "oom_kill" => counters.oom_kills = Some(number),
                "pgmajfault" => counters.major_faults = Some(number),
                "pswpin" => counters.swap_in = Some(number),
                "pswpout" => counters.swap_out = Some(number),
                _ if key.starts_with("allocstall") => {
                    let total = counters.reclaim_stalls.unwrap_or(0);
                    counters.reclaim_stalls = Some(total.saturating_add(number));
                }
                _ => {}
            }
        }
        counters
    }

    fn is_empty(&self) -> bool {
        self.oom_kills.is_none()
            && self.major_faults.is_none()
            && self.swap_in.is_none()
            && self.swap_out.is_none()
            && self.reclaim_stalls.is_none()
    }
}

fn note_missing(context: &CollectContext<'_>, metric: &Metric, labels: &Labels, counter: &str) {
    let reason = Reason::new(
        ReasonCode::NotPresent,
        format!("this kernel does not print {counter} in /proc/vmstat"),
    );
    context.notes().signal(metric, labels, CapabilityState::Unsupported, reason);
}

impl Collector for VmstatCollector {
    fn name(&self) -> &'static str {
        "vmstat"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("vmstat");
        let counters = Counters::parse(&read_text(&path)?);
        if counters.is_empty() {
            return Err(CollectError::parse(&path, "no known counters"));
        }
        let mut buffer = SampleBuffer::new(context.at);
        if let Some(total) = counters.oom_kills {
            buffer.count(&VM_OOM_KILLS_TOTAL, total);
        }
        let rated = [
            ("pgmajfault", counters.major_faults, &VM_MAJOR_FAULTS_PER_SECOND),
            ("pswpin", counters.swap_in, &VM_SWAP_IN_PAGES_PER_SECOND),
            ("pswpout", counters.swap_out, &VM_SWAP_OUT_PAGES_PER_SECOND),
            ("allocstall", counters.reclaim_stalls, &VM_RECLAIM_STALLS_PER_SECOND),
        ];
        let unlabeled = Labels::new();
        for (key, value, metric) in rated {
            let Some(value) = value else {
                note_missing(context, metric, &unlabeled, key);
                continue;
            };
            let step = self.rates.rate(key, value, context.elapsed);
            if let Some(rate) = context.settle(metric, &unlabeled, step) {
                buffer.gauge(metric, rate);
            }
        }
        if counters.oom_kills.is_none() {
            note_missing(context, &VM_OOM_KILLS_TOTAL, &unlabeled, "oom_kill");
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{CapabilityState, GapReason};

    use super::VmstatCollector;
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, interruptions, signals, value};

    fn vmstat(faults: u64, swap_in: u64, swap_out: u64, stalls: u64, oom: u64) -> String {
        format!(
            "nr_free_pages 100\npgfault 5\npgmajfault {faults}\npswpin {swap_in}\n\
             pswpout {swap_out}\nallocstall_dma 0\nallocstall_dma32 {stalls}\n\
             allocstall_normal {stalls}\nallocstall_movable 0\noom_kill {oom}\n"
        )
    }

    #[test]
    fn the_first_round_only_reports_the_oom_counter() {
        let host = FakeHost::new();
        host.proc("vmstat", &vmstat(100, 10, 20, 5, 2));
        let samples = VmstatCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "vm.oom_kills_total"), 2.0);
        assert_eq!(samples.len(), 1);
    }

    #[test]
    fn later_rounds_report_exact_rates() {
        let host = FakeHost::new();
        let mut collector = VmstatCollector::new();
        host.proc("vmstat", &vmstat(100, 10, 20, 5, 2));
        collector.collect(&host.context(0)).unwrap();
        host.proc("vmstat", &vmstat(600, 110, 220, 15, 3));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value(&samples, "vm.major_faults_per_second"), 50.0);
        assert_close(value(&samples, "vm.swap_in_pages_per_second"), 10.0);
        assert_close(value(&samples, "vm.swap_out_pages_per_second"), 20.0);
        assert_close(value(&samples, "vm.reclaim_stalls_per_second"), 2.0);
        assert_close(value(&samples, "vm.oom_kills_total"), 3.0);
    }

    #[test]
    fn kernels_without_the_oom_counter_skip_it_and_say_so() {
        let host = FakeHost::new();
        host.proc("vmstat", "pgmajfault 1\npswpin 0\npswpout 0\nallocstall_normal 0\n");
        let context = host.context(0);
        let samples = VmstatCollector::new().collect(&context).unwrap();
        assert!(!has(&samples, "vm.oom_kills_total"));
        assert_eq!(
            signals(&context),
            [("vm.oom_kills_total".to_owned(), CapabilityState::Unsupported)]
        );
    }

    #[test]
    fn counters_the_kernel_does_not_print_are_reported_as_unsupported() {
        let host = FakeHost::new();
        host.proc("vmstat", "pgmajfault 1\noom_kill 0\n");
        let context = host.context(0);
        VmstatCollector::new().collect(&context).unwrap();
        let names: Vec<String> = signals(&context).into_iter().map(|(name, _)| name).collect();
        assert_eq!(
            names,
            [
                "vm.swap_in_pages_per_second",
                "vm.swap_out_pages_per_second",
                "vm.reclaim_stalls_per_second"
            ]
        );
    }

    #[test]
    fn a_counter_reset_produces_no_rate_and_interrupts_that_series() {
        let host = FakeHost::new();
        let mut collector = VmstatCollector::new();
        host.proc("vmstat", &vmstat(900, 10, 20, 5, 2));
        collector.collect(&host.context(0)).unwrap();
        host.proc("vmstat", &vmstat(100, 110, 220, 15, 2));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "vm.major_faults_per_second"));
        assert_close(value(&samples, "vm.swap_in_pages_per_second"), 10.0);
        assert_eq!(
            interruptions(&context),
            [("vm.major_faults_per_second".to_owned(), GapReason::CounterReset)]
        );
    }

    #[test]
    fn a_wall_clock_step_does_not_distort_the_rates() {
        let host = FakeHost::new();
        let mut collector = VmstatCollector::new();
        host.proc("vmstat", &vmstat(100, 10, 20, 5, 2));
        collector.collect(&host.context_at(1_000, 0)).unwrap();
        host.proc("vmstat", &vmstat(600, 110, 220, 15, 3));
        let forward = collector.collect(&host.context_at(1_000 + 3_600, 10)).unwrap();
        assert_close(value(&forward, "vm.major_faults_per_second"), 50.0);
        host.proc("vmstat", &vmstat(1_100, 210, 420, 25, 3));
        let backward = collector.collect(&host.context_at(5, 20)).unwrap();
        assert_close(value(&backward, "vm.major_faults_per_second"), 50.0);
    }

    #[test]
    fn malformed_values_are_ignored() {
        let host = FakeHost::new();
        host.proc("vmstat", "pgmajfault many\noom_kill 4\n");
        let samples = VmstatCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "vm.oom_kills_total"), 4.0);
    }

    #[test]
    fn a_file_without_known_counters_is_a_parse_error() {
        let host = FakeHost::new();
        host.proc("vmstat", "nr_free_pages 1\n");
        assert!(VmstatCollector::new().collect(&host.context(0)).is_err());
        host.proc("vmstat", "");
        assert!(VmstatCollector::new().collect(&host.context(0)).is_err());
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        let error = VmstatCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }
}
