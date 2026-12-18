use std::path::Path;

use sysora_telemetry::{Labels, Metric, Sample, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::input::{Input, degraded, missing};
use crate::memory::bytes_of;
use crate::optional_metric::{
    MEM_COMMIT_LIMIT_BYTES, MEM_COMMIT_RATIO, MEM_COMMITTED_BYTES, MEM_DIRTY_BYTES,
    MEM_HARDWARE_CORRUPTED_BYTES, MEM_PAGE_TABLES_BYTES, MEM_SLAB_BYTES,
    MEM_SLAB_RECLAIMABLE_BYTES, MEM_SLAB_UNRECLAIMABLE_BYTES, MEM_WRITEBACK_BYTES,
    VM_COMPACTION_STALLS_PER_SECOND, VM_DIRECT_RECLAIM_SCAN_PAGES_PER_SECOND,
    VM_KSWAPD_SCAN_PAGES_PER_SECOND, VM_RECLAIM_EFFICIENCY_PERCENT,
    VM_WORKINGSET_REFAULTS_PER_SECOND,
};
use crate::parse::{colon_pairs, read_text, space_pairs};
use crate::{CollectContext, CollectError, Collector, RateTracker, Step};

const MIN_SCANNED_PAGES: u64 = 100;

#[derive(Clone, Debug, Default)]
pub struct MemoryDepthCollector {
    rates: RateTracker,
}

impl MemoryDepthCollector {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Accounting {
    committed: Option<u64>,
    commit_limit: Option<u64>,
    slab: Option<u64>,
    slab_reclaimable: Option<u64>,
    slab_unreclaimable: Option<u64>,
    dirty: Option<u64>,
    writeback: Option<u64>,
    page_tables: Option<u64>,
    hardware_corrupted: Option<u64>,
}

impl Accounting {
    fn parse(path: &Path, text: &str) -> Result<Self, CollectError> {
        let mut found = Self::default();
        let mut known = false;
        for (key, value) in colon_pairs(text) {
            let slot = match key {
                "Committed_AS" => &mut found.committed,
                "CommitLimit" => &mut found.commit_limit,
                "Slab" => &mut found.slab,
                "SReclaimable" => &mut found.slab_reclaimable,
                "SUnreclaim" => &mut found.slab_unreclaimable,
                "Dirty" => &mut found.dirty,
                "Writeback" => &mut found.writeback,
                "PageTables" => &mut found.page_tables,
                "HardwareCorrupted" => &mut found.hardware_corrupted,
                _ => continue,
            };
            *slot = Some(bytes_of(path, key, value)?);
            known = true;
        }
        if known { Ok(found) } else { Err(CollectError::parse(path, "no known fields")) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Reclaim {
    scan_kswapd: Option<u64>,
    scan_direct: Option<u64>,
    steal_kswapd: Option<u64>,
    steal_direct: Option<u64>,
    refault_anon: Option<u64>,
    refault_file: Option<u64>,
    refault_legacy: Option<u64>,
    compaction_stalls: Option<u64>,
}

impl Reclaim {
    fn parse(text: &str) -> Self {
        let mut found = Self::default();
        for (key, value) in space_pairs(text) {
            let Ok(number) = value.split_whitespace().next().unwrap_or_default().parse::<u64>()
            else {
                continue;
            };
            let slot = match key {
                "pgscan_kswapd" => &mut found.scan_kswapd,
                "pgscan_direct" => &mut found.scan_direct,
                "pgsteal_kswapd" => &mut found.steal_kswapd,
                "pgsteal_direct" => &mut found.steal_direct,
                "workingset_refault_anon" => &mut found.refault_anon,
                "workingset_refault_file" => &mut found.refault_file,
                "workingset_refault" => &mut found.refault_legacy,
                "compact_stall" => &mut found.compaction_stalls,
                _ => continue,
            };
            *slot = Some(number);
        }
        found
    }

    fn refaults(&self) -> Option<u64> {
        match (self.refault_anon, self.refault_file) {
            (Some(anon), Some(file)) => Some(anon.saturating_add(file)),
            _ => self.refault_legacy,
        }
    }

    fn scanned(&self) -> Option<u64> {
        Some(self.scan_kswapd?.saturating_add(self.scan_direct?))
    }

    fn stolen(&self) -> Option<u64> {
        Some(self.steal_kswapd?.saturating_add(self.steal_direct?))
    }
}

const VMSTAT_METRICS: [&Metric; 5] = [
    &VM_DIRECT_RECLAIM_SCAN_PAGES_PER_SECOND,
    &VM_KSWAPD_SCAN_PAGES_PER_SECOND,
    &VM_RECLAIM_EFFICIENCY_PERCENT,
    &VM_WORKINGSET_REFAULTS_PER_SECOND,
    &VM_COMPACTION_STALLS_PER_SECOND,
];

fn efficiency(stolen: u64, scanned: u64) -> f64 {
    (lossy_f64(stolen) / lossy_f64(scanned) * 100.0).min(100.0)
}

impl MemoryDepthCollector {
    fn accounting(
        context: &CollectContext<'_>,
        buffer: &mut SampleBuffer,
    ) -> Result<(), CollectError> {
        let path = context.paths.proc_path("meminfo");
        let accounting = Accounting::parse(&path, &read_text(&path)?)?;
        let gauges = [
            (&MEM_COMMITTED_BYTES, "Committed_AS", accounting.committed),
            (&MEM_COMMIT_LIMIT_BYTES, "CommitLimit", accounting.commit_limit),
            (&MEM_SLAB_BYTES, "Slab", accounting.slab),
            (&MEM_SLAB_RECLAIMABLE_BYTES, "SReclaimable", accounting.slab_reclaimable),
            (&MEM_SLAB_UNRECLAIMABLE_BYTES, "SUnreclaim", accounting.slab_unreclaimable),
            (&MEM_DIRTY_BYTES, "Dirty", accounting.dirty),
            (&MEM_WRITEBACK_BYTES, "Writeback", accounting.writeback),
            (&MEM_PAGE_TABLES_BYTES, "PageTables", accounting.page_tables),
            (&MEM_HARDWARE_CORRUPTED_BYTES, "HardwareCorrupted", accounting.hardware_corrupted),
        ];
        for (metric, field, value) in gauges {
            match value {
                Some(bytes) => buffer.count(metric, bytes),
                None => missing(context, metric, format!("{field} is not in /proc/meminfo")),
            }
        }
        if let (Some(committed), Some(limit)) = (accounting.committed, accounting.commit_limit)
            && limit > 0
        {
            buffer.gauge(&MEM_COMMIT_RATIO, lossy_f64(committed) / lossy_f64(limit));
        }
        Ok(())
    }

    fn reclaim(&mut self, context: &CollectContext<'_>, buffer: &mut SampleBuffer) {
        let path = context.paths.proc_path("vmstat");
        let input = match Input::read(&path) {
            Ok(input) => input,
            Err(error) => return degraded(context, &error),
        };
        let Some(text) = input.text(context, &path, &VMSTAT_METRICS) else { return };
        let found = Reclaim::parse(&text);
        let unlabeled = Labels::new();
        let rated = [
            (
                "pgscan_direct",
                "pgscan_direct",
                found.scan_direct,
                &VM_DIRECT_RECLAIM_SCAN_PAGES_PER_SECOND,
            ),
            ("pgscan_kswapd", "pgscan_kswapd", found.scan_kswapd, &VM_KSWAPD_SCAN_PAGES_PER_SECOND),
            (
                "refaults",
                "workingset_refault_anon and _file",
                found.refaults(),
                &VM_WORKINGSET_REFAULTS_PER_SECOND,
            ),
            (
                "compact_stall",
                "compact_stall",
                found.compaction_stalls,
                &VM_COMPACTION_STALLS_PER_SECOND,
            ),
        ];
        for (key, counter, value, metric) in rated {
            let Some(value) = value else {
                missing(
                    context,
                    metric,
                    format!("this kernel does not print {counter} in /proc/vmstat"),
                );
                continue;
            };
            let step = self.rates.rate(key, value, context.elapsed);
            if let Some(rate) = context.settle(metric, &unlabeled, step) {
                buffer.gauge(metric, rate);
            }
        }
        match (found.scanned(), found.stolen()) {
            (Some(scanned), Some(stolen)) => {
                let step = self.efficiency_step(scanned, stolen);
                if let Some(value) =
                    context.settle(&VM_RECLAIM_EFFICIENCY_PERCENT, &unlabeled, step)
                {
                    buffer.gauge(&VM_RECLAIM_EFFICIENCY_PERCENT, value);
                }
            }
            _ => missing(
                context,
                &VM_RECLAIM_EFFICIENCY_PERCENT,
                "this kernel does not print pgscan_kswapd, pgscan_direct, pgsteal_kswapd and pgsteal_direct in /proc/vmstat",
            ),
        }
    }

    fn efficiency_step(&mut self, scanned: u64, stolen: u64) -> Step<f64> {
        let scan = self.rates.delta("scanned", scanned);
        let steal = self.rates.delta("stolen", stolen);
        match (scan, steal) {
            (Step::Reset, _) | (_, Step::Reset) => Step::Reset,
            (Step::Value(scan), Step::Value(steal)) if scan >= MIN_SCANNED_PAGES => {
                Step::Value(efficiency(steal, scan))
            }
            (Step::Value(_), Step::Value(_)) => Step::Stalled,
            _ => Step::Warming,
        }
    }
}

impl Collector for MemoryDepthCollector {
    fn name(&self) -> &'static str {
        "memory-depth"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let mut buffer = SampleBuffer::new(context.at);
        Self::accounting(context, &mut buffer)?;
        self.reclaim(context, &mut buffer);
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{CapabilityState, GapReason, Sample};

    use super::MemoryDepthCollector;
    use crate::testing::{FakeHost, assert_close, has, interruptions, signals, value};
    use crate::{CollectError, Collector};

    const MEMINFO: &str = "\
MemTotal:       16384000 kB
MemAvailable:    8192000 kB
Dirty:               400 kB
Writeback:            20 kB
Slab:             500000 kB
SReclaimable:     300000 kB
SUnreclaim:       200000 kB
PageTables:        40000 kB
CommitLimit:     8192000 kB
Committed_AS:   12288000 kB
HardwareCorrupted:     8 kB
";

    fn vmstat(scan: (u64, u64), steal: (u64, u64), refault: (u64, u64), stalls: u64) -> String {
        format!(
            "nr_free_pages 100\npgscan_kswapd {}\npgscan_direct {}\npgsteal_kswapd {}\n\
             pgsteal_direct {}\nworkingset_refault_anon {}\nworkingset_refault_file {}\n\
             compact_stall {stalls}\npgscan_direct_throttle 9\n",
            scan.0, scan.1, steal.0, steal.1, refault.0, refault.1
        )
    }

    fn host(vmstat: &str) -> FakeHost {
        let host = FakeHost::new();
        host.proc("meminfo", MEMINFO).proc("vmstat", vmstat);
        host
    }

    fn two_rounds(first: &str, second: &str, seconds: u64) -> Vec<Sample> {
        let host = host(first);
        let mut collector = MemoryDepthCollector::new();
        collector.collect(&host.context(0)).unwrap();
        host.proc("vmstat", second);
        collector.collect(&host.context(seconds)).unwrap()
    }

    #[test]
    fn the_accounting_fields_are_reported_in_bytes() {
        let host = host(&vmstat((0, 0), (0, 0), (0, 0), 0));
        let samples = MemoryDepthCollector::new().collect(&host.context(0)).unwrap();
        assert_close(value(&samples, "mem.committed_bytes"), 12_288_000.0 * 1024.0);
        assert_close(value(&samples, "mem.commit_limit_bytes"), 8_192_000.0 * 1024.0);
        assert_close(value(&samples, "mem.commit_ratio"), 1.5);
        assert_close(value(&samples, "mem.slab_bytes"), 500_000.0 * 1024.0);
        assert_close(value(&samples, "mem.slab_reclaimable_bytes"), 300_000.0 * 1024.0);
        assert_close(value(&samples, "mem.slab_unreclaimable_bytes"), 200_000.0 * 1024.0);
        assert_close(value(&samples, "mem.dirty_bytes"), 400.0 * 1024.0);
        assert_close(value(&samples, "mem.writeback_bytes"), 20.0 * 1024.0);
        assert_close(value(&samples, "mem.page_tables_bytes"), 40_000.0 * 1024.0);
        assert_close(value(&samples, "mem.hardware_corrupted_bytes"), 8.0 * 1024.0);
    }

    #[test]
    fn a_zero_commit_limit_has_no_ratio() {
        let host = FakeHost::new();
        host.proc("meminfo", "CommitLimit: 0 kB\nCommitted_AS: 10 kB\n");
        let samples = MemoryDepthCollector::new().collect(&host.context(0)).unwrap();
        assert!(!has(&samples, "mem.commit_ratio"));
        assert_close(value(&samples, "mem.commit_limit_bytes"), 0.0);
    }

    #[test]
    fn a_field_the_kernel_does_not_print_is_unsupported_and_not_zero() {
        let host = FakeHost::new();
        host.proc("meminfo", &MEMINFO.replace("HardwareCorrupted:     8 kB\n", ""));
        let context = host.context(0);
        let samples = MemoryDepthCollector::new().collect(&context).unwrap();
        assert!(!has(&samples, "mem.hardware_corrupted_bytes"));
        let noted = signals(&context);
        assert!(
            noted.contains(&(
                "mem.hardware_corrupted_bytes".to_owned(),
                CapabilityState::Unsupported
            ))
        );
    }

    #[test]
    fn a_meminfo_without_a_known_field_is_a_parse_error() {
        let host = FakeHost::new();
        host.proc("meminfo", "MemTotal: 1 kB\n");
        let error = MemoryDepthCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.to_string().contains("no known fields"));
        host.proc("meminfo", "Slab: many kB\n");
        assert!(MemoryDepthCollector::new().collect(&host.context(0)).is_err());
        host.proc("meminfo", "Slab: 1 MB\n");
        assert!(MemoryDepthCollector::new().collect(&host.context(0)).is_err());
    }

    #[test]
    fn a_missing_meminfo_is_unavailable() {
        let host = FakeHost::new();
        let error = MemoryDepthCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn the_first_round_has_no_rates() {
        let host = host(&vmstat((100, 200), (50, 100), (10, 20), 5));
        let samples = MemoryDepthCollector::new().collect(&host.context(0)).unwrap();
        for name in [
            "vm.direct_reclaim_scan_pages_per_second",
            "vm.kswapd_scan_pages_per_second",
            "vm.reclaim_efficiency_percent",
            "vm.workingset_refaults_per_second",
            "vm.compaction_stalls_per_second",
        ] {
            assert!(!has(&samples, name), "{name}");
        }
    }

    #[test]
    fn later_rounds_report_exact_rates_and_the_reclaim_efficiency() {
        let samples = two_rounds(
            &vmstat((100, 200), (50, 100), (10, 20), 5),
            &vmstat((1_100, 700), (650, 300), (110, 220), 25),
            10,
        );
        assert_close(value(&samples, "vm.kswapd_scan_pages_per_second"), 100.0);
        assert_close(value(&samples, "vm.direct_reclaim_scan_pages_per_second"), 50.0);
        assert_close(value(&samples, "vm.workingset_refaults_per_second"), 30.0);
        assert_close(value(&samples, "vm.compaction_stalls_per_second"), 2.0);
        assert_close(value(&samples, "vm.reclaim_efficiency_percent"), 800.0 / 1500.0 * 100.0);
    }

    #[test]
    fn a_round_that_scanned_few_pages_has_no_efficiency() {
        let samples = two_rounds(
            &vmstat((100, 200), (50, 100), (0, 0), 0),
            &vmstat((130, 260), (80, 160), (0, 0), 0),
            10,
        );
        assert!(!has(&samples, "vm.reclaim_efficiency_percent"));
        assert_close(value(&samples, "vm.kswapd_scan_pages_per_second"), 3.0);
    }

    #[test]
    fn the_efficiency_never_exceeds_one_hundred_percent() {
        let samples = two_rounds(
            &vmstat((0, 0), (0, 0), (0, 0), 0),
            &vmstat((60, 60), (900, 900), (0, 0), 0),
            10,
        );
        assert_close(value(&samples, "vm.reclaim_efficiency_percent"), 100.0);
    }

    #[test]
    fn kernels_before_the_working_set_split_use_the_single_refault_counter() {
        let first = "pgscan_kswapd 0\npgscan_direct 0\npgsteal_kswapd 0\npgsteal_direct 0\n\
                     workingset_refault 100\ncompact_stall 0\n";
        let second = "pgscan_kswapd 0\npgscan_direct 0\npgsteal_kswapd 0\npgsteal_direct 0\n\
                      workingset_refault 300\ncompact_stall 0\n";
        let samples = two_rounds(first, second, 10);
        assert_close(value(&samples, "vm.workingset_refaults_per_second"), 20.0);
    }

    #[test]
    fn counters_the_kernel_does_not_print_are_unsupported_one_by_one() {
        let host = host("nr_free_pages 1\npgscan_kswapd 5\n");
        let context = host.context(0);
        MemoryDepthCollector::new().collect(&context).unwrap();
        let names: Vec<String> = signals(&context).into_iter().map(|(name, _)| name).collect();
        assert_eq!(
            names,
            [
                "vm.direct_reclaim_scan_pages_per_second",
                "vm.workingset_refaults_per_second",
                "vm.compaction_stalls_per_second",
                "vm.reclaim_efficiency_percent",
            ]
        );
    }

    #[test]
    fn a_missing_vmstat_keeps_the_accounting_and_says_what_is_missing() {
        let host = FakeHost::new();
        host.proc("meminfo", MEMINFO);
        let context = host.context(0);
        let samples = MemoryDepthCollector::new().collect(&context).unwrap();
        assert!(has(&samples, "mem.slab_bytes"));
        let noted = signals(&context);
        assert_eq!(noted.len(), 5);
        assert!(noted.iter().all(|(_, state)| *state == CapabilityState::Unsupported));
    }

    #[test]
    fn a_forbidden_vmstat_is_denied_and_the_accounting_is_still_reported() {
        let host = host(&vmstat((0, 0), (0, 0), (0, 0), 0));
        if !host.deny_proc("vmstat") {
            return;
        }
        let context = host.context(0);
        let samples = MemoryDepthCollector::new().collect(&context).unwrap();
        assert!(has(&samples, "mem.dirty_bytes"));
        let noted = signals(&context);
        assert_eq!(noted.len(), 5);
        assert!(noted.iter().all(|(_, state)| *state == CapabilityState::Denied));
    }

    #[test]
    fn an_unreadable_vmstat_degrades_the_collector_and_keeps_the_accounting() {
        let host = FakeHost::new();
        host.proc("meminfo", MEMINFO).proc("vmstat/inner", "x");
        let context = host.context(0);
        let samples = MemoryDepthCollector::new().collect(&context).unwrap();
        assert!(has(&samples, "mem.dirty_bytes"));
        assert_eq!(crate::testing::degradations(&context).len(), 1);
    }

    #[test]
    fn a_counter_reset_interrupts_the_series_and_yields_no_value() {
        let host = host(&vmstat((1_000, 1_000), (900, 900), (500, 500), 90));
        let mut collector = MemoryDepthCollector::new();
        collector.collect(&host.context(0)).unwrap();
        host.proc("vmstat", &vmstat((10, 10), (5, 5), (600, 600), 100));
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "vm.kswapd_scan_pages_per_second"));
        assert!(!has(&samples, "vm.reclaim_efficiency_percent"));
        assert_close(value(&samples, "vm.workingset_refaults_per_second"), 20.0);
        let interrupted = interruptions(&context);
        assert!(
            interrupted
                .contains(&("vm.kswapd_scan_pages_per_second".to_owned(), GapReason::CounterReset))
        );
        assert!(
            interrupted
                .contains(&("vm.reclaim_efficiency_percent".to_owned(), GapReason::CounterReset))
        );
    }

    #[test]
    fn malformed_counters_are_ignored_and_reported_as_unsupported() {
        let host = host("pgscan_kswapd many\npgscan_direct -4\ncompact_stall 1\n");
        let context = host.context(0);
        let samples = MemoryDepthCollector::new().collect(&context).unwrap();
        assert!(!has(&samples, "vm.kswapd_scan_pages_per_second"));
        assert!(signals(&context).len() >= 3);
    }

    #[test]
    fn the_collector_is_named_for_the_registry() {
        assert_eq!(MemoryDepthCollector::new().name(), "memory-depth");
    }

    #[test]
    fn a_parse_error_names_the_file() {
        let host = FakeHost::new();
        host.proc("meminfo", "Dirty: lots kB\n");
        let error: CollectError =
            MemoryDepthCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.to_string().contains("meminfo"));
    }
}
