#[cfg(test)]
mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::param::clock_ticks_per_second;
use support::observers::Canary;
use support::pack::{write_pack, write_pack_variant};
use support::{FakeHost, at};
use sysora_agent::{
    Agent, Config, Exit, Level, MemorySink, ModelsConfig, Record, Reload, ReloadOutcome, Shutdown,
    SinkConfig, SourceOverride,
};
use sysora_observers::{Finding, Phase};
use sysora_telemetry::{Labels, SeriesKey};

const MIB: u64 = 1024 * 1024;

fn reload_findings(sink: &MemorySink) -> Vec<Finding> {
    sink.records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Finding { finding, .. } if finding.observer == "reload" => Some(finding),
            _ => None,
        })
        .collect()
}

fn findings_of(sink: &MemorySink, observer: &str) -> Vec<Finding> {
    sink.records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Finding { finding, .. } if finding.observer == observer => Some(finding),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
fn rig(host: &FakeHost) -> (Agent, MemorySink) {
    let sink = MemorySink::new();
    let agent = Agent::builder(host.config()).sink(sink.clone()).build().unwrap();
    (agent, sink)
}

fn series(agent: &Agent, name: &str) -> Option<f64> {
    agent.store().latest_value(&SeriesKey::bare(name.to_owned()))
}

#[cfg(test)]
fn every_of(agent: &Agent, name: &str, round: u64) -> u32 {
    agent
        .status(at(round))
        .schedule
        .into_iter()
        .find(|source| source.name == name)
        .unwrap_or_else(|| panic!("no source {name}"))
        .every
}

fn names(agent: &Agent, round: u64) -> Vec<String> {
    agent.status(at(round)).observers.into_iter().map(|observer| observer.name).collect()
}

fn with_models(config: Config, pack: &Path) -> Config {
    Config {
        models: ModelsConfig {
            enabled: true,
            dir: pack.to_path_buf(),
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        },
        ..config
    }
}

#[test]
fn a_schedule_change_applies_without_a_restart() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let (mut agent, _sink) = rig(&host);
    agent.tick(at(0));
    assert_eq!(every_of(&agent, "filesystem", 1), 1);
    let mut wanted = host.config();
    wanted.schedule.collectors.insert(
        "filesystem".to_owned(),
        SourceOverride { every: Some(3), ..SourceOverride::default() },
    );
    let reload = agent.reload(&wanted, at(1));
    assert_eq!(reload.outcome, ReloadOutcome::Applied);
    assert_eq!(reload.applied, ["schedule"]);
    assert_eq!(reload.restart_required, Vec::<String>::new());
    assert_eq!(every_of(&agent, "filesystem", 2), 3);
    assert_eq!(every_of(&agent, "memory", 2), 1);
    assert_eq!(agent.config().schedule.collectors.len(), 1);
}

#[test]
fn a_budget_change_applies_to_the_governor() {
    let host = FakeHost::new();
    let (mut agent, _sink) = rig(&host);
    let mut wanted = host.config();
    wanted.budget.cpu_percent = 2.5;
    wanted.budget.memory_mb = 64;
    let reload = agent.reload(&wanted, at(0));
    assert_eq!(reload.applied, ["budget"]);
    let limits = agent.governor().limits();
    assert!((limits.cpu_percent - 2.5).abs() < 1e-9, "{limits:?}");
    assert_eq!(limits.memory_bytes, 64 * MIB);
}

#[test]
fn an_identical_configuration_changes_nothing_and_says_so() {
    let host = FakeHost::new();
    let (mut agent, sink) = rig(&host);
    let reload = agent.reload(&host.config(), at(0));
    assert_eq!(reload.outcome, ReloadOutcome::Unchanged);
    assert_eq!(reload.applied, Vec::<String>::new());
    assert_eq!(reload.restart_required, Vec::<String>::new());
    assert_eq!(reload_findings(&sink), Vec::new());
    assert_eq!(
        agent.status(at(1)).reload.map(|status| (status.attempts, status.failures)),
        Some((1, 0))
    );
}

#[test]
fn sections_that_need_a_restart_are_reported_and_leave_the_running_value_alone() {
    let host = FakeHost::new();
    let (mut agent, _sink) = rig(&host);
    let running = agent.config().store.max_series;
    let mut wanted = host.config();
    wanted.store.max_series = running + 1;
    wanted.agent.interval = Duration::from_secs(30);
    wanted.budget.cpu_percent = 3.0;
    let reload = agent.reload(&wanted, at(0));
    assert_eq!(reload.outcome, ReloadOutcome::Applied);
    assert_eq!(reload.applied, ["budget"]);
    assert_eq!(reload.restart_required, ["agent", "store"]);
    assert_eq!(agent.config().store.max_series, running);
    assert_eq!(agent.config().agent.interval, Duration::from_secs(10));
}

#[test]
fn an_invalid_configuration_is_kept_out_and_the_failure_is_raised_then_cleared() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let (mut agent, sink) = rig(&host);
    let before = agent.config().clone();
    let mut broken = host.config();
    broken.schedule.collectors.insert("gpu".to_owned(), SourceOverride::default());
    let first = agent.reload(&broken, at(0));
    assert!(first.is_rejected());
    assert!(first.error.as_deref().is_some_and(|error| error.contains("gpu")), "{first:?}");
    assert_eq!(first.applied, Vec::<String>::new());
    assert_eq!(agent.config(), &before);
    let second = agent.reload(&broken, at(1));
    assert!(second.is_rejected());
    let mut fixed = host.config();
    fixed.budget.cpu_percent = 1.5;
    let third = agent.reload(&fixed, at(2));
    assert_eq!(third.outcome, ReloadOutcome::Applied);
    let findings = reload_findings(&sink);
    let phases: Vec<Phase> = findings.iter().map(|finding| finding.phase).collect();
    assert_eq!(phases, [Phase::Raised, Phase::Updated, Phase::Cleared]);
    assert_eq!(findings[0].rule, "agent.reload_failed");
    assert!(findings[0].summary.contains("gpu"), "{}", findings[0].summary);
    agent.tick(at(3));
    assert_eq!(series(&agent, "agent.reloads_total"), Some(3.0));
    assert_eq!(series(&agent, "agent.reload_failures_total"), Some(2.0));
    let status = agent.status(at(4)).reload.unwrap();
    assert_eq!((status.attempts, status.failures), (3, 2));
    assert_eq!(status.last.map(|last| last.outcome), Some(ReloadOutcome::Applied));
}

#[test]
fn a_source_that_cannot_be_read_is_rejected_with_its_reason() {
    let host = FakeHost::new();
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config())
        .sink(sink.clone())
        .reloader(|| Err("the file has a syntax error at line 3".to_owned()))
        .build()
        .unwrap();
    let reload = agent.reload_from_source(at(0));
    assert!(reload.is_rejected());
    assert_eq!(reload.error.as_deref(), Some("the file has a syntax error at line 3"));
    assert_eq!(reload_findings(&sink).len(), 1);
    let mut bare = Agent::new(host.config()).unwrap();
    let refused = bare.reload_from_source(at(0));
    assert!(refused.is_rejected());
    assert!(refused.error.unwrap().contains("no way to read"));
}

#[test]
fn changed_rules_clear_what_the_old_ones_held_open_and_apply() {
    let host = FakeHost::new();
    host.set_memory_used(95);
    let (mut agent, sink) = rig(&host);
    for round in 0..6 {
        agent.tick(at(round));
    }
    assert_ne!(findings_of(&sink, "threshold").len(), 0);
    let mut wanted = host.config();
    wanted.observers.threshold.enabled = false;
    let reload = agent.reload(&wanted, at(6));
    assert_eq!(reload.applied, ["observers"]);
    let cleared: Vec<Finding> = findings_of(&sink, "threshold")
        .into_iter()
        .filter(|finding| finding.phase == Phase::Cleared)
        .collect();
    assert_ne!(cleared.len(), 0);
    assert!(
        cleared.iter().all(|finding| finding.summary.ends_with("the configuration was reloaded")),
        "{cleared:?}"
    );
    assert!(!names(&agent, 7).contains(&"threshold".to_owned()));
}

#[test]
fn observers_and_sinks_of_the_embedder_survive_a_reload() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let custom = MemorySink::new();
    let mut agent = Agent::builder(host.config())
        .sink(custom.clone())
        .observer(Canary::default())
        .build()
        .unwrap();
    agent.tick(at(0));
    assert_eq!(findings_of(&custom, "canary").len(), 1);
    let mut wanted = host.config();
    wanted.observers.threshold.enabled = false;
    wanted.flow.sink_queue_records = 64;
    let reload = agent.reload(&wanted, at(1));
    assert_eq!(reload.applied, ["flow", "observers"]);
    agent.tick(at(2));
    assert_eq!(findings_of(&custom, "canary").len(), 1);
    let observers = agent.status(at(3)).observers;
    let canary = observers.iter().find(|observer| observer.name == "canary").unwrap();
    assert_eq!(canary.runs, 2);
    let mut again = host.config();
    again.observers.threshold.enabled = false;
    again.flow.sink_queue_records = 64;
    again.budget.cpu_percent = 2.0;
    agent.reload(&again, at(4));
    agent.tick(at(5));
    let canary_runs = agent
        .status(at(6))
        .observers
        .into_iter()
        .find(|observer| observer.name == "canary")
        .map(|observer| observer.runs);
    assert_eq!(canary_runs, Some(3));
}

#[test]
fn new_sinks_receive_what_follows_and_the_old_ones_stop() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.jsonl");
    let second = dir.path().join("second.jsonl");
    let sink_to =
        |path: &Path| SinkConfig::File { path: path.to_path_buf(), max_bytes: 1_048_576, keep: 2 };
    let custom = MemorySink::new();
    let mut config = host.config();
    config.sinks = vec![sink_to(&first)];
    let mut agent = Agent::builder(config).sink(custom.clone()).build().unwrap();
    agent.tick(at(0));
    let mut wanted = host.config();
    wanted.sinks = vec![sink_to(&second)];
    let reload = agent.reload(&wanted, at(1));
    assert_eq!(reload.applied, ["sinks"]);
    host.set_memory_used(95);
    for round in 2..8 {
        agent.tick(at(round));
    }
    agent.stop();
    let after = fs::read_to_string(&second).unwrap();
    assert!(after.contains("mem.used_percent"), "{after}");
    assert!(!fs::read_to_string(&first).unwrap().contains("mem.used_percent"));
    assert_ne!(findings_of(&custom, "threshold").len(), 0);
    let flows = agent.status(at(9)).flow;
    assert_eq!(flows.len(), 2, "{flows:?}");
}

#[test]
fn a_sink_that_cannot_be_opened_rejects_the_whole_reload() {
    let host = FakeHost::new();
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "a file, not a directory").unwrap();
    let (mut agent, sink) = rig(&host);
    let before = agent.config().clone();
    let mut wanted = host.config();
    wanted.budget.cpu_percent = 2.0;
    wanted.sinks = vec![SinkConfig::File {
        path: blocker.join("records.jsonl"),
        max_bytes: 1_048_576,
        keep: 2,
    }];
    let reload = agent.reload(&wanted, at(0));
    assert!(reload.is_rejected(), "{reload:?}");
    assert_eq!(agent.config(), &before);
    let limits = agent.governor().limits();
    assert!((limits.cpu_percent - before.budget.cpu_percent).abs() < 1e-9);
    assert_eq!(reload_findings(&sink).len(), 1);
}

#[test]
fn a_degraded_level_is_kept_and_planned_again_with_the_new_schedule() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut config = host.config();
    config.budget.window = Duration::from_secs(30);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(config.clone()).sink(sink.clone()).build().unwrap();
    let mut ticks = 0;
    for round in 0..9 {
        ticks += 90 * clock_ticks_per_second() / 1_000;
        host.set_usage(ticks, 6 * MIB);
        agent.tick(at(round));
    }
    assert_eq!(agent.level(), Level::Conserve);
    assert_eq!(every_of(&agent, "filesystem", 9), 2);
    let mut wanted = config;
    wanted.schedule.collectors.insert(
        "filesystem".to_owned(),
        SourceOverride { every: Some(2), ..SourceOverride::default() },
    );
    let reload = agent.reload(&wanted, at(9));
    assert_eq!(reload.applied, ["schedule"]);
    assert_eq!(agent.level(), Level::Conserve);
    assert_eq!(every_of(&agent, "filesystem", 10), 4);
}

#[test]
fn a_pack_that_changed_on_disk_is_verified_again_and_only_the_models_are_replaced() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let config = with_models(host.config(), pack.path());
    let sink = MemorySink::new();
    let mut agent = Agent::builder(config.clone()).sink(sink.clone()).build().unwrap();
    for round in 0..6 {
        agent.tick(at(round));
    }
    let key =
        SeriesKey::new("agent.model_inferences_total", Labels::single("model", "nano-memory"));
    agent.tick(at(6));
    let before = agent.store().latest_value(&key).unwrap();
    assert!(before > 0.0);
    let threshold_runs = |agent: &Agent, round| {
        agent
            .status(at(round))
            .observers
            .into_iter()
            .find(|observer| observer.name == "threshold")
            .map(|observer| observer.runs)
    };
    let runs = threshold_runs(&agent, 7).unwrap();

    let unchanged = agent.reload(&config, at(7));
    assert_eq!(unchanged.outcome, ReloadOutcome::Unchanged);

    write_pack_variant(pack.path(), "nano-memory", 0.8, false);
    let reload = agent.reload(&config, at(8));
    assert_eq!(reload.applied, ["models"]);
    assert_eq!(agent.models().loaded_count(), 1);
    assert_eq!(threshold_runs(&agent, 9), Some(runs));
    agent.tick(at(9));
    agent.tick(at(10));
    let after = agent.store().latest_value(&key).unwrap();
    assert!(after >= before, "{after} < {before}");
    assert_eq!(series(&agent, "agent.models_loaded"), Some(1.0));
    assert_eq!(series(&agent, "agent.reloads_total"), Some(2.0));
}

#[test]
fn a_new_pack_can_be_picked_up_and_a_model_that_stops_verifying_is_not_swapped_in() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let pack = tempfile::tempdir().unwrap();
    let config = with_models(host.config(), pack.path());
    let (mut agent, _sink) = {
        let sink = MemorySink::new();
        (Agent::builder(config.clone()).sink(sink.clone()).build().unwrap(), sink)
    };
    assert_eq!(agent.models().loaded_count(), 0);
    write_pack(pack.path(), false);
    let reload = agent.reload(&config, at(0));
    assert_eq!(reload.applied, ["models"]);
    assert_eq!(agent.models().loaded_count(), 1);
    assert!(names(&agent, 1).contains(&"model:nano-memory".to_owned()));

    write_pack(pack.path(), true);
    let refused = agent.reload(&config, at(2));
    assert!(refused.is_rejected(), "{refused:?}");
    assert!(
        refused.error.as_deref().is_some_and(|error| error.contains("nano-memory")),
        "{refused:?}"
    );
    assert_eq!(agent.models().loaded_count(), 1);

    fs::remove_dir_all(pack.path()).unwrap();
    let missing = agent.reload(&config, at(3));
    assert!(missing.is_rejected());
    assert!(missing.error.unwrap().contains("missing"));
    assert_eq!(agent.models().loaded_count(), 1);
}

#[test]
fn a_model_dropped_from_the_pack_on_purpose_is_removed() {
    let host = FakeHost::new();
    let pack = tempfile::tempdir().unwrap();
    write_pack(pack.path(), false);
    let config = with_models(host.config(), pack.path());
    let mut agent = Agent::new(config.clone()).unwrap();
    assert_eq!(agent.models().loaded_count(), 1);
    let mut wanted = config;
    wanted.models.enabled = false;
    let reload = agent.reload(&wanted, at(0));
    assert_eq!(reload.applied, ["models"]);
    assert_eq!(agent.models().loaded_count(), 0);
    assert!(!names(&agent, 1).contains(&"model:nano-memory".to_owned()));
}

#[test]
fn a_replaying_agent_has_nothing_to_reload() {
    let host = FakeHost::new();
    let header = sysora_agent::TraceHeader::new(
        "0.0.0",
        "boot".to_owned(),
        at(0),
        Duration::from_secs(10),
        std::collections::BTreeMap::new(),
    );
    let mut agent = Agent::builder(host.config()).replaying(&header).build().unwrap();
    let reload = agent.reload(&host.config(), at(0));
    assert!(reload.is_rejected());
    assert!(reload.error.unwrap().contains("replays"));
}

#[test]
fn a_reload_request_is_served_while_the_agent_runs_and_stopping_still_works() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let reloads = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reloads);
    let wanted = {
        let mut config = host.config();
        config.budget.cpu_percent = 2.0;
        config
    };
    let agent = Agent::builder(host.config())
        .reloader(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(wanted.clone())
        })
        .build()
        .unwrap();
    let shutdown = Arc::new(Shutdown::new());
    let running = Arc::clone(&shutdown);
    let worker = thread::spawn(move || {
        let mut agent = agent;
        let exit = agent.run(&running);
        (agent, exit)
    });
    shutdown.request_reload();
    let deadline = Instant::now() + Duration::from_secs(10);
    while reloads.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    shutdown.request();
    let (agent, exit) = worker.join().unwrap();
    assert_eq!(exit, Exit::Signal);
    assert_eq!(reloads.load(Ordering::SeqCst), 1);
    assert!((agent.governor().limits().cpu_percent - 2.0).abs() < 1e-9);
    let status: Reload = agent.status(at(0)).reload.unwrap().last.unwrap();
    assert_eq!(status.applied, ["budget"]);
}
