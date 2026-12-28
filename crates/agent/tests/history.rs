#[cfg(test)]
mod support;

use std::fs;
use std::time::Duration;

use rustix::param::clock_ticks_per_second;
use support::{FakeHost, at};
use sysora_agent::{Agent, BaselineSettings, BaselineStatus, BudgetConfig, Config, Level};
use sysora_telemetry::SeriesKey;

const MIB: u64 = 1024 * 1024;

fn series(agent: &Agent, name: &str) -> Option<f64> {
    agent.store().latest_value(&SeriesKey::bare(name.to_owned()))
}

#[cfg(test)]
fn baselines_in(host: &FakeHost, path: &std::path::Path) -> Config {
    let mut config = host.config();
    config.store.baselines = BaselineSettings {
        enabled: true,
        path: path.to_path_buf(),
        save_every: Duration::from_secs(600),
    };
    config
}

#[test]
fn the_configured_metrics_get_minute_buckets_and_the_agent_reports_them() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut agent = Agent::new(host.config()).unwrap();
    for round in 0..30 {
        agent.tick(at(round));
    }
    agent.tick(at(30));
    let history = agent.status(at(31)).history.expect("tiers are on by default");
    assert_ne!(history.tiers_series, 0);
    assert!(history.tiers_buckets >= 3, "{history:?}");
    assert!(history.tiers_bytes <= history.tiers_declared_bytes);
    assert!(!history.tiers_suspended);
    assert_eq!(history.baselines, BaselineStatus::Disabled);
    assert_eq!(
        series(&agent, "agent.tier_series"),
        Some(f64::from(u32::try_from(history.tiers_series).unwrap()))
    );
    assert!(series(&agent, "agent.tier_bytes").is_some_and(|bytes| bytes > 0.0));
    assert_eq!(series(&agent, "agent.baseline_saves_total"), None);
}

#[test]
fn tiers_can_be_turned_off_and_then_nothing_is_reported() {
    let host = FakeHost::new();
    let mut config = host.config();
    config.store.tiers.enabled = false;
    let mut agent = Agent::new(config).unwrap();
    agent.tick(at(0));
    agent.tick(at(1));
    assert_eq!(agent.status(at(2)).history, None);
    assert_eq!(series(&agent, "agent.tier_series"), None);
}

#[test]
fn the_governor_suspends_the_tiers_at_minimal_and_resumes_them_when_calm() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut config = host.config();
    config.budget = BudgetConfig { window: Duration::from_secs(30), ..BudgetConfig::default() };
    let mut agent = Agent::new(config).unwrap();
    let mut ticks = 0;
    let mut round = 0;
    let mut run = |agent: &mut Agent, rounds: u64, centi: u64| {
        for _ in 0..rounds {
            ticks += centi * clock_ticks_per_second() / 1_000;
            host.set_usage(ticks, 6 * MIB);
            agent.tick(at(round));
            round += 1;
        }
    };
    run(&mut agent, 18, 120);
    assert_eq!(agent.level(), Level::Minimal);
    let status = agent.status(at(100));
    assert!(status.history.unwrap().tiers_suspended);
    assert!(status.governor.unwrap().shed.tiers);
    run(&mut agent, 18, 10);
    assert_eq!(agent.level(), Level::Normal);
    assert!(!agent.status(at(200)).history.unwrap().tiers_suspended);
}

#[test]
fn baselines_are_saved_on_stop_and_loaded_by_the_next_agent() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("baselines.bin");
    let mut first = Agent::new(baselines_in(&host, &path)).unwrap();
    assert_eq!(first.status(at(0)).history.unwrap().baselines, BaselineStatus::Missing);
    for round in 0..40 {
        first.tick(at(round));
    }
    first.stop();
    assert!(path.exists());
    let before = first.status(at(41)).history.unwrap();
    assert_eq!(before.baseline_saves, 1);
    let second = Agent::new(baselines_in(&host, &path)).unwrap();
    match second.status(at(0)).history.unwrap().baselines {
        BaselineStatus::Loaded { series, buckets, .. } => {
            assert_eq!(series, before.tiers_series);
            assert_eq!(buckets, before.tiers_buckets);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_damaged_or_foreign_file_is_ignored_with_its_reason_and_the_agent_still_runs() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("baselines.bin");
    let mut first = Agent::new(baselines_in(&host, &path)).unwrap();
    for round in 0..40 {
        first.tick(at(round));
    }
    first.stop();
    let mut bytes = fs::read(&path).unwrap();
    let last = bytes.len() - 5;
    bytes[last] = bytes[last].wrapping_add(1);
    fs::write(&path, &bytes).unwrap();
    let mut agent = Agent::new(baselines_in(&host, &path)).unwrap();
    match agent.status(at(0)).history.unwrap().baselines {
        BaselineStatus::Ignored { reason } => assert!(reason.contains("damaged"), "{reason}"),
        other => panic!("{other:?}"),
    }
    agent.tick(at(0));
    assert_ne!(agent.store().len(), 0);
    fs::write(&path, "sysora-baselines 9 abc\n{}").unwrap();
    let other = Agent::new(baselines_in(&host, &path)).unwrap();
    match other.status(at(0)).history.unwrap().baselines {
        BaselineStatus::Ignored { reason } => assert!(reason.contains("schema 9"), "{reason}"),
        state => panic!("{state:?}"),
    }
}

#[test]
fn an_owner_quota_stops_one_source_from_taking_the_series_of_the_others_and_is_counted() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut config = host.config();
    config.store.owner_quota = 3;
    let mut agent = Agent::new(config).unwrap();
    for round in 0..3 {
        agent.tick(at(round));
    }
    let status = agent.status(at(3));
    let cap = status.caps.iter().find(|cap| cap.cap == "store.owner_quota").unwrap();
    assert_eq!(cap.limit, 3);
    assert_ne!(cap.hits, 0);
    let usage = agent.store().owner_usage();
    assert!(usage.iter().all(|owner| owner.series <= 3), "{usage:?}");
    let plain = Agent::new(host.config()).unwrap();
    assert!(plain.status(at(0)).caps.iter().all(|cap| cap.cap != "store.owner_quota"));
}

#[test]
fn invalid_store_settings_are_refused_before_the_agent_starts() {
    let host = FakeHost::new();
    let mut config = host.config();
    config.store.tiers.max_series = 0;
    assert!(config.validate().is_err());
    let mut config = host.config();
    config.store.baselines.enabled = true;
    config.store.baselines.save_every = Duration::from_secs(5);
    assert!(config.validate().is_err());
    let mut config = host.config();
    config.store.tiers.enabled = false;
    config.store.baselines.enabled = true;
    assert!(config.validate().is_err());
    let mut config = host.config();
    config.store.baselines.enabled = true;
    config.store.baselines.path = std::path::PathBuf::new();
    assert!(config.validate().is_err());
}
