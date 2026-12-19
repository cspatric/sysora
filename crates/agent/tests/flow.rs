#[cfg(test)]
mod support;

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use support::{FakeHost, at};
use sysora_agent::{Agent, Config, DropPolicy, FlowConfig, MemorySink, Record, Sink, SinkError};
use sysora_observers::{Domain, Finding, Observer, Output, Phase, Severity, Subject, Update};
use sysora_telemetry::{Labels, SeriesKey};

const PATIENCE: Duration = Duration::from_secs(10);

struct Chatty {
    per_round: usize,
}

impl Observer for Chatty {
    fn name(&self) -> &'static str {
        "chatty"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        for index in 0..self.per_round {
            output.finding(Finding {
                at: update.at,
                observer: "chatty".to_owned(),
                rule: format!("custom.chatty{index}"),
                domain: Domain::Other,
                severity: Severity::Info,
                phase: Phase::Raised,
                subject: Subject::of(&SeriesKey::new("custom.signal", Labels::new())),
                summary: "Something happened".to_owned(),
                evidence: BTreeMap::new(),
                windows: Vec::new(),
            });
        }
    }
}

struct Stuck {
    started: Sender<()>,
    release: Receiver<()>,
}

impl Sink for Stuck {
    fn name(&self) -> &'static str {
        "stuck"
    }

    fn publish(&mut self, _records: &[Record]) -> Result<(), SinkError> {
        self.started.send(()).ok();
        self.release.recv_timeout(PATIENCE).ok();
        Ok(())
    }
}

fn stuck() -> (Stuck, Receiver<()>, Sender<()>) {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    (Stuck { started: started_tx, release: release_rx }, started_rx, release_tx)
}

fn configured(host: &FakeHost, queue: usize, drop: DropPolicy) -> Config {
    Config {
        flow: FlowConfig {
            sink_queue_records: queue,
            drop,
            settle: Duration::from_millis(200),
            flush_timeout: Duration::from_millis(300),
        },
        ..host.config()
    }
}

#[test]
fn a_sink_that_stops_answering_never_stalls_the_rounds_and_its_queue_stays_bounded() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let (blocked, started, release) = stuck();
    let healthy = MemorySink::new();
    let mut agent = Agent::builder(configured(&host, 8, DropPolicy::Oldest))
        .sink(blocked)
        .sink(healthy.clone())
        .observer(Chatty { per_round: 5 })
        .build()
        .unwrap();
    let begun = Instant::now();
    for round in 0..40 {
        agent.tick(at(round));
    }
    assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
    started.recv_timeout(PATIENCE).unwrap();
    let status = agent.status(at(40));
    let flow = &status.flow[0];
    assert_eq!(flow.name, "stuck");
    assert_eq!(flow.capacity, 8);
    assert!(flow.high_water <= 8, "{flow:?}");
    assert!(flow.depth <= 16, "{flow:?}");
    assert!(flow.dropped >= 150, "{flow:?}");
    assert_eq!(status.flow[1].dropped, 0);
    assert!(healthy.records().len() >= 200);
    assert!(!status.sinks[0].failing);
    let cap = status.caps.iter().find(|cap| cap.cap == "flow.sink_queue_records").unwrap();
    assert_eq!((cap.limit, cap.hits), (8, flow.dropped));
    agent.tick(at(41));
    let series = |name: &str, sink: &str| {
        agent
            .store()
            .latest_value(&SeriesKey::new(name.to_owned(), Labels::single("sink", sink.to_owned())))
    };
    assert!(series("agent.sink_dropped_total", "stuck").is_some_and(|dropped| dropped >= 150.0));
    assert_eq!(series("agent.sink_dropped_total", "memory"), Some(0.0));
    assert!(series("agent.sink_queue_depth", "stuck").is_some_and(|depth| depth <= 16.0));
    for _ in 0..4 {
        release.send(()).ok();
    }
}

#[test]
fn stopping_the_agent_gives_up_on_a_stuck_sink_within_the_flush_timeout() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let (blocked, started, release) = stuck();
    let mut agent = Agent::builder(configured(&host, 8, DropPolicy::Newest))
        .sink(blocked)
        .observer(Chatty { per_round: 3 })
        .build()
        .unwrap();
    for round in 0..5 {
        agent.tick(at(round));
    }
    started.recv_timeout(PATIENCE).unwrap();
    let begun = Instant::now();
    agent.stop();
    assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
    let flow = agent.status(at(6)).flow.remove(0);
    assert!(flow.abandoned > 0, "{flow:?}");
    for _ in 0..4 {
        release.send(()).ok();
    }
}

#[test]
fn a_healthy_sink_has_every_record_when_the_round_returns() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config())
        .sink(sink.clone())
        .observer(Chatty { per_round: 4 })
        .build()
        .unwrap();
    for round in 0..10 {
        agent.tick(at(round));
        let findings = sink
            .records()
            .iter()
            .filter(|record| matches!(record, Record::Finding { finding, .. } if finding.observer == "chatty"))
            .count();
        assert_eq!(findings, 4 * (usize::try_from(round).unwrap() + 1));
    }
    let flow = agent.status(at(10)).flow.remove(0);
    assert_eq!((flow.dropped, flow.depth, flow.errors), (0, 0, 0));
    assert!(flow.delivered >= 40);
}
