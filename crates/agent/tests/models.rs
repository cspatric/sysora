#[cfg(test)]
mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use support::pack::{write_paced_pack, write_pack, write_v2_pack};
use support::{FakeHost, at};
use sysora_agent::{Agent, Config, MemorySink, ModelsConfig, ModelsStatus, Record, TraceHeader};
use sysora_models::{Mode, RejectedModel, Rejection};
use sysora_observers::{Finding, Phase, Severity};
use sysora_telemetry::{Labels, SeriesKey, Timestamp};

fn config_with(host: &FakeHost, pack: &Path) -> Config {
    Config {
        models: ModelsConfig {
            enabled: true,
            dir: pack.to_path_buf(),
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        },
        ..host.config()
    }
}

fn model_findings(records: &[Record]) -> Vec<&Finding> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Finding { finding, .. } if finding.observer == "model" => Some(finding),
            _ => None,
        })
        .collect()
}

#[test]
fn an_installed_model_observes_next_to_the_statistical_detectors() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(config_with(&host, pack.path())).sink(sink.clone()).build().unwrap();
    assert_eq!(agent.models().loaded_count(), 1);
    for round in 0..6 {
        agent.tick(at(round));
    }
    let records = sink.records();
    let findings = model_findings(&records);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].rule, "nano-memory");
    assert_eq!(findings[0].phase, Phase::Raised);
    assert_eq!(findings[0].severity, Severity::Critical);
    let score = agent
        .store()
        .latest_value(&SeriesKey::new("model.score", Labels::single("model", "nano-memory")));
    assert!(score.is_some_and(|score| score > 0.95), "{score:?}");
    let observers: Vec<String> =
        agent.status(at(6)).observers.into_iter().map(|observer| observer.name).collect();
    assert!(observers.contains(&"model:nano-memory".to_owned()), "{observers:?}");
    assert!(observers.contains(&"threshold".to_owned()));
    assert_eq!(agent.store().latest_value(&SeriesKey::bare("agent.models_loaded")), Some(1.0));
}

#[test]
fn a_calm_host_keeps_the_model_quiet() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(config_with(&host, pack.path())).sink(sink.clone()).build().unwrap();
    for round in 0..6 {
        agent.tick(at(round));
    }
    assert_eq!(sink.records(), Vec::new());
    let score = agent
        .store()
        .latest_value(&SeriesKey::new("model.score", Labels::single("model", "nano-memory")));
    assert!(score.is_some_and(|score| score < 0.5), "{score:?}");
}

#[test]
fn a_tampered_model_is_rejected_and_the_statistical_observers_keep_working() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), true);
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(config_with(&host, pack.path())).sink(sink.clone()).build().unwrap();
    assert_eq!(agent.models().loaded_count(), 0);
    assert_eq!(agent.models().rejected_count(), 1);
    assert!(matches!(agent.models(), ModelsStatus::Loaded(_)));
    for round in 0..6 {
        agent.tick(at(round));
    }
    let records = sink.records();
    assert_eq!(model_findings(&records), Vec::<&Finding>::new());
    assert!(records.iter().any(|record| matches!(
        record,
        Record::Finding { finding, .. } if finding.rule == "memory.high_usage"
    )));
    assert!(records.iter().any(|record| matches!(
        record,
        Record::Finding { finding, .. } if finding.rule == "agent.models_rejected"
    )));
}

#[test]
fn a_model_trained_for_another_interval_is_rejected_and_the_detectors_keep_working() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let pack = tempfile::tempdir().unwrap();
    write_paced_pack(pack.path(), 1_000);
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(config_with(&host, pack.path())).sink(sink.clone()).build().unwrap();
    assert_eq!(agent.models().loaded_count(), 0);
    match agent.models() {
        ModelsStatus::Loaded(summary) => assert_eq!(
            summary.rejected,
            vec![RejectedModel {
                id: "nano-memory".to_owned(),
                reason: Rejection::IntervalMismatch { expected_ms: 1_000, actual_ms: 10_000 },
            }]
        ),
        other => panic!("unexpected status {other:?}"),
    }
    for round in 0..6 {
        agent.tick(at(round));
    }
    let records = sink.records();
    assert_eq!(model_findings(&records), Vec::<&Finding>::new());
    assert!(records.iter().any(|record| matches!(
        record,
        Record::Finding { finding, .. } if finding.rule == "memory.high_usage"
    )));
    assert!(records.iter().any(|record| matches!(
        record,
        Record::Finding { finding, .. } if finding.rule == "agent.models_rejected"
    )));
}

#[test]
fn a_model_trained_for_the_interval_of_the_agent_is_loaded() {
    let host = FakeHost::new();
    let pack = tempfile::tempdir().unwrap();
    write_paced_pack(pack.path(), 10_000);
    let agent = Agent::new(config_with(&host, pack.path())).unwrap();
    assert_eq!(agent.models().loaded_count(), 1);
    assert_eq!(agent.models().rejected_count(), 0);
}

#[test]
fn a_replay_judges_the_pack_at_the_interval_of_the_trace() {
    let host = FakeHost::new();
    let pack = tempfile::tempdir().unwrap();
    write_paced_pack(pack.path(), 1_000);
    let header = |interval: Duration| {
        TraceHeader::new("0.0.0", "boot", Timestamp::from_unix_millis(0), interval, BTreeMap::new())
    };
    let at_one_second = Agent::builder(config_with(&host, pack.path()))
        .replaying(&header(Duration::from_secs(1)))
        .build()
        .unwrap();
    assert_eq!(at_one_second.models().loaded_count(), 1);
    let at_ten_seconds = Agent::builder(config_with(&host, pack.path()))
        .replaying(&header(Duration::from_secs(10)))
        .build()
        .unwrap();
    assert_eq!(at_ten_seconds.models().loaded_count(), 0);
    assert_eq!(at_ten_seconds.models().rejected_count(), 1);
}

#[test]
fn a_missing_pack_leaves_the_agent_on_the_statistical_observers() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let missing = host.root().join("no-models-here");
    let mut agent = Agent::new(config_with(&host, &missing)).unwrap();
    assert!(matches!(agent.models(), ModelsStatus::Missing { .. }));
    assert!(agent.tick(at(0)).samples > 0);
}

fn shadow_records(records: &[Record]) -> Vec<&Finding> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Shadow { finding, .. } => Some(finding),
            _ => None,
        })
        .collect()
}

macro_rules! run_v2 {
    ($mode:expr) => {{
        let host = FakeHost::new();
        host.set_memory_used(95);
        let pack = tempfile::tempdir().unwrap();
        write_v2_pack(pack.path(), $mode);
        let sink = MemorySink::new();
        let mut agent =
            Agent::builder(config_with(&host, pack.path())).sink(sink.clone()).build().unwrap();
        for round in 0..6 {
            agent.tick(at(round));
        }
        (sink.records(), agent)
    }};
}

#[test]
fn a_schema_two_model_in_active_mode_alerts_like_a_schema_one_model() {
    let (records, agent) = run_v2!("active");
    let findings = model_findings(&records);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].severity, Severity::Critical);
    assert_eq!(shadow_records(&records), Vec::<&Finding>::new());
    match agent.models() {
        ModelsStatus::Loaded(summary) => {
            assert_eq!(summary.loaded[0].version.as_deref(), Some("3"));
            assert_eq!(summary.loaded[0].mode, Mode::Active);
        }
        other => panic!("unexpected status {other:?}"),
    }
}

#[test]
fn a_shadow_model_is_scored_and_recorded_but_cannot_alert() {
    let (records, agent) = run_v2!("shadow");
    assert_eq!(model_findings(&records), Vec::<&Finding>::new());
    let shadows = shadow_records(&records);
    assert_eq!(shadows.len(), 1, "{shadows:?}");
    assert_eq!(shadows[0].rule, "nano-memory");
    assert_eq!(shadows[0].severity, Severity::Critical);
    let incident_findings =
        records.iter().filter(|record| matches!(record, Record::Incident { .. }));
    for record in incident_findings {
        if let Record::Incident { event, .. } = record {
            assert!(
                event.incident.members.iter().all(|member| member.rule != "nano-memory"),
                "a shadow finding reached an incident"
            );
        }
    }
    let labels =
        Labels::from_pairs([("model", "nano-memory"), ("output", "score"), ("mode", "shadow")]);
    let score = agent.store().latest_value(&SeriesKey::new("model.score", labels));
    assert!(score.is_some_and(|score| score > 0.95), "{score:?}");
    match agent.models() {
        ModelsStatus::Loaded(summary) => assert_eq!(summary.loaded[0].mode, Mode::Shadow),
        other => panic!("unexpected status {other:?}"),
    }
}
