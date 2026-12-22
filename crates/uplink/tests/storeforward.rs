#![allow(clippy::unwrap_used, clippy::panic, dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sysora_agent::{Header, HubConfig, Record};
use sysora_observers::{Domain, Finding, Phase, Severity, Subject};
use sysora_protocol::{Ack, Limits, Message, Outcome, Welcome};
use sysora_telemetry::Timestamp;
use sysora_transport::memory::{MemoryLink, memory_pair};
use sysora_transport::{ClientKey, Identity, IdentityInfo, Link, TransportError};
use sysora_uplink::{OffsetClock, Parts, Passthrough, Strict, SystemClock, UplinkSettings, start};
use tempfile::TempDir;

fn finding(seq: u64) -> Record {
    Record::Finding {
        header: Header::new("boot-a", seq),
        resource: BTreeMap::from([("host.name".to_owned(), "node-1".to_owned())]),
        finding: Finding {
            at: Timestamp::from_unix_millis(1_000 + seq),
            observer: "threshold".to_owned(),
            rule: "memory.high_usage".to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            phase: Phase::Raised,
            subject: Subject { metric: "mem.used_percent".to_owned(), labels: BTreeMap::new() },
            summary: "free text that must not leave the host".to_owned(),
            evidence: BTreeMap::from([("value".to_owned(), 93.0)]),
            windows: Vec::new(),
        },
    }
}

fn write_identity(path: &Path) {
    let info = IdentityInfo {
        host_id: "host-1".to_owned(),
        tenant: "tenant-a".to_owned(),
        hub_pin: "00".repeat(32),
        not_after_ms: u64::MAX,
        renew_after_ms: u64::MAX,
    };
    Identity::new(info, ClientKey::generate().unwrap(), vec![1, 2, 3]).save(path).unwrap();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    Accept,
    DeferFirst(u32),
    DropWithoutAck(u32),
    RejectAll,
}

struct MockHub {
    seen: Arc<Mutex<Vec<(String, u64, String)>>>,
    batches: Arc<AtomicU64>,
    online: Arc<AtomicBool>,
    behaviour: Arc<Mutex<Behaviour>>,
    sessions: Arc<AtomicU64>,
}

struct MockDialer {
    online: Arc<AtomicBool>,
    links: Sender<MemoryLink>,
}

impl Dialer for MockDialer {
    fn dial(&mut self, _identity: &Identity) -> Result<Box<dyn Link>, TransportError> {
        if !self.online.load(Ordering::SeqCst) {
            return Err(TransportError::Io(std::io::Error::other("hub unreachable")));
        }
        let (client, server) = memory_pair(Limits::default());
        self.links.send(server).map_err(|_| TransportError::Closed)?;
        Ok(Box::new(client))
    }
}

fn serve(mut link: MemoryLink, hub: &MockHubShared) {
    let Ok(Message::Hello(hello)) = link.receive(Some(Duration::from_secs(5))) else { return };
    assert_ne!(hello.boot_id, "");
    hub.sessions.fetch_add(1, Ordering::SeqCst);
    let welcome = Welcome {
        protocol: 1,
        hub_version: "test".to_owned(),
        session_id: 7,
        server_time_ms: SystemClock_now(),
        limits: Limits::default(),
        window: 1,
        keepalive_ms: 60_000,
        renew_recommended: false,
    };
    if link.send(&Message::Welcome(welcome)).is_err() {
        return;
    }
    loop {
        let Ok(message) = link.receive(Some(Duration::from_secs(10))) else { return };
        match message {
            Message::Batch(batch) => {
                let number = hub.batches.fetch_add(1, Ordering::SeqCst);
                let behaviour = *hub.behaviour.lock().unwrap();
                match behaviour {
                    Behaviour::DropWithoutAck(count) if number < u64::from(count) => {
                        let mut seen = hub.seen.lock().unwrap();
                        for record in &batch.records {
                            seen.push((
                                record.boot_id.clone(),
                                record.seq,
                                String::from_utf8_lossy(&record.payload).into_owned(),
                            ));
                        }
                        return;
                    }
                    Behaviour::DeferFirst(count) if number < u64::from(count) => {
                        let ack = Ack {
                            batch_id: batch.batch_id,
                            outcome: Outcome::Deferred,
                            retry_after_ms: 50,
                            ..Ack::default()
                        };
                        let _ = link.send(&Message::Ack(ack));
                    }
                    Behaviour::RejectAll => {
                        let ack = Ack {
                            batch_id: batch.batch_id,
                            outcome: Outcome::Rejected,
                            ..Ack::default()
                        };
                        let _ = link.send(&Message::Ack(ack));
                    }
                    _ => {
                        let mut seen = hub.seen.lock().unwrap();
                        let mut duplicates = 0;
                        for record in &batch.records {
                            let entry = (
                                record.boot_id.clone(),
                                record.seq,
                                String::from_utf8_lossy(&record.payload).into_owned(),
                            );
                            if seen.iter().any(|known| known.0 == entry.0 && known.1 == entry.1) {
                                duplicates += 1;
                            } else {
                                seen.push(entry);
                            }
                        }
                        let ack = Ack {
                            batch_id: batch.batch_id,
                            outcome: Outcome::Accepted,
                            accepted: u32::try_from(batch.records.len() - duplicates).unwrap(),
                            duplicates: u32::try_from(duplicates).unwrap(),
                            ..Ack::default()
                        };
                        if link.send(&Message::Ack(ack)).is_err() {
                            return;
                        }
                    }
                }
            }
            Message::Ping(ping) => {
                let _ = link.send(&Message::Pong(ping));
            }
            _ => return,
        }
    }
}

#[allow(non_snake_case)]
fn SystemClock_now() -> u64 {
    use sysora_uplink::Clock;
    SystemClock.now_ms()
}

struct MockHubShared {
    seen: Arc<Mutex<Vec<(String, u64, String)>>>,
    batches: Arc<AtomicU64>,
    behaviour: Arc<Mutex<Behaviour>>,
    sessions: Arc<AtomicU64>,
}

fn mock(behaviour: Behaviour, online: bool) -> (MockHub, MockDialer) {
    let hub = MockHub {
        seen: Arc::new(Mutex::new(Vec::new())),
        batches: Arc::new(AtomicU64::new(0)),
        online: Arc::new(AtomicBool::new(online)),
        behaviour: Arc::new(Mutex::new(behaviour)),
        sessions: Arc::new(AtomicU64::new(0)),
    };
    let (tx, rx): (Sender<MemoryLink>, Receiver<MemoryLink>) = mpsc::channel();
    let shared = MockHubShared {
        seen: Arc::clone(&hub.seen),
        batches: Arc::clone(&hub.batches),
        behaviour: Arc::clone(&hub.behaviour),
        sessions: Arc::clone(&hub.sessions),
    };
    thread::spawn(move || {
        while let Ok(link) = rx.recv() {
            serve(link, &shared);
        }
    });
    let dialer = MockDialer { online: Arc::clone(&hub.online), links: tx };
    (hub, dialer)
}

fn settings(dir: &Path) -> UplinkSettings {
    let config = HubConfig {
        enabled: true,
        address: "hub.example.com:7443".to_owned(),
        identity: dir.join("identity.pem"),
        spool_dir: dir.join("spool"),
        ..HubConfig::default()
    };
    let mut settings = UplinkSettings::from_config(&config, "0.1.0-test");
    settings.backoff_min = Duration::from_millis(20);
    settings.backoff_max = Duration::from_millis(100);
    settings.io_timeout = Duration::from_secs(2);
    settings
}

fn begin(dir: &Path, dialer: MockDialer, redact: bool) -> Parts {
    let redactor: Box<dyn sysora_uplink::Redactor> =
        if redact { Box::new(Strict) } else { Box::new(Passthrough) };
    let parts = start(settings(dir), Box::new(dialer), Arc::new(SystemClock), redactor).unwrap();
    parts
        .uplink
        .describe("boot-a", &BTreeMap::from([("host.name".to_owned(), "node-1".to_owned())]));
    parts
}

fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn seqs(hub: &MockHub) -> BTreeSet<u64> {
    hub.seen.lock().unwrap().iter().map(|entry| entry.1).collect()
}

#[test]
fn records_reach_the_hub_and_leave_the_spool() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (hub, dialer) = mock(Behaviour::Accept, true);
    let mut parts = begin(dir.path(), dialer, true);
    let records: Vec<Record> = (1..=50).map(finding).collect();
    parts.sink.publish(&records).unwrap();
    wait_for("delivery", || seqs(&hub).len() == 50);
    wait_for("the spool to drain", || parts.uplink.stats().spool.pending_records == 0);
    let stats = parts.uplink.stats();
    assert_eq!(stats.records_acked, 50);
    assert_eq!(stats.dropped_records(), 0);
    assert!(stats.connected());
    let order: Vec<u64> = hub.seen.lock().unwrap().iter().map(|entry| entry.1).collect();
    assert_eq!(order, (1..=50).collect::<Vec<_>>());
    parts.uplink.stop();
}

#[test]
fn free_text_never_leaves_the_host_with_the_strict_default() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (hub, dialer) = mock(Behaviour::Accept, true);
    let mut parts = begin(dir.path(), dialer, true);
    parts.sink.publish(&[finding(1)]).unwrap();
    wait_for("delivery", || seqs(&hub).len() == 1);
    let payload = hub.seen.lock().unwrap()[0].2.clone();
    assert!(!payload.contains("free text"));
    assert!(payload.contains("memory.high_usage"));
    parts.uplink.stop();

    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (hub, dialer) = mock(Behaviour::Accept, true);
    let mut parts = begin(dir.path(), dialer, false);
    parts.sink.publish(&[finding(1)]).unwrap();
    wait_for("delivery", || seqs(&hub).len() == 1);
    assert!(hub.seen.lock().unwrap()[0].2.contains("free text"));
    parts.uplink.stop();
}

#[test]
fn records_wait_in_the_spool_while_the_hub_is_unreachable_and_arrive_in_order_later() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (hub, dialer) = mock(Behaviour::Accept, false);
    let mut parts = begin(dir.path(), dialer, true);
    parts.sink.publish(&(1..=30).map(finding).collect::<Vec<_>>()).unwrap();
    wait_for("spooling", || parts.uplink.stats().spool.pending_records == 30);
    wait_for("a failed attempt", || parts.uplink.stats().failed_attempts > 0);
    assert!(!parts.uplink.stats().connected());
    assert!(seqs(&hub).is_empty());
    hub.online.store(true, Ordering::SeqCst);
    wait_for("recovery", || seqs(&hub).len() == 30);
    let order: Vec<u64> = hub.seen.lock().unwrap().iter().map(|entry| entry.1).collect();
    assert_eq!(order, (1..=30).collect::<Vec<_>>());
    parts.uplink.stop();
}

#[test]
fn a_connection_lost_before_the_ack_sends_the_batch_again() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (hub, dialer) = mock(Behaviour::DropWithoutAck(2), true);
    let mut parts = begin(dir.path(), dialer, true);
    parts.sink.publish(&(1..=10).map(finding).collect::<Vec<_>>()).unwrap();
    wait_for("redelivery", || {
        let stats = parts.uplink.stats();
        stats.records_acked + stats.duplicates == 10
    });
    assert!(parts.uplink.stats().duplicates > 0);
    assert_eq!(seqs(&hub).len(), 10);
    assert!(hub.sessions.load(Ordering::SeqCst) >= 3);
    assert!(parts.uplink.stats().connection_losses >= 2);
    parts.uplink.stop();
}

#[test]
fn a_deferred_batch_is_retried_after_the_delay() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (hub, dialer) = mock(Behaviour::DeferFirst(2), true);
    let mut parts = begin(dir.path(), dialer, true);
    parts.sink.publish(&[finding(1), finding(2)]).unwrap();
    wait_for("delivery", || seqs(&hub).len() == 2);
    assert!(parts.uplink.stats().deferred_batches >= 2);
    assert_eq!(hub.sessions.load(Ordering::SeqCst), 1);
    parts.uplink.stop();
}

#[test]
fn a_rejected_batch_is_dropped_and_counted() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (_hub, dialer) = mock(Behaviour::RejectAll, true);
    let mut parts = begin(dir.path(), dialer, true);
    parts.sink.publish(&[finding(1), finding(2), finding(3)]).unwrap();
    wait_for("rejection", || parts.uplink.stats().rejected_records == 3);
    wait_for("the spool to drain", || parts.uplink.stats().spool.pending_records == 0);
    parts.uplink.stop();
}

#[test]
fn without_an_identity_the_agent_keeps_spooling_and_says_it_is_not_enrolled() {
    let dir = TempDir::new().unwrap();
    let (_hub, dialer) = mock(Behaviour::Accept, true);
    let mut parts = begin(dir.path(), dialer, true);
    parts.sink.publish(&[finding(1)]).unwrap();
    wait_for("not enrolled", || {
        parts.uplink.stats().state == sysora_uplink::LinkState::NotEnrolled
    });
    wait_for("spooling", || parts.uplink.stats().spool.pending_records == 1);
    assert!(parts.uplink.stats().last_error.unwrap().contains("hub join"));
    parts.uplink.stop();
}

#[test]
fn a_restart_resumes_from_the_spool() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (_hub, dialer) = mock(Behaviour::Accept, false);
    let mut parts = begin(dir.path(), dialer, true);
    parts.sink.publish(&(1..=20).map(finding).collect::<Vec<_>>()).unwrap();
    wait_for("spooling", || parts.uplink.stats().spool.pending_records == 20);
    parts.uplink.stop();

    let (hub, dialer) = mock(Behaviour::Accept, true);
    let parts = begin(dir.path(), dialer, true);
    wait_for("resumed delivery", || seqs(&hub).len() == 20);
    parts.uplink.stop();
}

#[test]
fn spool_overflow_drops_the_oldest_records_and_counts_them() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (hub, dialer) = mock(Behaviour::Accept, false);
    let mut settings = settings(dir.path());
    settings.spool.max_records = 40;
    let mut parts =
        start(settings, Box::new(dialer), Arc::new(SystemClock), Box::new(Strict)).unwrap();
    parts.uplink.describe("boot-a", &BTreeMap::new());
    for chunk in (1..=400_u64).collect::<Vec<_>>().chunks(20) {
        parts.sink.publish(&chunk.iter().map(|seq| finding(*seq)).collect::<Vec<_>>()).unwrap();
        thread::sleep(Duration::from_millis(5));
    }
    wait_for("overflow accounting", || {
        let stats = parts.uplink.stats();
        stats.spool.pending_records + stats.dropped_records() == 400
    });
    let stats = parts.uplink.stats();
    assert!(stats.spool.pending_records <= 40);
    assert!(stats.dropped_records() >= 360);
    hub.online.store(true, Ordering::SeqCst);
    wait_for("delivery of the survivors", || parts.uplink.stats().spool.pending_records == 0);
    let order: Vec<u64> = hub.seen.lock().unwrap().iter().map(|entry| entry.1).collect();
    assert_eq!(order.len() as u64, 400 - stats.dropped_records());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(*order.last().unwrap(), 400);
    parts.uplink.stop();
}

#[test]
fn publishing_never_blocks_even_when_the_hub_is_down_and_the_queue_overflows() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (_hub, dialer) = mock(Behaviour::Accept, false);
    let mut parts = begin(dir.path(), dialer, true);
    let started = Instant::now();
    for seq in 1..=20_000 {
        let _ = parts.sink.publish(&[finding(seq)]);
    }
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    let detail = parts.sink.detail().unwrap();
    assert!(detail["dropped_records"].as_u64().is_some());
    parts.uplink.stop();
}

#[test]
fn the_clock_offset_is_reported_as_skew() {
    let dir = TempDir::new().unwrap();
    write_identity(&dir.path().join("identity.pem"));
    let (_hub, dialer) = mock(Behaviour::Accept, true);
    let redactor: Box<dyn sysora_uplink::Redactor> = Box::new(Strict);
    let parts = start(
        settings(dir.path()),
        Box::new(dialer),
        Arc::new(OffsetClock::new(-3_600_000)),
        redactor,
    )
    .unwrap();
    parts.uplink.describe("boot-a", &BTreeMap::new());
    wait_for("connection", || parts.uplink.stats().connected());
    let skew = parts.uplink.stats().clock_skew_ms;
    assert!((3_500_000..=3_700_000).contains(&skew), "{skew}");
    parts.uplink.stop();
}

use sysora_agent::Sink as _;
use sysora_uplink::Dialer;
