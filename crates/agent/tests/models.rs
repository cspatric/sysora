#[cfg(test)]
mod support;

use std::path::Path;

use support::pack::write_pack;
use support::{FakeHost, at};
use sysora_agent::{Agent, Config, MemorySink, ModelsConfig, ModelsStatus, Record};
use sysora_observers::{Finding, Phase, Severity};
use sysora_telemetry::{Labels, SeriesKey};

fn config_with(host: &FakeHost, pack: &Path) -> Config {
    Config {
        models: ModelsConfig { enabled: true, dir: pack.to_path_buf(), memory_budget_mb: 100 },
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
fn a_missing_pack_leaves_the_agent_on_the_statistical_observers() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let missing = host.root().join("no-models-here");
    let mut agent = Agent::new(config_with(&host, &missing)).unwrap();
    assert!(matches!(agent.models(), ModelsStatus::Missing { .. }));
    assert!(agent.tick(at(0)).samples > 0);
}
