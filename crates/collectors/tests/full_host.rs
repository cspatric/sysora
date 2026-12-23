mod support;

use std::collections::BTreeSet;
use std::time::Duration;

use sysora_collectors::{CollectorHealth, catalog, optional_catalog};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

#[test]
fn every_collector_runs_against_a_complete_host_and_the_catalog_is_exact() {
    let dir = tempfile::tempdir().unwrap();
    let paths = HostPaths::under(dir.path());
    let _bus = support::start_bus(dir.path());
    let mut settings = support::everything();
    settings.journal.executables = vec![support::start_journal(dir.path())];
    let mut collectors = settings.build();
    let mut emitted = BTreeSet::new();
    for round in 0..2 {
        support::populate(dir.path(), round);
        let at = Timestamp::from_unix_millis(round * 10_000);
        let elapsed = Duration::from_secs(round * 10);
        let report = collectors.collect_with_elapsed(&paths, at, elapsed);
        assert!(report.failures.is_empty(), "round {round}: {:?}", report.failures);
        assert!(report.samples.iter().all(|sample| sample.value.is_finite()));
        assert!(report.samples.iter().all(|sample| sample.at == at));
        emitted.extend(report.samples.iter().map(|sample| sample.metric.name().to_owned()));
    }
    for status in collectors.status() {
        assert_eq!(status.health, CollectorHealth::Healthy, "{}", status.name);
        assert!(status.last_samples > 0, "{}", status.name);
    }
    let known: BTreeSet<String> =
        catalog().iter().chain(optional_catalog()).map(|metric| metric.name().to_owned()).collect();
    let unknown: Vec<&String> = emitted.difference(&known).collect();
    assert!(unknown.is_empty(), "emitted but not in the catalog: {unknown:?}");
    let optional = BTreeSet::from(["fs.inodes_used_percent".to_owned()]);
    let silent: Vec<&String> =
        known.difference(&emitted).filter(|name| !optional.contains(*name)).collect();
    assert!(silent.is_empty(), "in the catalog but never emitted: {silent:?}");
}

#[test]
fn an_empty_host_makes_every_collector_that_reads_it_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let paths = HostPaths::under(dir.path());
    let mut collectors = support::everything().build();
    let report = collectors.collect(&paths, Timestamp::EPOCH);
    assert!(report.samples.iter().all(|sample| {
        let name = sample.metric.name();
        name.starts_with("http.") || name.starts_with("net.tcp_diag_")
    }));
    let healthy: Vec<&str> = collectors
        .status()
        .iter()
        .filter(|status| status.health != CollectorHealth::Unavailable)
        .map(|status| status.name)
        .collect();
    assert_eq!(healthy.first(), Some(&"http-checks"));
    assert!(healthy.iter().all(|name| ["http-checks", "sock-diag"].contains(name)));
    assert_eq!(report.failures.len(), collectors.len() - healthy.len());
    assert!(report.failures.iter().all(|failure| failure.unavailable));
}
