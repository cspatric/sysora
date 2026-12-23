#[cfg(test)]
mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use support::pack::write_pack;
use support::{FakeHost, at};
use sysora_agent::{
    Agent, CalibrationMode, Config, MemorySink, ModelsConfig, Record, StateFileStatus,
};
use sysora_observers::{CalibrationState, Finding};

fn config_for(host: &FakeHost, pack: &Path, state: &Path) -> Config {
    Config {
        models: ModelsConfig {
            enabled: true,
            dir: pack.to_path_buf(),
            calibration: CalibrationMode::Host,
            warmup: Duration::from_secs(600),
            host_margin: 1.0,
            state: state.to_path_buf(),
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
fn a_host_that_always_scores_high_is_held_back_while_warming_and_alerts_less_afterwards() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("model-state.json");
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(config_for(&host, pack.path(), &path)).sink(sink.clone()).build().unwrap();
    for round in 0..30 {
        agent.tick(at(round));
    }
    assert_eq!(model_findings(&sink.records()), Vec::<&Finding>::new());
    let calibration = agent.status(at(30)).calibration.unwrap();
    assert_eq!(calibration.outputs.len(), 1);
    assert_eq!(calibration.outputs[0].state, CalibrationState::Warming);
    assert!(calibration.outputs[0].held_back > 0);
    assert_eq!(calibration.file, StateFileStatus::Missing);
    for round in 30..90 {
        agent.tick(at(round));
    }
    let calibration = agent.status(at(90)).calibration.unwrap();
    assert_eq!(calibration.outputs[0].state, CalibrationState::Learned);
    let learned = calibration.outputs[0].learned.unwrap();
    assert!(learned > 0.9, "{learned}");
    assert_eq!(model_findings(&sink.records()), Vec::<&Finding>::new());
    assert!(calibration.outputs[0].held_back > 40);
}

#[test]
fn the_learned_state_is_saved_when_the_agent_stops_and_restored_by_the_next_one() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("model-state.json");
    {
        let mut agent = Agent::builder(config_for(&host, pack.path(), &path)).build().unwrap();
        for round in 0..90 {
            agent.tick(at(round));
        }
        agent.stop();
    }
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"learned\""), "{text}");
    let agent = Agent::builder(config_for(&host, pack.path(), &path)).build().unwrap();
    let calibration = agent.status(at(0)).calibration.unwrap();
    assert!(matches!(calibration.file, StateFileStatus::Loaded { entries: 1, .. }));
    assert_eq!(calibration.outputs[0].state, CalibrationState::Learned);
    assert_eq!(calibration.ignored_entries, 0);
}

#[test]
fn a_state_saved_for_another_model_digest_is_ignored_and_counted() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("model-state.json");
    {
        let mut agent = Agent::builder(config_for(&host, pack.path(), &path)).build().unwrap();
        for round in 0..90 {
            agent.tick(at(round));
        }
        agent.stop();
    }
    let text = fs::read_to_string(&path).unwrap();
    let digest_start = text.find("\"key\":\"").unwrap() + 7;
    let altered = format!("{}ff{}", &text[..digest_start], &text[digest_start + 2..]);
    fs::write(&path, altered).unwrap();
    let agent = Agent::builder(config_for(&host, pack.path(), &path)).build().unwrap();
    let calibration = agent.status(at(0)).calibration.unwrap();
    assert_eq!(calibration.ignored_entries, 1);
    assert_eq!(calibration.outputs[0].state, CalibrationState::Warming);
}

#[test]
fn a_corrupt_state_file_is_ignored_and_the_agent_still_starts() {
    let host = FakeHost::new();
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("model-state.json");
    fs::write(&path, "{ broken").unwrap();
    let agent = Agent::builder(config_for(&host, pack.path(), &path)).build().unwrap();
    let calibration = agent.status(at(0)).calibration.unwrap();
    assert!(matches!(calibration.file, StateFileStatus::Ignored { .. }));
    assert_eq!(calibration.ignored_entries, 1);
    assert_eq!(calibration.outputs[0].state, CalibrationState::Warming);
}

#[test]
fn the_pack_calibration_reports_nothing_and_writes_nothing() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("model-state.json");
    let mut config = config_for(&host, pack.path(), &path);
    config.models.calibration = CalibrationMode::Pack;
    let sink = MemorySink::new();
    let mut agent = Agent::builder(config).sink(sink.clone()).build().unwrap();
    for round in 0..8 {
        agent.tick(at(round));
    }
    agent.stop();
    assert!(agent.status(at(8)).calibration.is_none());
    assert!(!path.exists());
    assert_eq!(model_findings(&sink.records()).len(), 1);
}

#[test]
fn invalid_calibration_settings_are_refused_with_the_reason() {
    let host = FakeHost::new();
    let state = Path::new("/tmp/never-written.json");
    let pack = Path::new("/nonexistent");
    for (edit, expected) in [
        (
            Box::new(|models: &mut ModelsConfig| models.host_quantile = 0.4)
                as Box<dyn Fn(&mut ModelsConfig)>,
            "above 0.5",
        ),
        (Box::new(|models| models.host_margin = 0.5), "between 1 and 10"),
        (Box::new(|models| models.warmup = Duration::from_secs(30)), "between 1m and 30d"),
        (Box::new(|models| models.warmup = Duration::from_secs(300)), "at least 40 rounds"),
        (Box::new(|models| models.raise_after = 0), "at least 1"),
        (Box::new(|models| models.cooldown = Duration::from_secs(9 * 86_400)), "at most 7d"),
    ] {
        let mut config = config_for(&host, pack, state);
        edit(&mut config.models);
        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }
    let mut pack_mode = config_for(&host, pack, state);
    pack_mode.models.calibration = CalibrationMode::Pack;
    pack_mode.models.host_quantile = 0.4;
    assert!(pack_mode.validate().is_ok());
}
