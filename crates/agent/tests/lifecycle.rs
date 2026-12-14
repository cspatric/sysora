#[cfg(test)]
mod support;

use std::io;
use std::thread;
use std::time::Duration;

use support::{FakeHost, at};
use sysora_agent::{
    Agent, AgentError, AgentSection, CollectorState, Config, Liveness, MemorySink, Record,
    Shutdown, Sink, SinkError, SinkStatus, StatusConfig, StatusFile,
};
use sysora_observers::{
    Domain, Finding, IncidentChange, IncidentConfig, ObserversConfig, Phase, Severity,
};
use sysora_telemetry::{GapReason, Labels, SeriesKey};

struct Broken;

impl Sink for Broken {
    fn name(&self) -> &'static str {
        "broken"
    }

    fn publish(&mut self, _records: &[Record]) -> Result<(), SinkError> {
        Err(SinkError::Write { target: "broken".to_owned(), source: io::Error::other("disk full") })
    }
}

fn net_dev(rx_bytes: u64, tx_bytes: u64) -> String {
    format!(
        "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n  eth0: {rx_bytes} 10 0 0 0 0 0 0 {tx_bytes} 10 0 0 0 0 0 0\n"
    )
}

fn findings(records: &[Record]) -> Vec<&Finding> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Finding { finding, .. } => Some(finding),
            Record::Incident { .. } => None,
        })
        .collect()
}

fn incident_changes(records: &[Record]) -> Vec<IncidentChange> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Incident { event, .. } => Some(event.change),
            Record::Finding { .. } => None,
        })
        .collect()
}

#[test]
fn a_calm_host_produces_samples_and_no_records() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config()).sink(sink.clone()).build().unwrap();
    for round in 0..6 {
        let report = agent.tick(at(round));
        assert!(report.samples > 0);
        assert_eq!(report.findings, 0);
        assert_eq!(report.collector_errors, 0);
    }
    assert_eq!(sink.records(), Vec::new());
    assert_eq!(agent.ticks(), 6);
    assert_eq!(agent.open_incidents().count(), 0);
}

#[test]
fn memory_pressure_raises_a_finding_and_opens_an_incident_carrying_the_resource() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config()).sink(sink.clone()).build().unwrap();
    for round in 0..5 {
        agent.tick(at(round));
    }
    let records = sink.records();
    let raised: Vec<&Finding> = findings(&records)
        .into_iter()
        .filter(|finding| finding.rule == "memory.high_usage")
        .collect();
    assert_eq!(raised.len(), 1, "{raised:?}");
    let finding = raised[0];
    assert_eq!(finding.phase, Phase::Raised);
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.domain, Domain::Memory);
    let Some(Record::Incident { resource, event, .. }) =
        records.iter().find(|record| matches!(record, Record::Incident { .. }))
    else {
        panic!("no incident was recorded");
    };
    assert_eq!(event.change, IncidentChange::Opened);
    assert_eq!(event.incident.domain, Domain::Memory);
    assert_eq!(resource.get("service.name").map(String::as_str), Some("sysora-agent"));
    assert!(resource.contains_key("service.version"));
    assert_eq!(agent.open_incidents().count(), 1);
}

#[test]
fn recovery_clears_the_finding_and_resolves_the_incident_after_the_cooldown() {
    let host = FakeHost::new();
    let config = Config {
        observers: ObserversConfig {
            incidents: IncidentConfig {
                cooldown: Duration::from_secs(30),
                ..IncidentConfig::default()
            },
            ..ObserversConfig::default()
        },
        ..host.config()
    };
    let sink = MemorySink::new();
    let mut agent = Agent::builder(config).sink(sink.clone()).build().unwrap();
    host.set_memory_used(95);
    for round in 0..5 {
        agent.tick(at(round));
    }
    host.set_memory_used(40);
    for round in 5..20 {
        agent.tick(at(round));
    }
    let records = sink.records();
    let phases: Vec<Phase> = findings(&records)
        .iter()
        .filter(|finding| finding.rule == "memory.high_usage")
        .map(|finding| finding.phase)
        .collect();
    assert_eq!(phases, [Phase::Raised, Phase::Cleared]);
    let changes = incident_changes(&records);
    assert_eq!(changes.first(), Some(&IncidentChange::Opened));
    assert_eq!(changes.last(), Some(&IncidentChange::Resolved));
    assert_eq!(agent.open_incidents().count(), 0);
}

#[test]
fn records_carry_a_boot_identifier_and_a_gapless_sequence() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let first = MemorySink::new();
    let mut agent = Agent::builder(host.config()).sink(first.clone()).build().unwrap();
    for round in 0..5 {
        agent.tick(at(round));
    }
    let records = first.records();
    assert!(records.len() >= 2);
    let boot = records[0].header().boot_id.clone();
    assert_ne!(boot, "");
    for (index, record) in records.iter().enumerate() {
        let header = record.header();
        assert_eq!(header.schema, sysora_agent::RECORD_SCHEMA);
        assert_eq!(header.boot_id, boot);
        assert_eq!(header.seq, u64::try_from(index).unwrap() + 1);
    }
    let second = MemorySink::new();
    let mut restarted = Agent::builder(host.config()).sink(second.clone()).build().unwrap();
    for round in 0..5 {
        restarted.tick(at(round));
    }
    assert_ne!(second.records()[0].header().boot_id, boot);
    assert_eq!(second.records()[0].header().seq, 1);
}

#[test]
fn a_counter_reset_interrupts_the_series_it_affects_and_no_other() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    host.write("proc/net/dev", &net_dev(9_000, 2_000));
    let mut agent = Agent::new(host.config()).unwrap();
    agent.tick(at(0));
    host.write("proc/net/dev", &net_dev(12_000, 2_500));
    assert_eq!(agent.tick(at(1)).discontinuities, 0);
    host.write("proc/net/dev", &net_dev(100, 3_000));
    let report = agent.tick(at(2));
    assert_eq!(report.discontinuities, 1);
    let series = |name: &'static str| {
        agent.store().get(&SeriesKey::new(name, Labels::single("interface", "eth0"))).unwrap()
    };
    let received = series("net.rx_bytes_per_second");
    assert_eq!(received.interruptions(), 1);
    assert_eq!(received.last_interruption().map(|gap| gap.reason), Some(GapReason::CounterReset));
    assert_eq!(series("net.tx_bytes_per_second").interruptions(), 0);
}

#[test]
fn the_agent_publishes_its_own_vitals_as_series() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut agent = Agent::new(host.config()).unwrap();
    for round in 0..3 {
        agent.tick(at(round));
    }
    let value = |name: &'static str| agent.store().latest_value(&SeriesKey::bare(name));
    assert!(value("agent.series").is_some_and(|series| series > 0.0));
    assert!(value("agent.tick_duration_seconds").is_some());
    assert_eq!(value("agent.collector_errors"), Some(0.0));
    assert_eq!(value("agent.sink_errors_total"), Some(0.0));
    assert_eq!(value("agent.models_loaded"), Some(0.0));
}

#[test]
fn a_failing_sink_is_counted_and_never_stops_the_others_or_the_agent() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let healthy = MemorySink::new();
    let mut agent =
        Agent::builder(host.config()).sink(Broken).sink(healthy.clone()).build().unwrap();
    let mut sink_errors = 0;
    for round in 0..6 {
        sink_errors += agent.tick(at(round)).sink_errors;
    }
    assert!(sink_errors > 0);
    assert_ne!(healthy.records().len(), 0);
    let sinks = agent.status(at(6)).sinks;
    assert_eq!(
        sinks,
        [
            SinkStatus { name: "broken".to_owned(), failing: true },
            SinkStatus { name: "memory".to_owned(), failing: false },
        ]
    );
    let counted = agent.store().latest_value(&SeriesKey::bare("agent.sink_errors_total"));
    assert!(counted.is_some_and(|errors| errors >= 1.0));
}

#[test]
fn the_status_file_follows_the_agent_through_its_life() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run").join("status.json");
    let config =
        Config { status: StatusConfig { enabled: true, path: path.clone() }, ..host.config() };
    let mut agent = Agent::new(config).unwrap();
    agent.tick(at(0));
    let file = StatusFile::new(&path);
    let report = file.read().unwrap();
    assert!(report.running);
    assert_eq!(report.ticks, 1);
    assert_eq!(report.updated_at, at(0));
    assert_eq!(report.liveness(at(0)), Liveness::Alive);
    assert!(
        report
            .collectors
            .iter()
            .any(|collector| collector.name == "memory"
                && collector.state == CollectorState::Healthy)
    );
    assert!(report.observers.iter().any(|observer| observer.name == "threshold"));
    assert!(report.last_tick.is_some_and(|tick| tick.samples > 0));
    agent.stop();
    let stopped = file.read().unwrap();
    assert!(!stopped.running);
    assert_eq!(stopped.liveness(at(0)), Liveness::Stopped);
}

#[test]
fn an_unwritable_status_path_never_breaks_a_round() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let blocker = host.root().join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let config = Config {
        status: StatusConfig { enabled: true, path: blocker.join("status.json") },
        ..host.config()
    };
    let mut agent = Agent::new(config).unwrap();
    for round in 0..3 {
        assert!(agent.tick(at(round)).samples > 0);
    }
    assert_eq!(agent.ticks(), 3);
}

#[test]
fn run_ticks_until_a_shutdown_is_requested_and_leaves_a_stopped_status() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("status.json");
    let config = Config {
        agent: AgentSection { interval: Duration::from_secs(1) },
        status: StatusConfig { enabled: true, path: path.clone() },
        ..host.config()
    };
    let mut agent = Agent::new(config).unwrap();
    let shutdown = Shutdown::new();
    let remote = shutdown.clone();
    let worker = thread::spawn(move || {
        agent.run(&shutdown);
        agent
    });
    thread::sleep(Duration::from_millis(300));
    remote.request();
    let agent = worker.join().unwrap();
    assert!(agent.ticks() >= 1);
    let report = StatusFile::new(&path).read().unwrap();
    assert!(!report.running);
    assert_eq!(report.ticks, agent.ticks());
}

#[test]
fn an_invalid_configuration_is_rejected_before_anything_starts() {
    let config = Config { agent: AgentSection { interval: Duration::ZERO }, ..Config::default() };
    assert!(matches!(Agent::new(config), Err(AgentError::Config(_))));
}

#[test]
fn an_unwritable_file_sink_is_rejected_at_build_time() {
    let host = FakeHost::new();
    let blocker = host.root().join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let config = Config {
        sinks: vec![sysora_agent::SinkConfig::File {
            path: blocker.join("records.jsonl"),
            max_bytes: 1_024,
            keep: 1,
        }],
        ..host.config()
    };
    assert!(matches!(Agent::new(config), Err(AgentError::Sink(_))));
}
