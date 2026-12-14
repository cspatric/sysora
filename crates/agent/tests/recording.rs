#![allow(clippy::unwrap_used)]

#[cfg(test)]
mod support;

use std::path::Path;
use std::time::Duration;

use support::{FakeHost, at, net_dev};
use sysora_agent::{Agent, Config, MemorySink, Record, RecorderConfig, TraceReader, replay};
use sysora_host::HostPaths;
use sysora_observers::{IncidentChange, IncidentConfig, ObserversConfig, Phase};

const ROUNDS: u64 = 18;

fn recording_config(host: &FakeHost, trace: &Path) -> Config {
    Config {
        observers: ObserversConfig {
            incidents: IncidentConfig {
                cooldown: Duration::from_secs(30),
                ..IncidentConfig::default()
            },
            ..ObserversConfig::default()
        },
        recorder: RecorderConfig {
            enabled: true,
            path: trace.to_path_buf(),
            max_bytes: 1 << 20,
            keep: 2,
        },
        ..host.config()
    }
}

fn scenario(host: &FakeHost, round: u64) {
    let used = if (4..10).contains(&round) { 95 } else { 40 };
    host.set_memory_used(used);
    let received = if round < 7 { 1_000 * (round + 1) } else { 10 * (round - 6) };
    host.write("proc/net/dev", &net_dev(received, received));
}

struct Live {
    records: Vec<Record>,
    interruptions: usize,
}

fn run_live(host: &FakeHost, trace: &Path) -> Live {
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(recording_config(host, trace)).sink(sink.clone()).build().unwrap();
    let mut interruptions = 0;
    for round in 0..ROUNDS {
        scenario(host, round);
        interruptions += agent.tick(at(round)).discontinuities;
    }
    agent.stop();
    Live { records: sink.records(), interruptions }
}

fn replay_records(config: Config, trace: &Path) -> (Vec<Record>, sysora_agent::ReplayReport) {
    let sink = MemorySink::new();
    let report = replay(config, TraceReader::open(trace).unwrap(), sink.clone()).unwrap();
    (sink.records(), report)
}

fn lines(records: &[Record]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for record in records {
        serde_json::to_writer(&mut bytes, record).unwrap();
        bytes.push(b'\n');
    }
    bytes
}

fn quiet_config(host: &FakeHost) -> Config {
    Config {
        observers: ObserversConfig {
            incidents: IncidentConfig {
                cooldown: Duration::from_secs(30),
                ..IncidentConfig::default()
            },
            ..ObserversConfig::default()
        },
        ..host.config()
    }
}

#[test]
fn the_scenario_raises_and_resolves_an_incident_and_sees_a_counter_reset() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let live = run_live(&host, &directory.path().join("trace.jsonl"));
    let raised = live.records.iter().any(|record| {
        matches!(record, Record::Finding { finding, .. } if finding.phase == Phase::Raised)
    });
    let resolved = live.records.iter().any(|record| {
        matches!(record, Record::Incident { event, .. } if event.change == IncidentChange::Resolved)
    });
    assert!(raised && resolved, "{:#?}", live.records);
    assert!(live.interruptions > 0);
}

#[test]
fn replaying_a_recorded_run_reproduces_its_records_exactly() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let live = run_live(&host, &trace);
    let (replayed, report) = replay_records(quiet_config(&host), &trace);
    assert_eq!(replayed, live.records);
    assert_eq!(report.rounds, ROUNDS);
    assert_eq!(usize::try_from(report.interruptions).unwrap(), live.interruptions);
    assert_eq!(report.first_at, Some(at(0)));
    assert_eq!(report.last_at, Some(at(ROUNDS - 1)));
    assert!(!report.truncated);
}

#[test]
fn replaying_three_times_gives_byte_identical_output() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let live = run_live(&host, &trace);
    let outputs: Vec<Vec<u8>> =
        (0..3).map(|_| lines(&replay_records(quiet_config(&host), &trace).0)).collect();
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(outputs[1], outputs[2]);
    assert_eq!(outputs[0], lines(&live.records));
    assert_ne!(outputs[0].len(), 0);
}

#[test]
fn a_replay_never_reads_the_host_it_runs_on() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let live = run_live(&host, &trace);
    let elsewhere = Config {
        paths: HostPaths::under(directory.path().join("no-such-root")),
        ..quiet_config(&host)
    };
    assert_eq!(replay_records(elsewhere, &trace).0, live.records);
}

#[test]
fn a_replay_uses_the_interval_of_the_trace() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let live = run_live(&host, &trace);
    let mut config = quiet_config(&host);
    config.agent.interval = Duration::from_secs(1);
    config.store.stale_after = Duration::from_secs(600);
    assert_eq!(replay_records(config, &trace).0, live.records);
}

#[test]
fn the_status_reports_the_recorder() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let mut agent = Agent::new(recording_config(&host, &trace)).unwrap();
    for round in 0..3 {
        scenario(&host, round);
        agent.tick(at(round));
    }
    let recorder = agent.status(at(3)).recorder.unwrap();
    assert_eq!(recorder.rounds, 3);
    assert_eq!(recorder.errors, 0);
    assert!(!recorder.failing);
    assert_eq!(recorder.path, trace);
    assert_ne!(recorder.bytes, 0);
}

#[test]
fn an_agent_without_a_recorder_reports_none_and_writes_no_file() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    let config = Config {
        recorder: RecorderConfig {
            enabled: false,
            path: trace.clone(),
            ..RecorderConfig::default()
        },
        ..host.config()
    };
    let mut agent = Agent::new(config).unwrap();
    agent.tick(at(0));
    assert!(agent.status(at(1)).recorder.is_none());
    assert!(!trace.exists());
}

#[test]
fn a_trace_that_is_cut_short_replays_up_to_the_cut() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    run_live(&host, &trace);
    let mut text = std::fs::read_to_string(&trace).unwrap();
    text.truncate(text.len() - 20);
    std::fs::write(&trace, text).unwrap();
    let (_, report) = replay_records(quiet_config(&host), &trace);
    assert_eq!(report.rounds, ROUNDS - 1);
    assert!(report.truncated);
}

#[test]
fn a_new_run_starts_a_new_trace_file() {
    let host = FakeHost::new();
    let directory = tempfile::tempdir().unwrap();
    let trace = directory.path().join("trace.jsonl");
    run_live(&host, &trace);
    run_live(&host, &trace);
    let current = TraceReader::open(&trace).unwrap();
    let previous = TraceReader::open(directory.path().join("trace.jsonl.1")).unwrap();
    assert_ne!(current.header().boot_id, previous.header().boot_id);
    assert_eq!(current.count(), usize::try_from(ROUNDS).unwrap());
}
