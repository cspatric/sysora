#[cfg(test)]
mod support;

use support::observers::{Canary, Exploding};
use support::{FakeHost, at};
use sysora_agent::{Agent, MemorySink, Record};
use sysora_observers::{Domain, IncidentChange};

#[test]
fn a_custom_observer_runs_beside_the_built_in_ones() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config())
        .sink(sink.clone())
        .observer(Canary::default())
        .build()
        .unwrap();
    let report = agent.tick(at(0));
    assert_eq!(report.findings, 1);
    assert_eq!(report.observer_faults, 0);

    let records = sink.records();
    let finding = records
        .iter()
        .find_map(|record| match record {
            Record::Finding { finding, .. } => Some(finding),
            Record::Incident { .. } | Record::Shadow { .. } => None,
        })
        .unwrap();
    assert_eq!(finding.observer, "canary");
    assert_eq!(finding.rule, "custom.canary");
    assert!(finding.evidence.contains_key("signal"));

    let names: Vec<String> =
        agent.status(at(0)).observers.into_iter().map(|stats| stats.name).collect();
    assert!(names.contains(&"threshold".to_owned()), "{names:?}");
    assert!(names.contains(&"canary".to_owned()), "{names:?}");
}

#[test]
fn findings_of_a_custom_observer_open_incidents_like_any_other() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config())
        .sink(sink.clone())
        .observer(Canary::default())
        .build()
        .unwrap();
    agent.tick(at(0));
    let opened = sink.records().into_iter().find_map(|record| match record {
        Record::Incident { event, .. } => Some(event),
        Record::Finding { .. } | Record::Shadow { .. } => None,
    });
    let event = opened.unwrap();
    assert_eq!(event.change, IncidentChange::Opened);
    assert_eq!(event.incident.domain, Domain::Other);
    assert_eq!(agent.open_incidents().count(), 1);
}

#[test]
fn a_custom_observer_that_panics_is_disabled_without_stopping_the_agent() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let mut agent = Agent::builder(host.config()).observer(Exploding).build().unwrap();
    let mut faults = 0;
    for round in 0..5 {
        let report = agent.tick(at(round));
        assert!(report.samples > 0);
        faults += report.observer_faults;
    }
    assert_eq!(faults, 3);
    let stats = agent.status(at(5)).observers;
    let exploding = stats.iter().find(|stats| stats.name == "exploding").unwrap();
    assert!(exploding.disabled);
    assert_eq!(exploding.runs, 3);
    assert_eq!(agent.ticks(), 5);
}
