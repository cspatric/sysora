use sysora_telemetry::{Metric, Unit};

use crate::metric::define_metrics;

define_metrics! {
    MEM_COMMITTED_BYTES = gauge("mem.committed_bytes", Bytes);
    MEM_COMMIT_LIMIT_BYTES = gauge("mem.commit_limit_bytes", Bytes);
    MEM_COMMIT_RATIO = gauge("mem.commit_ratio", Ratio);
    MEM_SLAB_BYTES = gauge("mem.slab_bytes", Bytes);
    MEM_SLAB_RECLAIMABLE_BYTES = gauge("mem.slab_reclaimable_bytes", Bytes);
    MEM_SLAB_UNRECLAIMABLE_BYTES = gauge("mem.slab_unreclaimable_bytes", Bytes);
    MEM_DIRTY_BYTES = gauge("mem.dirty_bytes", Bytes);
    MEM_WRITEBACK_BYTES = gauge("mem.writeback_bytes", Bytes);
    MEM_PAGE_TABLES_BYTES = gauge("mem.page_tables_bytes", Bytes);
    MEM_HARDWARE_CORRUPTED_BYTES = gauge("mem.hardware_corrupted_bytes", Bytes);
    VM_DIRECT_RECLAIM_SCAN_PAGES_PER_SECOND =
        gauge("vm.direct_reclaim_scan_pages_per_second", CountPerSecond);
    VM_KSWAPD_SCAN_PAGES_PER_SECOND = gauge("vm.kswapd_scan_pages_per_second", CountPerSecond);
    VM_RECLAIM_EFFICIENCY_PERCENT = gauge("vm.reclaim_efficiency_percent", Percent);
    VM_WORKINGSET_REFAULTS_PER_SECOND = gauge("vm.workingset_refaults_per_second", CountPerSecond);
    VM_COMPACTION_STALLS_PER_SECOND = gauge("vm.compaction_stalls_per_second", CountPerSecond);

    CPU_CORE_USAGE_PERCENT = gauge("cpu.core_usage_percent", Percent);
    CPU_CORE_SOFTIRQ_PERCENT = gauge("cpu.core_softirq_percent", Percent);
    CPU_CORE_STEAL_PERCENT = gauge("cpu.core_steal_percent", Percent);
    CPU_BUSIEST_CORE_PERCENT = gauge("cpu.busiest_core_percent", Percent);

    DISK_DISCARD_BYTES_PER_SECOND = gauge("disk.discard_bytes_per_second", BytesPerSecond);
    DISK_DISCARD_OPS_PER_SECOND = gauge("disk.discard_ops_per_second", CountPerSecond);
    DISK_DISCARD_LATENCY_SECONDS = gauge("disk.discard_latency_seconds", Seconds);
    DISK_FLUSH_OPS_PER_SECOND = gauge("disk.flush_ops_per_second", CountPerSecond);
    DISK_FLUSH_LATENCY_SECONDS = gauge("disk.flush_latency_seconds", Seconds);

    RAID_ACTIVE = gauge("raid.active", Count);
    RAID_BROKEN = gauge("raid.broken", Count);
    RAID_DISKS = gauge("raid.disks", Count);
    RAID_DEGRADED_DISKS = gauge("raid.degraded_disks", Count);
    RAID_FAILED_MEMBERS = gauge("raid.failed_members", Count);
    RAID_SYNC_PROGRESS_PERCENT = gauge("raid.sync_progress_percent", Percent);
}

pub fn optional_catalog() -> &'static [Metric] {
    ALL
}

#[cfg(test)]
mod tests {
    use super::optional_catalog;
    use crate::catalog;
    use crate::testing::assert_catalog_conventions;

    #[test]
    fn the_optional_catalog_follows_the_naming_conventions() {
        assert_catalog_conventions(optional_catalog());
    }

    #[test]
    fn no_optional_metric_reuses_the_name_of_a_default_one() {
        for metric in optional_catalog() {
            assert!(!catalog().iter().any(|known| known.name() == metric.name()), "{metric:?}");
        }
    }
}
