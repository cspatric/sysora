#[cfg(test)]
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use support::{FakeHost, at};
use sysora_agent::{Agent, Bound, BoundKind, Config, bounds, declared_memory_bytes};
use sysora_telemetry::SeriesKey;

#[cfg(test)]
fn guide() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/budgets.md");
    fs::read_to_string(path).unwrap()
}

#[cfg(test)]
fn documented_bounds() -> BTreeSet<String> {
    let text = guide();
    let section = text.split("\n## ").find(|part| part.starts_with("Every bound")).unwrap();
    section
        .lines()
        .filter(|line| line.starts_with("| `"))
        .filter_map(|line| line.split('`').nth(1))
        .map(str::to_owned)
        .collect()
}

fn everything_on() -> Config {
    let host = FakeHost::new();
    let mut config = host.config();
    config.store.owner_quota = 8;
    config.recorder.enabled = true;
    config.sinks = vec![sysora_agent::SinkConfig::File {
        path: PathBuf::from("/tmp/never-written.jsonl"),
        max_bytes: 1_048_576,
        keep: 2,
    }];
    config
}

#[test]
fn every_bound_has_a_name_a_positive_limit_a_unit_and_a_stated_overflow() {
    let list = bounds(&everything_on());
    let names: BTreeSet<&str> = list.iter().map(|bound| bound.name).collect();
    assert_eq!(names.len(), list.len(), "names must be unique");
    for bound in &list {
        assert_ne!(bound.limit, 0, "{}", bound.name);
        assert_ne!(bound.unit, "", "{}", bound.name);
        assert_ne!(bound.when_full, "", "{}", bound.name);
        assert_ne!(bound.counted_in, "", "{}", bound.name);
    }
    for kind in [BoundKind::Queue, BoundKind::Buffer, BoundKind::Cap] {
        assert!(list.iter().any(|bound| bound.kind == kind), "{}", kind.as_str());
    }
}

#[test]
fn the_budgets_page_documents_every_bound_and_only_those() {
    let list = bounds(&everything_on());
    let registry: BTreeSet<String> = list.iter().map(|bound| bound.name.to_owned()).collect();
    assert_eq!(documented_bounds(), registry);
}

#[test]
fn the_bounds_of_the_default_configuration_are_a_subset_of_the_documented_ones() {
    let documented = documented_bounds();
    for bound in bounds(&Config::default()) {
        assert!(documented.contains(bound.name), "{}", bound.name);
    }
}

#[test]
fn every_cap_that_counts_in_the_caps_series_is_declared_by_the_running_agent() {
    let host = FakeHost::new();
    let mut config = host.config();
    config.store.owner_quota = 8;
    let mut agent = Agent::new(config.clone()).unwrap();
    agent.tick(at(0));
    let declared: BTreeSet<String> =
        agent.status(at(1)).caps.into_iter().map(|cap| cap.cap).collect();
    let counted: Vec<Bound> = bounds(&config)
        .into_iter()
        .filter(|bound| bound.counted_in == "agent.caps_hit_total")
        .collect();
    assert_ne!(counted.len(), 0);
    for bound in counted {
        assert!(declared.contains(bound.name), "{} is not declared as a cap", bound.name);
    }
    for cap in &declared {
        assert!(
            bounds(&config).iter().any(|bound| bound.name == cap),
            "{cap} is not in the registry"
        );
    }
}

#[test]
fn the_declared_memory_of_the_default_configuration_stays_inside_the_envelope() {
    let declared = declared_memory_bytes(&Config::default());
    assert!(declared < 100 * 1024 * 1024, "{declared}");
    assert!(declared > 20 * 1024 * 1024, "{declared}");
}

#[test]
fn a_series_cap_that_is_overfilled_holds_and_is_counted() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut config = host.config();
    config.store.max_series = 20;
    config.store.tiers.max_series = 1;
    let mut agent = Agent::new(config).unwrap();
    for round in 0..5 {
        agent.tick(at(round));
    }
    agent.tick(at(5));
    assert!(agent.store().len() <= 20);
    let rejected = agent.store().latest_value(&SeriesKey::bare("agent.samples_rejected_total"));
    assert!(rejected.is_some_and(|value| value > 0.0), "{rejected:?}");
    let status = agent.status(at(6));
    let tiers = status.history.unwrap();
    assert_eq!(tiers.tiers_series, 1);
    let cap = status.caps.iter().find(|cap| cap.cap == "store.tiers.max_series").unwrap();
    assert_ne!(cap.hits, 0);
}

#[test]
fn memory_does_not_grow_with_the_rounds() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut agent = Agent::new(host.config()).unwrap();
    for round in 0..400 {
        agent.tick(at(round));
    }
    let settled = resident_bytes();
    for round in 400..1_400 {
        agent.tick(at(round));
    }
    let grown = resident_bytes().saturating_sub(settled);
    assert!(grown < 24 * 1024 * 1024, "grew by {grown} bytes in 1000 rounds");
    assert!(agent.store().len() <= 4096);
}

#[cfg(test)]
fn resident_bytes() -> u64 {
    let text = fs::read_to_string("/proc/self/statm").unwrap();
    let pages: u64 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    pages * u64::try_from(rustix::param::page_size()).unwrap()
}
