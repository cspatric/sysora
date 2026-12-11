use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sysora_host::HostPaths;
use sysora_telemetry::{Labels, Sample, Timestamp, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::metric::{
    DISK_BUSY_PERCENT, DISK_QUEUE_DEPTH, DISK_READ_BYTES_PER_SECOND, DISK_READ_LATENCY_SECONDS,
    DISK_READ_OPS_PER_SECOND, DISK_WRITE_BYTES_PER_SECOND, DISK_WRITE_LATENCY_SECONDS,
    DISK_WRITE_OPS_PER_SECOND,
};
use crate::parse::{owned, read_text};
use crate::{CollectContext, CollectError, Collector};

const SECTOR_BYTES: u64 = 512;
const MIN_FIELDS: usize = 14;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiskSettings {
    pub include_partitions: bool,
    pub exclude_prefixes: Vec<String>,
    pub max_devices: usize,
}

impl Default for DiskSettings {
    fn default() -> Self {
        Self {
            include_partitions: false,
            exclude_prefixes: owned(&["loop", "ram", "fd", "sr"]),
            max_devices: 32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskCounters {
    reads: u64,
    read_sectors: u64,
    read_ms: u64,
    writes: u64,
    write_sectors: u64,
    write_ms: u64,
    io_ms: u64,
    weighted_ms: u64,
}

fn parse_line(line: &str) -> Option<(String, DiskCounters)> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < MIN_FIELDS {
        return None;
    }
    let number = |index: usize| -> Option<u64> { fields.get(index)?.parse().ok() };
    let counters = DiskCounters {
        reads: number(3)?,
        read_sectors: number(5)?,
        read_ms: number(6)?,
        writes: number(7)?,
        write_sectors: number(9)?,
        write_ms: number(10)?,
        io_ms: number(12)?,
        weighted_ms: number(13)?,
    };
    Some(((*fields.get(2)?).to_owned(), counters))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DiskRates {
    read_bytes: f64,
    write_bytes: f64,
    read_ops: f64,
    write_ops: f64,
    busy_percent: f64,
    queue_depth: f64,
    read_latency: Option<f64>,
    write_latency: Option<f64>,
}

fn rates(earlier: DiskCounters, now: DiskCounters, seconds: f64) -> Option<DiskRates> {
    let reads = now.reads.checked_sub(earlier.reads)?;
    let writes = now.writes.checked_sub(earlier.writes)?;
    let read_ms = now.read_ms.checked_sub(earlier.read_ms)?;
    let write_ms = now.write_ms.checked_sub(earlier.write_ms)?;
    let read_sectors = now.read_sectors.checked_sub(earlier.read_sectors)?;
    let write_sectors = now.write_sectors.checked_sub(earlier.write_sectors)?;
    let io_ms = now.io_ms.checked_sub(earlier.io_ms)?;
    let weighted_ms = now.weighted_ms.checked_sub(earlier.weighted_ms)?;
    let interval_ms = seconds * 1000.0;
    let latency = |total_ms: u64, operations: u64| {
        (operations > 0).then(|| lossy_f64(total_ms) / lossy_f64(operations) / 1000.0)
    };
    Some(DiskRates {
        read_bytes: lossy_f64(read_sectors.saturating_mul(SECTOR_BYTES)) / seconds,
        write_bytes: lossy_f64(write_sectors.saturating_mul(SECTOR_BYTES)) / seconds,
        read_ops: lossy_f64(reads) / seconds,
        write_ops: lossy_f64(writes) / seconds,
        busy_percent: (lossy_f64(io_ms) / interval_ms * 100.0).clamp(0.0, 100.0),
        queue_depth: lossy_f64(weighted_ms) / interval_ms,
        read_latency: latency(read_ms, reads),
        write_latency: latency(write_ms, writes),
    })
}

#[derive(Clone, Debug, Default)]
pub struct DiskCollector {
    settings: DiskSettings,
    previous: HashMap<String, (Timestamp, DiskCounters)>,
}

impl DiskCollector {
    pub fn new(settings: DiskSettings) -> Self {
        Self { settings, previous: HashMap::new() }
    }

    fn select(&self, paths: &HostPaths, text: &str) -> Vec<(String, DiskCounters)> {
        let block = paths.sys_path("block");
        let partitions_visible = self.settings.include_partitions || !block.is_dir();
        text.lines()
            .filter_map(parse_line)
            .filter(|(name, _)| {
                !self
                    .settings
                    .exclude_prefixes
                    .iter()
                    .any(|prefix| name.starts_with(prefix.as_str()))
            })
            .filter(|(name, _)| partitions_visible || block.join(name.replace('/', "!")).exists())
            .take(self.settings.max_devices)
            .collect()
    }
}

fn emit(buffer: &mut SampleBuffer, device: &str, rates: &DiskRates) {
    let labels = Labels::single("device", device.to_owned());
    buffer.labeled(&DISK_READ_BYTES_PER_SECOND, &labels, rates.read_bytes);
    buffer.labeled(&DISK_WRITE_BYTES_PER_SECOND, &labels, rates.write_bytes);
    buffer.labeled(&DISK_READ_OPS_PER_SECOND, &labels, rates.read_ops);
    buffer.labeled(&DISK_WRITE_OPS_PER_SECOND, &labels, rates.write_ops);
    buffer.labeled(&DISK_BUSY_PERCENT, &labels, rates.busy_percent);
    buffer.labeled(&DISK_QUEUE_DEPTH, &labels, rates.queue_depth);
    if let Some(latency) = rates.read_latency {
        buffer.labeled(&DISK_READ_LATENCY_SECONDS, &labels, latency);
    }
    if let Some(latency) = rates.write_latency {
        buffer.labeled(&DISK_WRITE_LATENCY_SECONDS, &labels, latency);
    }
}

impl Collector for DiskCollector {
    fn name(&self) -> &'static str {
        "disk"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("diskstats");
        let devices = self.select(context.paths, &read_text(&path)?);
        let mut current = HashMap::with_capacity(devices.len());
        let mut buffer = SampleBuffer::new(context.at);
        for (name, counters) in devices {
            let measured = self.previous.get(&name).and_then(|(then, earlier)| {
                let seconds = context.at.seconds_since(*then);
                if seconds > 0.0 { rates(*earlier, counters, seconds) } else { None }
            });
            if let Some(measured) = measured {
                emit(&mut buffer, &name, &measured);
            }
            current.insert(name, (context.at, counters));
        }
        self.previous = current;
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::{DiskCollector, DiskSettings};
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, count, has, value_where};

    fn line(name: &str, counters: [u64; 8]) -> String {
        let [reads, read_sectors, read_ms, writes, write_sectors, write_ms, io_ms, weighted_ms] =
            counters;
        format!(
            "259 0 {name} {reads} 0 {read_sectors} {read_ms} {writes} 0 {write_sectors} \
             {write_ms} 0 {io_ms} {weighted_ms} 0 0 0 0 0 0\n"
        )
    }

    fn host_with(first: &str) -> FakeHost {
        let host = FakeHost::new();
        host.proc("diskstats", first)
            .sys_dir("block/nvme0n1")
            .sys_dir("block/sda")
            .sys_dir("block/loop0");
        host
    }

    #[test]
    fn the_first_round_has_no_rates() {
        let host = host_with(&line("nvme0n1", [1000, 20_000, 500, 2000, 80_000, 1500, 900, 2000]));
        let samples = DiskCollector::default().collect(&host.context(0)).unwrap();
        assert_eq!(samples, Vec::new());
    }

    #[test]
    fn later_rounds_report_exact_rates() {
        let host = host_with(&line("nvme0n1", [1000, 20_000, 500, 2000, 80_000, 1500, 900, 2000]));
        let mut collector = DiskCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc(
            "diskstats",
            &line("nvme0n1", [1100, 22_000, 520, 2400, 88_000, 1700, 1900, 6000]),
        );
        let samples = collector.collect(&host.context(10)).unwrap();
        let rate = |name: &str| value_where(&samples, name, "device", "nvme0n1");
        assert_close(rate("disk.read_bytes_per_second"), 102_400.0);
        assert_close(rate("disk.write_bytes_per_second"), 409_600.0);
        assert_close(rate("disk.read_ops_per_second"), 10.0);
        assert_close(rate("disk.write_ops_per_second"), 40.0);
        assert_close(rate("disk.busy_percent"), 10.0);
        assert_close(rate("disk.queue_depth"), 0.4);
        assert_close(rate("disk.read_latency_seconds"), 0.0002);
        assert_close(rate("disk.write_latency_seconds"), 0.0005);
    }

    #[test]
    fn latency_needs_completed_operations() {
        let host = host_with(&line("sda", [10, 100, 5, 10, 100, 5, 10, 10]));
        let mut collector = DiskCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &line("sda", [10, 100, 5, 20, 200, 15, 20, 20]));
        let samples = collector.collect(&host.context(5)).unwrap();
        assert!(!has(&samples, "disk.read_latency_seconds"));
        assert!(has(&samples, "disk.write_latency_seconds"));
    }

    #[test]
    fn busy_time_never_exceeds_one_hundred_percent() {
        let host = host_with(&line("sda", [0, 0, 0, 0, 0, 0, 0, 0]));
        let mut collector = DiskCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &line("sda", [0, 0, 0, 0, 0, 0, 99_000, 0]));
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value_where(&samples, "disk.busy_percent", "device", "sda"), 100.0);
    }

    #[test]
    fn counter_resets_skip_the_device_for_one_round() {
        let host = host_with(&line("sda", [500, 5000, 50, 500, 5000, 50, 500, 500]));
        let mut collector = DiskCollector::default();
        collector.collect(&host.context(0)).unwrap();
        host.proc("diskstats", &line("sda", [1, 1, 1, 1, 1, 1, 1, 1]));
        assert_eq!(collector.collect(&host.context(10)).unwrap(), Vec::new());
        host.proc("diskstats", &line("sda", [11, 11, 11, 11, 11, 11, 11, 11]));
        assert!(has(&collector.collect(&host.context(20)).unwrap(), "disk.busy_percent"));
    }

    #[test]
    fn partitions_and_excluded_devices_are_skipped_by_default() {
        let stats = [
            line("nvme0n1", [0; 8]),
            line("nvme0n1p1", [0; 8]),
            line("loop0", [0; 8]),
            line("sda", [0; 8]),
        ]
        .concat();
        let host = host_with(&stats);
        let mut collector = DiskCollector::default();
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "disk.busy_percent"), 2);
        assert!(samples.iter().all(|sample| sample.labels.get("device") != Some("nvme0n1p1")));
    }

    #[test]
    fn partitions_can_be_included() {
        let stats = [line("nvme0n1", [0; 8]), line("nvme0n1p1", [0; 8])].concat();
        let host = host_with(&stats);
        let settings = DiskSettings { include_partitions: true, ..DiskSettings::default() };
        let mut collector = DiskCollector::new(settings);
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "disk.busy_percent"), 2);
    }

    #[test]
    fn without_a_block_directory_every_device_is_reported() {
        let host = FakeHost::new();
        host.proc("diskstats", &[line("vda", [0; 8]), line("vda1", [0; 8])].concat());
        let mut collector = DiskCollector::default();
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "disk.busy_percent"), 2);
    }

    #[test]
    fn the_device_cap_keeps_the_first_devices() {
        let host = host_with(&[line("nvme0n1", [0; 8]), line("sda", [0; 8])].concat());
        let settings = DiskSettings { max_devices: 1, ..DiskSettings::default() };
        let mut collector = DiskCollector::new(settings);
        collector.collect(&host.context(0)).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(count(&samples, "disk.busy_percent"), 1);
        assert_close(value_where(&samples, "disk.busy_percent", "device", "nvme0n1"), 0.0);
    }

    #[test]
    fn short_and_malformed_lines_are_skipped() {
        let host = host_with("8 0 sda 1 2 3\nnot a diskstats line\n\n");
        let samples = DiskCollector::default().collect(&host.context(0)).unwrap();
        assert_eq!(samples, Vec::new());
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        assert!(DiskCollector::default().collect(&host.context(0)).unwrap_err().is_unavailable());
    }
}
