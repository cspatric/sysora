use std::time::Duration;

use crate::{AnomalyRule, Comparison, Domain, ForecastRule, ThresholdRule};

const MIB: f64 = 1024.0 * 1024.0;

fn above(id: &str, description: &str, metric: &str, domain: Domain) -> ThresholdRule {
    ThresholdRule::new(id, description, metric, domain, Comparison::Above)
}

fn memory_rules() -> Vec<ThresholdRule> {
    vec![
        above("memory.high_usage", "Memory usage is high", "mem.used_percent", Domain::Memory)
            .warn(90.0)
            .crit(97.0),
        above("memory.swap_usage", "Swap usage is high", "swap.used_percent", Domain::Memory)
            .warn(50.0)
            .crit(80.0),
        above(
            "memory.oom_kill",
            "The kernel killed a process for lack of memory",
            "vm.oom_kills_total",
            Domain::Memory,
        )
        .crit(0.0)
        .on_delta()
        .sustain(1, 6),
        above(
            "memory.reclaim_stalls",
            "Processes are stalling on memory reclaim",
            "vm.reclaim_stalls_per_second",
            Domain::Memory,
        )
        .warn(5.0)
        .crit(50.0),
        above(
            "memory.pressure",
            "Tasks are stalled waiting for memory",
            "pressure.some_avg10",
            Domain::Memory,
        )
        .labeled("resource", "memory")
        .warn(10.0)
        .crit(40.0),
        above(
            "memory.pressure_full",
            "All tasks are stalled waiting for memory",
            "pressure.full_avg10",
            Domain::Memory,
        )
        .labeled("resource", "memory")
        .warn(5.0)
        .crit(20.0),
    ]
}

fn cpu_rules() -> Vec<ThresholdRule> {
    vec![
        above(
            "cpu.pressure",
            "Tasks are waiting for CPU",
            "pressure.some_stall_percent",
            Domain::Cpu,
        )
        .labeled("resource", "cpu")
        .warn(50.0)
        .crit(80.0)
        .sustain(6, 3),
        above("cpu.load", "Load per core is high", "load.per_core_1m", Domain::Cpu)
            .warn(2.0)
            .crit(4.0)
            .sustain(6, 3),
        above(
            "cpu.steal",
            "The hypervisor is taking CPU time from this machine",
            "cpu.steal_percent",
            Domain::Cpu,
        )
        .warn(10.0)
        .crit(25.0)
        .sustain(6, 3),
        above("cpu.iowait", "CPUs are idle waiting on I/O", "cpu.iowait_percent", Domain::Cpu)
            .warn(30.0)
            .crit(60.0)
            .sustain(6, 3),
    ]
}

fn storage_rules() -> Vec<ThresholdRule> {
    vec![
        above(
            "storage.filesystem_full",
            "Filesystem is nearly full",
            "fs.used_percent",
            Domain::Storage,
        )
        .warn(85.0)
        .crit(95.0),
        above(
            "storage.inodes_full",
            "Filesystem is running out of inodes",
            "fs.inodes_used_percent",
            Domain::Storage,
        )
        .warn(85.0)
        .crit(95.0),
        above(
            "storage.read_only",
            "A filesystem turned read-only",
            "fs.read_only",
            Domain::Storage,
        )
        .warn(0.0)
        .at_onset()
        .sustain(1, 3),
        above("storage.disk_busy", "Disk is saturated", "disk.busy_percent", Domain::Storage)
            .warn(90.0)
            .crit(99.0)
            .sustain(6, 3),
        above(
            "storage.read_latency",
            "Disk reads are slow",
            "disk.read_latency_seconds",
            Domain::Storage,
        )
        .warn(0.1)
        .crit(0.5),
        above(
            "storage.write_latency",
            "Disk writes are slow",
            "disk.write_latency_seconds",
            Domain::Storage,
        )
        .warn(0.1)
        .crit(0.5),
        above(
            "storage.pressure",
            "Tasks are stalled waiting for I/O",
            "pressure.some_avg10",
            Domain::Storage,
        )
        .labeled("resource", "io")
        .warn(20.0)
        .crit(60.0),
    ]
}

fn network_rules() -> Vec<ThresholdRule> {
    vec![
        above(
            "network.tcp_retransmits",
            "TCP is retransmitting many segments",
            "net.tcp_retransmit_percent",
            Domain::Network,
        )
        .warn(2.0)
        .crit(10.0),
        above(
            "network.receive_errors",
            "An interface is receiving damaged packets",
            "net.rx_errors_per_second",
            Domain::Network,
        )
        .warn(1.0)
        .crit(100.0),
        above(
            "network.transmit_errors",
            "An interface is failing to send packets",
            "net.tx_errors_per_second",
            Domain::Network,
        )
        .warn(1.0)
        .crit(100.0),
        above(
            "network.receive_drops",
            "An interface is dropping received packets",
            "net.rx_dropped_per_second",
            Domain::Network,
        )
        .warn(10.0)
        .crit(1_000.0),
        above(
            "network.transmit_drops",
            "An interface is dropping packets to send",
            "net.tx_dropped_per_second",
            Domain::Network,
        )
        .warn(10.0)
        .crit(1_000.0),
    ]
}

fn kernel_rules() -> Vec<ThresholdRule> {
    vec![
        above(
            "kernel.file_handles",
            "The file handle table is nearly full",
            "kernel.file_handles_percent",
            Domain::Kernel,
        )
        .warn(80.0)
        .crit(95.0),
        above(
            "kernel.conntrack",
            "The connection tracking table is nearly full",
            "kernel.conntrack_percent",
            Domain::Kernel,
        )
        .warn(80.0)
        .crit(95.0),
        above(
            "kernel.tasks",
            "The task table is nearly full",
            "kernel.tasks_percent",
            Domain::Kernel,
        )
        .warn(80.0)
        .crit(95.0),
    ]
}

fn container_rules() -> Vec<ThresholdRule> {
    vec![
        above(
            "container.memory_near_limit",
            "Container memory is near its limit",
            "cgroup.memory_used_percent",
            Domain::Container,
        )
        .warn(85.0)
        .crit(95.0),
        above(
            "container.oom_kill",
            "A process in the container was killed for lack of memory",
            "cgroup.memory_oom_kills_total",
            Domain::Container,
        )
        .crit(0.0)
        .on_delta()
        .sustain(1, 6),
        above(
            "container.cpu_throttled",
            "Container CPU is being throttled",
            "cgroup.cpu_throttled_percent",
            Domain::Container,
        )
        .warn(25.0)
        .crit(60.0)
        .sustain(6, 3),
        above(
            "container.pids_near_limit",
            "Container is close to its process limit",
            "cgroup.pids_used_percent",
            Domain::Container,
        )
        .warn(80.0)
        .crit(95.0),
        above(
            "container.memory_pressure",
            "Container tasks are stalled waiting for memory",
            "cgroup.pressure_some_avg10",
            Domain::Container,
        )
        .labeled("resource", "memory")
        .warn(10.0)
        .crit(40.0),
    ]
}

fn agent_rules() -> Vec<ThresholdRule> {
    vec![
        above(
            "agent.memory",
            "The Sysora agent is using more memory than its budget",
            "agent.memory_rss_bytes",
            Domain::Agent,
        )
        .warn(150.0 * MIB)
        .crit(250.0 * MIB),
        above(
            "agent.cpu",
            "The Sysora agent is using more CPU than its budget",
            "agent.cpu_percent",
            Domain::Agent,
        )
        .warn(5.0)
        .crit(25.0)
        .sustain(6, 3),
        above(
            "agent.slow_rounds",
            "Collection rounds are taking too long",
            "agent.tick_duration_seconds",
            Domain::Agent,
        )
        .warn(2.0)
        .crit(5.0)
        .sustain(3, 3),
        above(
            "agent.collector_errors",
            "Collectors are failing with errors",
            "agent.collector_errors",
            Domain::Agent,
        )
        .warn(0.0)
        .sustain(3, 3),
        above(
            "agent.dropped_samples",
            "The agent is dropping samples",
            "agent.samples_rejected_total",
            Domain::Agent,
        )
        .warn(0.0)
        .on_delta()
        .sustain(2, 6),
        above(
            "agent.sink_errors",
            "Records cannot be delivered to a sink",
            "agent.sink_errors_total",
            Domain::Agent,
        )
        .warn(0.0)
        .on_delta()
        .sustain(1, 3),
        above(
            "agent.observer_faults",
            "An observer is failing",
            "agent.observer_faults_total",
            Domain::Agent,
        )
        .warn(0.0)
        .on_delta()
        .sustain(1, 6),
        above(
            "agent.observers_disabled",
            "An observer was disabled after repeated failures",
            "agent.observers_disabled",
            Domain::Agent,
        )
        .warn(0.0)
        .sustain(1, 1),
        above(
            "agent.models_rejected",
            "A model of the installed pack was rejected",
            "agent.models_rejected",
            Domain::Agent,
        )
        .warn(0.0)
        .sustain(1, 1),
    ]
}

pub fn default_threshold_rules() -> Vec<ThresholdRule> {
    [
        memory_rules(),
        cpu_rules(),
        storage_rules(),
        network_rules(),
        kernel_rules(),
        container_rules(),
        agent_rules(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn exhaustion(
    id: &str,
    description: &str,
    metric: &str,
    domain: Domain,
    limit: f64,
    warning_within: Duration,
    critical_within: Duration,
) -> ForecastRule {
    let mut rule = ForecastRule::new(id, description, metric, domain, limit)
        .horizons(warning_within, critical_within)
        .sustain(6, 6);
    rule.window = 180;
    rule.min_points = 60;
    rule.min_r_squared = 0.9;
    rule
}

pub fn default_forecast_rules() -> Vec<ForecastRule> {
    const HOUR: u64 = 3_600;
    vec![
        exhaustion(
            "storage.filesystem_forecast",
            "Filesystem will run out of space",
            "fs.avail_bytes",
            Domain::Storage,
            0.0,
            Duration::from_secs(24 * HOUR),
            Duration::from_secs(4 * HOUR),
        ),
        exhaustion(
            "storage.inodes_forecast",
            "Filesystem will run out of inodes",
            "fs.inodes_used_percent",
            Domain::Storage,
            100.0,
            Duration::from_secs(24 * HOUR),
            Duration::from_secs(4 * HOUR),
        ),
        exhaustion(
            "memory.exhaustion_forecast",
            "Available memory will run out",
            "mem.available_bytes",
            Domain::Memory,
            0.0,
            Duration::from_secs(HOUR),
            Duration::from_secs(15 * 60),
        ),
        exhaustion(
            "container.memory_forecast",
            "Container memory will reach its limit",
            "cgroup.memory_used_percent",
            Domain::Container,
            100.0,
            Duration::from_secs(HOUR),
            Duration::from_secs(15 * 60),
        ),
    ]
}

pub fn default_anomaly_rules() -> Vec<AnomalyRule> {
    let rule = |id: &str, description: &str, metric: &str, domain: Domain, scale: f64| {
        AnomalyRule::new(id, description, metric, domain)
            .scale(scale)
            .deviations(8.0, 16.0)
            .sustain(3, 3)
    };
    vec![
        rule(
            "storage.read_latency_anomaly",
            "Disk read latency spiked above its baseline",
            "disk.read_latency_seconds",
            Domain::Storage,
            0.005,
        ),
        rule(
            "storage.write_latency_anomaly",
            "Disk write latency spiked above its baseline",
            "disk.write_latency_seconds",
            Domain::Storage,
            0.005,
        ),
        rule(
            "network.retransmit_anomaly",
            "TCP retransmits spiked above their baseline",
            "net.tcp_retransmit_percent",
            Domain::Network,
            0.5,
        ),
        rule(
            "cpu.load_anomaly",
            "Load spiked above its baseline",
            "load.per_core_1m",
            Domain::Cpu,
            0.25,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{default_anomaly_rules, default_forecast_rules, default_threshold_rules};
    use crate::testing::Harness;
    use crate::{Phase, Rule, ThresholdObserver};

    #[test]
    fn every_default_rule_is_valid() {
        for rule in default_threshold_rules() {
            assert!(rule.validate().is_ok(), "{} is invalid", rule.id);
        }
        for rule in default_forecast_rules() {
            assert!(rule.validate().is_ok(), "{} is invalid", rule.id);
        }
        for rule in default_anomaly_rules() {
            assert!(rule.validate().is_ok(), "{} is invalid", rule.id);
        }
    }

    #[test]
    fn rule_ids_are_unique_across_every_default_set() {
        let mut ids = BTreeSet::new();
        let all = default_threshold_rules()
            .into_iter()
            .map(|rule| rule.id)
            .chain(default_forecast_rules().into_iter().map(|rule| rule.id))
            .chain(default_anomaly_rules().into_iter().map(|rule| rule.id));
        for id in all {
            assert!(ids.insert(id.clone()), "{id} is defined twice");
        }
        assert!(ids.len() > 30);
    }

    #[test]
    fn forecast_windows_fit_the_default_series_capacity() {
        let capacity = sysora_event_engine::StoreLimits::default().capacity_per_series.get();
        for rule in default_forecast_rules() {
            assert!(rule.window <= capacity, "{} needs more history than is kept", rule.id);
        }
        for rule in default_anomaly_rules() {
            assert!(rule.window < capacity, "{} needs more history than is kept", rule.id);
        }
    }

    #[test]
    fn the_default_read_only_rule_raises_only_for_a_filesystem_that_turns_read_only() {
        let rule = default_threshold_rules()
            .into_iter()
            .find(|rule| rule.id == "storage.read_only")
            .unwrap();
        let mut observer = ThresholdObserver::new(vec![rule]);
        let mut harness = Harness::new();
        let mut findings = Vec::new();
        for data in [0.0, 0.0, 1.0, 1.0, 1.0] {
            harness.feed("fs.read_only", &[("mount", "/")], 1.0);
            harness.feed("fs.read_only", &[("mount", "/data")], data);
            findings.extend(harness.observe(&mut observer).into_parts().0);
            harness.tick();
        }
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].phase, Phase::Raised);
        assert_eq!(findings[0].subject.labels["mount"], "/data");
    }
}
