use std::collections::HashMap;
use std::time::Duration;

use sysora_telemetry::{GapReason, Labels, Metric, Sample, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::disk::{DiskSettings, SECTOR_BYTES, selected_lines, time_advance};
use crate::input::missing;
use crate::optional_metric::{
    DISK_DISCARD_BYTES_PER_SECOND, DISK_DISCARD_LATENCY_SECONDS, DISK_DISCARD_OPS_PER_SECOND,
    DISK_FLUSH_LATENCY_SECONDS, DISK_FLUSH_OPS_PER_SECOND,
};
use crate::parse::read_text;
use crate::{CollectContext, CollectError, Collector, Step};

const DISCARD_FIELDS: usize = 18;
const FLUSH_FIELDS: usize = 20;

const DISCARD_METRICS: [&Metric; 3] =
    [&DISK_DISCARD_BYTES_PER_SECOND, &DISK_DISCARD_OPS_PER_SECOND, &DISK_DISCARD_LATENCY_SECONDS];
const FLUSH_METRICS: [&Metric; 2] = [&DISK_FLUSH_OPS_PER_SECOND, &DISK_FLUSH_LATENCY_SECONDS];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Discards {
    completed: u64,
    sectors: u64,
    milliseconds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Flushes {
    completed: u64,
    milliseconds: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Depth {
    discards: Option<Discards>,
    flushes: Option<Flushes>,
}

fn parse_depth(line: &str) -> Depth {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let number = |index: usize| -> Option<u64> { fields.get(index)?.parse().ok() };
    let discards = (fields.len() >= DISCARD_FIELDS)
        .then(|| {
            Some(Discards {
                completed: number(14)?,
                sectors: number(16)?,
                milliseconds: number(17)?,
            })
        })
        .flatten();
    let flushes = (fields.len() >= FLUSH_FIELDS)
        .then(|| Some(Flushes { completed: number(18)?, milliseconds: number(19)? }))
        .flatten();
    Depth { discards, flushes }
}

fn latency(milliseconds: u64, operations: u64) -> Option<f64> {
    (operations > 0).then(|| lossy_f64(milliseconds) / lossy_f64(operations) / 1000.0)
}

#[derive(Clone, Debug, Default)]
pub struct DiskDepthCollector {
    settings: DiskSettings,
    previous: HashMap<String, (Duration, Depth)>,
}

impl DiskDepthCollector {
    pub fn new(settings: DiskSettings) -> Self {
        Self { settings, previous: HashMap::new() }
    }
}

fn discard_step(earlier: Discards, now: Discards, seconds: f64) -> Option<[Option<f64>; 3]> {
    let operations = now.completed.checked_sub(earlier.completed)?;
    let sectors = now.sectors.checked_sub(earlier.sectors)?;
    let milliseconds = time_advance(earlier.milliseconds, now.milliseconds)?;
    Some([
        Some(lossy_f64(sectors.saturating_mul(SECTOR_BYTES)) / seconds),
        Some(lossy_f64(operations) / seconds),
        latency(milliseconds, operations),
    ])
}

fn flush_step(earlier: Flushes, now: Flushes, seconds: f64) -> Option<[Option<f64>; 2]> {
    let operations = now.completed.checked_sub(earlier.completed)?;
    let milliseconds = time_advance(earlier.milliseconds, now.milliseconds)?;
    Some([Some(lossy_f64(operations) / seconds), latency(milliseconds, operations)])
}

fn emit<const N: usize>(
    buffer: &mut SampleBuffer,
    context: &CollectContext<'_>,
    labels: &Labels,
    metrics: [&Metric; N],
    step: Step<[Option<f64>; N]>,
) {
    match step {
        Step::Value(values) => {
            for (metric, value) in metrics.into_iter().zip(values) {
                if let Some(value) = value {
                    buffer.labeled(metric, labels, value);
                }
            }
        }
        Step::Reset => {
            for metric in metrics {
                context.notes().interrupt(metric, labels, GapReason::CounterReset);
            }
        }
        Step::Warming | Step::Stalled => {}
    }
}

impl Collector for DiskDepthCollector {
    fn name(&self) -> &'static str {
        "disk-depth"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("diskstats");
        let text = read_text(&path)?;
        let devices = selected_lines(&self.settings, context.paths, &text);
        let mut buffer = SampleBuffer::new(context.at);
        let mut current = HashMap::with_capacity(devices.len());
        let mut any_discards = false;
        let mut any_flushes = false;
        for (name, line) in &devices {
            let depth = parse_depth(line);
            any_discards |= depth.discards.is_some();
            any_flushes |= depth.flushes.is_some();
            let labels = Labels::single("device", name.clone());
            if let Some((then, earlier)) = self.previous.get(name) {
                let seconds = context.elapsed.saturating_sub(*then).as_secs_f64();
                if let (Some(before), Some(now)) = (earlier.discards, depth.discards) {
                    let step = if seconds > 0.0 {
                        discard_step(before, now, seconds).map_or(Step::Reset, Step::Value)
                    } else {
                        Step::Stalled
                    };
                    emit(&mut buffer, context, &labels, DISCARD_METRICS, step);
                }
                if let (Some(before), Some(now)) = (earlier.flushes, depth.flushes) {
                    let step = if seconds > 0.0 {
                        flush_step(before, now, seconds).map_or(Step::Reset, Step::Value)
                    } else {
                        Step::Stalled
                    };
                    emit(&mut buffer, context, &labels, FLUSH_METRICS, step);
                }
            }
            current.insert(name.clone(), (context.elapsed, depth));
        }
        self.previous = current;
        if !devices.is_empty() {
            if !any_discards {
                for metric in DISCARD_METRICS {
                    missing(
                        context,
                        metric,
                        format!(
                            "this kernel prints fewer than {DISCARD_FIELDS} fields per device in \
                             /proc/diskstats, so there are no discard counters"
                        ),
                    );
                }
            }
            if !any_flushes {
                for metric in FLUSH_METRICS {
                    missing(
                        context,
                        metric,
                        format!(
                            "this kernel prints fewer than {FLUSH_FIELDS} fields per device in \
                             /proc/diskstats, so there are no flush counters"
                        ),
                    );
                }
            }
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{CapabilityState, GapReason};

    use super::{DiskDepthCollector, parse_depth};
    use crate::Collector;
    use crate::disk::DiskSettings;
    use crate::testing::{FakeHost, assert_close, count, has, interruptions, signals, value_where};

    fn line(name: &str, discard: [u64; 3], flush: [u64; 2]) -> String {
        let [done, sectors, ms] = discard;
        let [flushes, flush_ms] = flush;
        format!(
            "259 0 {name} 10 0 100 5 10 0 100 5 0 10 10 {done} 0 {sectors} {ms} {flushes} {flush_ms}\n"
        )
    }

    fn host_with(text: &str) -> FakeHost {
        let host = FakeHost::new();
        host.proc("diskstats", text).sys_dir("block/nvme0n1").sys_dir("block/sda");
        host
    }

    #[test]
    fn the_first_round_has_no_rates() {
        let host = host_with(&line("nvme0n1", [10, 2_000, 50], [30, 90]));
        let samples = DiskDepthCollector::default().collect(&host.context(0)).unwrap();
        assert_eq!(samples, []);
    }

    #[test]
    fn later_rounds_report_exact_discard_and_flush_rates() {
        let host = host_with(&line("nvme0n1", [10, 2_000, 50], [30, 90]));
        let mut collector = DiskDepthCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &line("nvme0n1", [110, 12_000, 250], [130, 390]));
        let samples = collector.collect(&host.context(10)).unwrap();
        let rate = |name: &str| value_where(&samples, name, "device", "nvme0n1");
        assert_close(rate("disk.discard_bytes_per_second"), 10_000.0 * 512.0 / 10.0);
        assert_close(rate("disk.discard_ops_per_second"), 10.0);
        assert_close(rate("disk.discard_latency_seconds"), 0.002);
        assert_close(rate("disk.flush_ops_per_second"), 10.0);
        assert_close(rate("disk.flush_latency_seconds"), 0.003);
    }

    #[test]
    fn latency_needs_completed_operations() {
        let host = host_with(&line("sda", [10, 100, 5], [10, 5]));
        let mut collector = DiskDepthCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &line("sda", [10, 100, 9], [20, 5]));
        let samples = collector.collect(&host.context(5)).unwrap();
        assert!(!has(&samples, "disk.discard_latency_seconds"));
        assert_close(value_where(&samples, "disk.discard_ops_per_second", "device", "sda"), 0.0);
        assert_close(value_where(&samples, "disk.flush_latency_seconds", "device", "sda"), 0.0);
    }

    #[test]
    fn a_kernel_without_discard_and_flush_fields_says_so_once_per_metric() {
        let host = host_with("259 0 sda 10 0 100 5 10 0 100 5 0 10 10\n");
        let context = host.context(0);
        let samples = DiskDepthCollector::default().collect(&context).unwrap();
        assert_eq!(samples, []);
        let noted = signals(&context);
        assert_eq!(noted.len(), 5);
        assert!(noted.iter().all(|(_, state)| *state == CapabilityState::Unsupported));
    }

    #[test]
    fn a_kernel_with_discard_but_without_flush_fields_reports_only_discards() {
        let text = |done: u64| {
            format!("259 0 sda 10 0 100 5 10 0 100 5 0 10 10 {done} 0 {} 7\n", done * 100)
        };
        let host = host_with(&text(1));
        let mut collector = DiskDepthCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &text(11));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(has(&samples, "disk.discard_ops_per_second"));
        assert!(!has(&samples, "disk.flush_ops_per_second"));
        let noted: Vec<String> = signals(&context).into_iter().map(|(name, _)| name).collect();
        assert_eq!(noted, ["disk.flush_ops_per_second", "disk.flush_latency_seconds"]);
    }

    #[test]
    fn a_reset_interrupts_only_the_group_whose_counters_went_backwards() {
        let host = host_with(&line("sda", [500, 5_000, 50], [500, 50]));
        let mut collector = DiskDepthCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &line("sda", [1, 1, 1], [600, 80]));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "disk.discard_ops_per_second"));
        assert_close(value_where(&samples, "disk.flush_ops_per_second", "device", "sda"), 10.0);
        let interrupted = interruptions(&context);
        assert_eq!(interrupted.len(), 3);
        assert!(interrupted.iter().all(|(_, reason)| *reason == GapReason::CounterReset));
    }

    #[test]
    fn a_wrap_of_the_millisecond_columns_still_yields_a_latency() {
        let wrap = 1_u64 << 32;
        let host = host_with(&line("sda", [0, 0, wrap - 10], [0, wrap - 10]));
        let mut collector = DiskDepthCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &line("sda", [10, 100, 10], [10, 10]));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value_where(&samples, "disk.discard_latency_seconds", "device", "sda"), 0.002);
        assert_close(value_where(&samples, "disk.flush_latency_seconds", "device", "sda"), 0.002);
    }

    #[test]
    fn devices_follow_the_disk_selection_settings() {
        let text = [
            line("sda", [0, 0, 0], [0, 0]),
            line("loop0", [0, 0, 0], [0, 0]),
            line("nvme0n1", [0, 0, 0], [0, 0]),
        ]
        .concat();
        let host = host_with(&text);
        let settings = DiskSettings { max_devices: 1, ..DiskSettings::default() };
        let mut collector = DiskDepthCollector::new(settings);
        collector.collect(&host.context(0)).unwrap();
        let later = [
            line("sda", [10, 10, 10], [10, 10]),
            line("loop0", [10, 10, 10], [10, 10]),
            line("nvme0n1", [10, 10, 10], [10, 10]),
        ]
        .concat();
        host.proc("diskstats", &later);
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "disk.discard_ops_per_second"), 1);
        assert!(has(&samples, "disk.discard_ops_per_second"));
    }

    #[test]
    fn time_that_does_not_advance_produces_nothing() {
        let host = host_with(&line("sda", [10, 100, 5], [10, 5]));
        let mut collector = DiskDepthCollector::default();
        collector.collect(&host.context(5)).unwrap();
        host.proc("diskstats", &line("sda", [20, 200, 9], [20, 9]));
        let samples = collector.collect(&host.context(5)).unwrap();
        assert_eq!(samples, []);
    }

    #[test]
    fn fields_are_parsed_by_position_and_short_lines_have_no_depth() {
        let depth = parse_depth(&line("sda", [1, 2, 3], [4, 5]));
        assert_eq!(depth.discards.map(|discards| discards.sectors), Some(2));
        assert_eq!(depth.flushes.map(|flushes| flushes.milliseconds), Some(5));
        assert_eq!(parse_depth("1 2 sda 3"), super::Depth::default());
        assert_eq!(
            parse_depth(&line("sda", [1, 2, 3], [4, 5]).replace(" 3 4 5", " x 4 5")).discards,
            None
        );
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        let error = DiskDepthCollector::default().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn the_collector_is_named_for_the_registry() {
        use crate::Collector as _;
        assert_eq!(DiskDepthCollector::default().name(), "disk-depth");
    }
}
