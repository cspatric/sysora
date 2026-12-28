use std::sync::LazyLock;

use sysora_telemetry::{Metric, Unit};

use crate::metric::define_metrics;
use crate::sources_metric;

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

    NET_UDP_IN_ERRORS_PER_SECOND = gauge("net.udp_in_errors_per_second", CountPerSecond);
    NET_UDP_RCVBUF_ERRORS_PER_SECOND = gauge("net.udp_rcvbuf_errors_per_second", CountPerSecond);
    NET_UDP_SNDBUF_ERRORS_PER_SECOND = gauge("net.udp_sndbuf_errors_per_second", CountPerSecond);
    NET_TCP_LISTEN_OVERFLOWS_PER_SECOND = gauge("net.tcp_listen_overflows_per_second", CountPerSecond);
    NET_TCP_LISTEN_DROPS_PER_SECOND = gauge("net.tcp_listen_drops_per_second", CountPerSecond);
    NET_TCP_TIMEOUTS_PER_SECOND = gauge("net.tcp_timeouts_per_second", CountPerSecond);
    NET_TCP_BACKLOG_DROPS_PER_SECOND = gauge("net.tcp_backlog_drops_per_second", CountPerSecond);
    NET_TCP_ABORT_ON_MEMORY_PER_SECOND = gauge("net.tcp_abort_on_memory_per_second", CountPerSecond);
    NET_TCP_MEMORY_PRESSURES_PER_SECOND = gauge("net.tcp_memory_pressures_per_second", CountPerSecond);
    NET_TCP_RCVQ_DROPS_PER_SECOND = gauge("net.tcp_rcvq_drops_per_second", CountPerSecond);
    NET_TCP_SYNCOOKIES_SENT_PER_SECOND = gauge("net.tcp_syncookies_sent_per_second", CountPerSecond);
    NET_IP_IN_NO_ROUTES_PER_SECOND = gauge("net.ip_in_no_routes_per_second", CountPerSecond);
    NET_IP_IN_CSUM_ERRORS_PER_SECOND = gauge("net.ip_in_csum_errors_per_second", CountPerSecond);
    NET_SOFTNET_PROCESSED_PER_SECOND = gauge("net.softnet_processed_per_second", CountPerSecond);
    NET_SOFTNET_DROPPED_PER_SECOND = gauge("net.softnet_dropped_per_second", CountPerSecond);
    NET_SOFTNET_TIME_SQUEEZED_PER_SECOND = gauge("net.softnet_time_squeezed_per_second", CountPerSecond);
    NET_SOFTNET_BACKLOG_MAX = gauge("net.softnet_backlog_max", Count);
    NET_TCP_SOCKETS = gauge("net.tcp_sockets", Count);
    NET_TCP_RECV_QUEUE_BYTES = gauge("net.tcp_recv_queue_bytes", Bytes);
    NET_TCP_SEND_QUEUE_BYTES = gauge("net.tcp_send_queue_bytes", Bytes);
    NET_TCP_RECV_QUEUE_MAX_BYTES = gauge("net.tcp_recv_queue_max_bytes", Bytes);
    NET_TCP_SEND_QUEUE_MAX_BYTES = gauge("net.tcp_send_queue_max_bytes", Bytes);
    NET_TCP_ACCEPT_QUEUE_MAX = gauge("net.tcp_accept_queue_max", Count);
    NET_UDP_SOCKETS = gauge("net.udp_sockets", Count);
    NET_UDP_RECV_QUEUE_BYTES = gauge("net.udp_recv_queue_bytes", Bytes);
    NET_UDP_RECV_QUEUE_MAX_BYTES = gauge("net.udp_recv_queue_max_bytes", Bytes);
    NET_CONNTRACK_ENTRIES = gauge("net.conntrack_entries", Count);
    NET_CONNTRACK_INSERT_FAILED_PER_SECOND = gauge("net.conntrack_insert_failed_per_second", CountPerSecond);
    NET_CONNTRACK_DROP_PER_SECOND = gauge("net.conntrack_drop_per_second", CountPerSecond);
    NET_CONNTRACK_EARLY_DROP_PER_SECOND = gauge("net.conntrack_early_drop_per_second", CountPerSecond);
    NET_CONNTRACK_INVALID_PER_SECOND = gauge("net.conntrack_invalid_per_second", CountPerSecond);

    UNIT_COUNT = gauge("unit.count", Count);
    UNIT_POPULATED_COUNT = gauge("unit.populated_count", Count);
    UNIT_TEMPLATE_INSTANCES = gauge("unit.template_instances", Count);
    UNIT_USER_SLICES = gauge("unit.user_slices", Count);
    UNIT_FROZEN_COUNT = gauge("unit.frozen_count", Count);

    HW_TEMPERATURE_MILLICELSIUS = gauge("hw.temperature_millicelsius", Count);
    HW_EDAC_CORRECTED_ERRORS_TOTAL = counter("hw.edac_corrected_errors_total", Count);
    HW_EDAC_UNCORRECTED_ERRORS_TOTAL = counter("hw.edac_uncorrected_errors_total", Count);
    HW_THERMAL_THROTTLE_EVENTS_TOTAL = counter("hw.thermal_throttle_events_total", Count);
    HW_POWER_SUPPLY_CAPACITY_PERCENT = gauge("hw.power_supply_capacity_percent", Percent);
    HW_POWER_SUPPLY_ONLINE = gauge("hw.power_supply_online", Count);

    HTTP_CHECK_UP = gauge("http.check_up", Count);
    HTTP_CHECK_STATUS = gauge("http.check_status", Count);
    HTTP_CHECK_LATENCY_SECONDS = gauge("http.check_latency_seconds", Seconds);

    GIT_HEAD_AGE_SECONDS = gauge("git.head_age_seconds", Seconds);
    GIT_HEAD_DETACHED = gauge("git.head_detached", Count);

    KERNEL_LOG_RECORDS_TOTAL = counter("kernel.log_records_total", Count);
    KERNEL_LOG_DROPPED_TOTAL = counter("kernel.log_dropped_total", Count);
    KERNEL_LOG_MALFORMED_TOTAL = counter("kernel.log_malformed_total", Count);
    KERNEL_LOG_EVENTS_UNREPORTED_TOTAL = counter("kernel.log_events_unreported_total", Count);
    KERNEL_LOG_OOM_KILLS_TOTAL = counter("kernel.log_oom_kills_total", Count);
    KERNEL_LOG_BLOCK_IO_ERRORS_TOTAL = counter("kernel.log_block_io_errors_total", Count);
    KERNEL_LOG_FILESYSTEM_ERRORS_TOTAL = counter("kernel.log_filesystem_errors_total", Count);
    KERNEL_LOG_HARDWARE_ERRORS_TOTAL = counter("kernel.log_hardware_errors_total", Count);
    KERNEL_LOG_SEGFAULTS_TOTAL = counter("kernel.log_segfaults_total", Count);
    KERNEL_LOG_LOCKUPS_TOTAL = counter("kernel.log_lockups_total", Count);
    KERNEL_LOG_ALLOCATION_FAILURES_TOTAL = counter("kernel.log_allocation_failures_total", Count);
}

pub fn optional_catalog() -> &'static [Metric] {
    static CATALOG: LazyLock<Vec<Metric>> =
        LazyLock::new(|| ALL.iter().chain(sources_metric::catalog()).cloned().collect());
    &CATALOG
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
