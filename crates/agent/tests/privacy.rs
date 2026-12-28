#![allow(clippy::unwrap_used)]

#[cfg(test)]
mod support;

use support::observers::{Canary, Chatty};
use support::{FakeHost, at};
use sysora_agent::{Agent, Config, ConfigError, MemorySink, Record};

const SECRET_URL: &str = "postgres://app:Tr0ub4dor3xyz@db.example.com/main";

fn chatty(findings: usize) -> Chatty {
    Chatty {
        findings,
        summary: format!("pool exhausted for {SECRET_URL}"),
        label: "worker --password hunter2hunter2".to_owned(),
    }
}

fn findings(sink: &MemorySink) -> Vec<sysora_observers::Finding> {
    sink.records()
        .into_iter()
        .filter_map(|record| match record {
            Record::Finding { finding, .. } => Some(finding),
            Record::Incident { .. } | Record::Shadow { .. } => None,
        })
        .collect()
}

#[test]
fn a_secret_in_a_finding_never_reaches_a_sink_or_the_status() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(host.config()).sink(sink.clone()).observer(chatty(2)).build().unwrap();
    agent.tick(at(0));

    let records = serde_json::to_string(&sink.records()).unwrap();
    assert!(!records.contains("Tr0ub4dor3xyz"), "{records}");
    assert!(!records.contains("hunter2hunter2"), "{records}");
    let seen = findings(&sink);
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].summary,
        "pool exhausted for postgres://app:[REDACTED:url_credentials]@db.example.com/main"
    );
    assert_eq!(seen[0].subject.labels["cmdline"], "worker --password [REDACTED:secret_field]");

    let status = agent.status(at(0));
    let text = serde_json::to_string(&status).unwrap();
    assert!(!text.contains("Tr0ub4dor3xyz"), "{text}");
    assert!(!text.contains("hunter2hunter2"), "{text}");
    assert!(status.privacy.redact_secrets);
    assert!(!status.privacy.external_upload);
    assert!(status.privacy.records_changed >= 2);
    assert!(status.privacy.masked["url_credentials"] >= 2);
    assert!(status.privacy.masked["secret_field"] >= 2);
}

#[test]
fn records_without_secrets_are_not_counted_as_changed() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config())
        .sink(sink.clone())
        .observer(Canary::default())
        .build()
        .unwrap();
    agent.tick(at(0));
    assert_ne!(sink.records().len(), 0);
    let status = agent.status(at(0));
    assert_eq!(status.privacy.records_changed, 0);
    assert_eq!(status.privacy.masked.len(), 0);
}

#[test]
fn redaction_can_be_switched_off() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut config = host.config();
    config.privacy.redact_secrets = false;
    let mut agent = Agent::builder(config).sink(sink.clone()).observer(chatty(1)).build().unwrap();
    agent.tick(at(0));
    assert!(findings(&sink)[0].summary.contains("Tr0ub4dor3xyz"));
    assert!(!agent.status(at(0)).privacy.redact_secrets);
}

#[test]
fn sampling_drops_findings_over_the_budget_and_the_status_counts_them() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut config = host.config();
    config.sampling.enabled = true;
    config.sampling.budget_per_window = 3;
    let mut agent = Agent::builder(config).sink(sink.clone()).observer(chatty(10)).build().unwrap();
    agent.tick(at(0));
    assert_eq!(findings(&sink).len(), 3);
    let snapshot = agent.status(at(0)).sampling;
    assert!(snapshot.enabled);
    let chatty = snapshot.sources.iter().find(|source| source.source == "chatty").unwrap();
    assert_eq!((chatty.offered, chatty.accepted, chatty.dropped), (10, 3, 7));
    assert!(agent.sampling().snapshot().sources.iter().any(|source| source.source == "chatty"));
}

#[test]
fn sampling_is_off_by_default_and_every_finding_is_published() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut agent =
        Agent::builder(host.config()).sink(sink.clone()).observer(chatty(10)).build().unwrap();
    agent.tick(at(0));
    assert_eq!(findings(&sink).len(), 10);
    let snapshot = agent.status(at(0)).sampling;
    assert!(!snapshot.enabled);
    assert_eq!(snapshot.sources.len(), 0);
}

#[test]
fn the_privacy_and_sampling_tables_are_read_and_checked() {
    let config = Config::from_toml(
        "[privacy]\nmask_emails = true\nextra_secret_keys = [\"x-internal-key\"]\nallowed_destinations = [\"hub.example.com\"]\n\n[sampling]\nenabled = true\nwindow = \"30s\"\nbudget_per_window = 50\n",
    )
    .unwrap();
    assert!(config.privacy.mask_emails);
    assert!(config.sampling.enabled);
    assert_eq!(config.sampling.budget_per_window, 50);

    for text in [
        "[privacy]\nentropy_threshold = 9.0\n",
        "[privacy]\nallowed_destinations = [\"not a host\"]\n",
        "[sampling]\nbudget_per_window = 0\n",
    ] {
        assert!(matches!(Config::from_toml(text), Err(ConfigError::Invalid(_))), "{text}");
    }
    for text in ["[privacy]\nupload = true\n", "[sampling]\nrate = 5\n"] {
        assert!(matches!(Config::from_toml(text), Err(ConfigError::Syntax(_))), "{text}");
    }
}
