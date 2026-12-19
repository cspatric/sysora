use sysora_telemetry::{Metric, Unit};

macro_rules! define_metrics {
    ($($name:ident = $kind:ident($metric:literal, $unit:ident);)+) => {
        $(pub const $name: Metric = Metric::$kind($metric, Unit::$unit);)+

        static ALL: &[Metric] = &[$($name),+];
    };
}

define_metrics! {
    MEM_TOTAL_BYTES = gauge("mem.total_bytes", Bytes);
    MEM_AVAILABLE_BYTES = gauge("mem.available_bytes", Bytes);
    MEM_USED_PERCENT = gauge("mem.used_percent", Percent);
    SWAP_TOTAL_BYTES = gauge("swap.total_bytes", Bytes);
    SWAP_USED_BYTES = gauge("swap.used_bytes", Bytes);
    SWAP_USED_PERCENT = gauge("swap.used_percent", Percent);

    VM_OOM_KILLS_TOTAL = counter("vm.oom_kills_total", Count);
    VM_MAJOR_FAULTS_PER_SECOND = gauge("vm.major_faults_per_second", CountPerSecond);
    VM_SWAP_IN_PAGES_PER_SECOND = gauge("vm.swap_in_pages_per_second", CountPerSecond);
    VM_SWAP_OUT_PAGES_PER_SECOND = gauge("vm.swap_out_pages_per_second", CountPerSecond);
    VM_RECLAIM_STALLS_PER_SECOND = gauge("vm.reclaim_stalls_per_second", CountPerSecond);

    PRESSURE_SOME_AVG10 = gauge("pressure.some_avg10", Percent);
    PRESSURE_SOME_AVG60 = gauge("pressure.some_avg60", Percent);
    PRESSURE_SOME_AVG300 = gauge("pressure.some_avg300", Percent);
    PRESSURE_FULL_AVG10 = gauge("pressure.full_avg10", Percent);
    PRESSURE_FULL_AVG60 = gauge("pressure.full_avg60", Percent);
    PRESSURE_FULL_AVG300 = gauge("pressure.full_avg300", Percent);
    PRESSURE_SOME_STALL_PERCENT = gauge("pressure.some_stall_percent", Percent);
    PRESSURE_FULL_STALL_PERCENT = gauge("pressure.full_stall_percent", Percent);

    LOAD_1M = gauge("load.1m", Count);
    LOAD_5M = gauge("load.5m", Count);
    LOAD_15M = gauge("load.15m", Count);
    LOAD_PER_CORE_1M = gauge("load.per_core_1m", Count);

    HOST_UPTIME_SECONDS = gauge("host.uptime_seconds", Seconds);

    CPU_CORES = gauge("cpu.cores", Cores);
    CPU_USAGE_PERCENT = gauge("cpu.usage_percent", Percent);
    CPU_USER_PERCENT = gauge("cpu.user_percent", Percent);
    CPU_SYSTEM_PERCENT = gauge("cpu.system_percent", Percent);
    CPU_IOWAIT_PERCENT = gauge("cpu.iowait_percent", Percent);
    CPU_STEAL_PERCENT = gauge("cpu.steal_percent", Percent);
    CPU_CONTEXT_SWITCHES_PER_SECOND = gauge("cpu.context_switches_per_second", CountPerSecond);
    CPU_PROCS_RUNNING = gauge("cpu.procs_running", Count);
    CPU_PROCS_BLOCKED = gauge("cpu.procs_blocked", Count);

    FS_SIZE_BYTES = gauge("fs.size_bytes", Bytes);
    FS_AVAIL_BYTES = gauge("fs.avail_bytes", Bytes);
    FS_USED_PERCENT = gauge("fs.used_percent", Percent);
    FS_INODES_USED_PERCENT = gauge("fs.inodes_used_percent", Percent);
    FS_READ_ONLY = gauge("fs.read_only", Count);

    DISK_READ_BYTES_PER_SECOND = gauge("disk.read_bytes_per_second", BytesPerSecond);
    DISK_WRITE_BYTES_PER_SECOND = gauge("disk.write_bytes_per_second", BytesPerSecond);
    DISK_READ_OPS_PER_SECOND = gauge("disk.read_ops_per_second", CountPerSecond);
    DISK_WRITE_OPS_PER_SECOND = gauge("disk.write_ops_per_second", CountPerSecond);
    DISK_BUSY_PERCENT = gauge("disk.busy_percent", Percent);
    DISK_QUEUE_DEPTH = gauge("disk.queue_depth", Count);
    DISK_READ_LATENCY_SECONDS = gauge("disk.read_latency_seconds", Seconds);
    DISK_WRITE_LATENCY_SECONDS = gauge("disk.write_latency_seconds", Seconds);

    NET_RX_BYTES_PER_SECOND = gauge("net.rx_bytes_per_second", BytesPerSecond);
    NET_TX_BYTES_PER_SECOND = gauge("net.tx_bytes_per_second", BytesPerSecond);
    NET_RX_PACKETS_PER_SECOND = gauge("net.rx_packets_per_second", CountPerSecond);
    NET_TX_PACKETS_PER_SECOND = gauge("net.tx_packets_per_second", CountPerSecond);
    NET_RX_ERRORS_PER_SECOND = gauge("net.rx_errors_per_second", CountPerSecond);
    NET_TX_ERRORS_PER_SECOND = gauge("net.tx_errors_per_second", CountPerSecond);
    NET_RX_DROPPED_PER_SECOND = gauge("net.rx_dropped_per_second", CountPerSecond);
    NET_TX_DROPPED_PER_SECOND = gauge("net.tx_dropped_per_second", CountPerSecond);
    NET_LINK_UP = gauge("net.link_up", Count);

    NET_TCP_ESTABLISHED = gauge("net.tcp_established", Count);
    NET_TCP_RETRANSMITS_PER_SECOND = gauge("net.tcp_retransmits_per_second", CountPerSecond);
    NET_TCP_RESETS_PER_SECOND = gauge("net.tcp_resets_per_second", CountPerSecond);
    NET_TCP_ERRORS_PER_SECOND = gauge("net.tcp_errors_per_second", CountPerSecond);
    NET_TCP_RETRANSMIT_PERCENT = gauge("net.tcp_retransmit_percent", Percent);

    KERNEL_FILE_HANDLES_PERCENT = gauge("kernel.file_handles_percent", Percent);
    KERNEL_CONNTRACK_PERCENT = gauge("kernel.conntrack_percent", Percent);
    KERNEL_TASKS = gauge("kernel.tasks", Count);
    KERNEL_TASKS_PERCENT = gauge("kernel.tasks_percent", Percent);

    CGROUP_MEMORY_CURRENT_BYTES = gauge("cgroup.memory_current_bytes", Bytes);
    CGROUP_MEMORY_WORKING_SET_BYTES = gauge("cgroup.memory_working_set_bytes", Bytes);
    CGROUP_MEMORY_LIMIT_BYTES = gauge("cgroup.memory_limit_bytes", Bytes);
    CGROUP_MEMORY_USED_PERCENT = gauge("cgroup.memory_used_percent", Percent);
    CGROUP_MEMORY_OOM_KILLS_TOTAL = counter("cgroup.memory_oom_kills_total", Count);
    CGROUP_MEMORY_LIMIT_HITS_TOTAL = counter("cgroup.memory_limit_hits_total", Count);
    CGROUP_CPU_USAGE_CORES = gauge("cgroup.cpu_usage_cores", Cores);
    CGROUP_CPU_LIMIT_CORES = gauge("cgroup.cpu_limit_cores", Cores);
    CGROUP_CPU_THROTTLED_PERCENT = gauge("cgroup.cpu_throttled_percent", Percent);
    CGROUP_PIDS_CURRENT = gauge("cgroup.pids_current", Count);
    CGROUP_PIDS_LIMIT = gauge("cgroup.pids_limit", Count);
    CGROUP_PIDS_USED_PERCENT = gauge("cgroup.pids_used_percent", Percent);
    CGROUP_PRESSURE_SOME_AVG10 = gauge("cgroup.pressure_some_avg10", Percent);
    CGROUP_PRESSURE_FULL_AVG10 = gauge("cgroup.pressure_full_avg10", Percent);
    CGROUP_PRESSURE_SOME_STALL_PERCENT = gauge("cgroup.pressure_some_stall_percent", Percent);
    CGROUP_PRESSURE_FULL_STALL_PERCENT = gauge("cgroup.pressure_full_stall_percent", Percent);
    CGROUP_MEMORY_HIGH_EVENTS_TOTAL = counter("cgroup.memory_high_events_total", Count);
    CGROUP_PIDS_LIMIT_HITS_TOTAL = counter("cgroup.pids_limit_hits_total", Count);
    CGROUP_IO_READ_BYTES_PER_SECOND = gauge("cgroup.io_read_bytes_per_second", BytesPerSecond);
    CGROUP_IO_WRITE_BYTES_PER_SECOND = gauge("cgroup.io_write_bytes_per_second", BytesPerSecond);

    PROCESS_CPU_CORES = gauge("process.cpu_cores", Cores);
    PROCESS_MEMORY_RSS_BYTES = gauge("process.memory_rss_bytes", Bytes);
    PROCESS_MEMORY_PSS_BYTES = gauge("process.memory_pss_bytes", Bytes);
    PROCESS_MEMORY_GROWTH_BYTES_PER_SECOND =
        gauge("process.memory_growth_bytes_per_second", BytesPerSecond);
    PROCESS_IO_READ_BYTES_PER_SECOND = gauge("process.io_read_bytes_per_second", BytesPerSecond);
    PROCESS_IO_WRITE_BYTES_PER_SECOND = gauge("process.io_write_bytes_per_second", BytesPerSecond);
    PROCESS_OPEN_FILES = gauge("process.open_files", Count);
    PROCESS_THREADS = gauge("process.threads", Count);
    PROCESS_COUNT = gauge("process.count", Count);
    PROCESS_SCAN_COVERAGE_PERCENT = gauge("process.scan_coverage_percent", Percent);
    PROCESS_SCAN_DURATION_SECONDS = gauge("process.scan_duration_seconds", Seconds);
    PROCESS_SCAN_READS = gauge("process.scan_reads", Count);

    AGENT_MEMORY_RSS_BYTES = gauge("agent.memory_rss_bytes", Bytes);
    AGENT_CPU_PERCENT = gauge("agent.cpu_percent", Percent);
    AGENT_OPEN_FILES = gauge("agent.open_files", Count);
    AGENT_THREADS = gauge("agent.threads", Count);
}

pub fn catalog() -> &'static [Metric] {
    ALL
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use sysora_telemetry::{Metric, MetricKind, Unit};

    use super::catalog;

    fn is_first_segment(segment: &str) -> bool {
        let mut characters = segment.chars();
        characters.next().is_some_and(|first| first.is_ascii_lowercase())
            && characters.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    }

    fn is_later_segment(segment: &str) -> bool {
        !segment.is_empty()
            && segment.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    }

    #[test]
    fn names_are_unique() {
        let names: BTreeSet<&str> = catalog().iter().map(Metric::name).collect();
        assert_eq!(names.len(), catalog().len());
    }

    #[test]
    fn names_are_dotted_lower_snake_case() {
        for metric in catalog() {
            let mut segments = metric.name().split('.');
            let first = segments.next().unwrap();
            let rest: Vec<&str> = segments.collect();
            assert!(is_first_segment(first), "{}", metric.name());
            assert!(!rest.is_empty(), "{}", metric.name());
            assert!(rest.iter().all(|segment| is_later_segment(segment)), "{}", metric.name());
        }
    }

    #[test]
    fn units_follow_the_name_suffix() {
        for metric in catalog() {
            let name = metric.name();
            let expected = if name.ends_with("_bytes_per_second") {
                Some(Unit::BytesPerSecond)
            } else if name.ends_with("_per_second") {
                Some(Unit::CountPerSecond)
            } else if name.ends_with("_bytes") {
                Some(Unit::Bytes)
            } else if name.ends_with("_percent") {
                Some(Unit::Percent)
            } else if name.ends_with("_seconds") {
                Some(Unit::Seconds)
            } else {
                None
            };
            if let Some(unit) = expected {
                assert_eq!(metric.unit(), unit, "{name}");
            }
        }
    }

    #[test]
    fn only_counters_end_in_total() {
        for metric in catalog() {
            let is_total = metric.name().ends_with("_total");
            assert_eq!(metric.kind() == MetricKind::Counter, is_total, "{}", metric.name());
        }
    }

    #[test]
    fn constants_match_the_catalog() {
        assert_eq!(super::MEM_USED_PERCENT.name(), "mem.used_percent");
        assert!(catalog().contains(&super::CGROUP_MEMORY_OOM_KILLS_TOTAL));
    }
}
