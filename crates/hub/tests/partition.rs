#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use support::{Env, finding, wait_for};
use sysora_agent::{HubConfig, Sink};
use sysora_protocol::Message;
use sysora_transport::fault::{Direction, Fault, FaultyLink};
use sysora_transport::proxy::FaultProxy;
use sysora_transport::{Fingerprint, Identity, Link, TransportError};
use sysora_uplink::{Dialer, Parts, Strict, SystemClock, TlsDialer, UplinkSettings, start};

struct Boxed(Box<dyn Link>);

impl Link for Boxed {
    fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        self.0.send(message)
    }

    fn receive(&mut self, timeout: Option<Duration>) -> Result<Message, TransportError> {
        self.0.receive(timeout)
    }

    fn set_limits(&mut self, limits: sysora_protocol::Limits) {
        self.0.set_limits(limits);
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        self.0.peer_fingerprint()
    }

    fn close(&mut self) {
        self.0.close();
    }
}

type ScriptFactory =
    Box<dyn FnMut() -> Box<dyn FnMut(Direction, u64, &Message) -> Fault + Send> + Send>;

struct FaultDialer {
    inner: TlsDialer,
    factory: Option<ScriptFactory>,
}

impl Dialer for FaultDialer {
    fn dial(&mut self, identity: &Identity) -> Result<Box<dyn Link>, TransportError> {
        let link = Boxed(self.inner.dial(identity)?);
        match self.factory.as_mut() {
            Some(factory) => Ok(Box::new(FaultyLink::new(link, factory()))),
            None => Ok(Box::new(link)),
        }
    }
}

fn boot(
    env: &Env,
    identity: &Path,
    address: &str,
    tweak: impl FnOnce(&mut UplinkSettings),
    factory: Option<ScriptFactory>,
) -> Parts {
    let config = HubConfig {
        enabled: true,
        address: address.to_owned(),
        server_name: "localhost".to_owned(),
        identity: identity.to_path_buf(),
        spool_dir: env.dir.path().join("spool"),
        ..HubConfig::default()
    };
    let mut settings = UplinkSettings::from_config(&config, "0.1.0-test");
    settings.backoff_min = Duration::from_millis(30);
    settings.backoff_max = Duration::from_millis(200);
    settings.io_timeout = Duration::from_millis(1500);
    tweak(&mut settings);
    let inner = TlsDialer::new(
        address,
        "localhost",
        Duration::from_secs(2),
        Duration::from_millis(1500),
        settings.ceiling,
    );
    let parts = start(
        settings,
        Box::new(FaultDialer { inner, factory }),
        Arc::new(SystemClock),
        Box::new(Strict),
    )
    .unwrap();
    parts.uplink.describe("boot-1", &BTreeMap::new());
    parts
}

fn publish(parts: &mut Parts, from: u64, to: u64) {
    for chunk in (from..=to).collect::<Vec<_>>().chunks(10) {
        parts
            .sink
            .publish(&chunk.iter().map(|seq| finding("boot-1", *seq)).collect::<Vec<_>>())
            .unwrap();
    }
}

#[test]
fn a_partition_spools_on_the_agent_and_everything_arrives_after_it_heals() {
    let env = Env::new();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let proxy = FaultProxy::start(env.hub.address()).unwrap();
    let mut parts = boot(&env, &identity, &proxy.address().to_string(), |_| {}, None);
    publish(&mut parts, 1, 20);
    wait_for("the first records", || env.records("acme") == 20);
    proxy.set_partitioned(true);
    proxy.drop_connections();
    publish(&mut parts, 21, 80);
    wait_for("the link to drop", || !parts.uplink.stats().connected());
    wait_for("spooling", || parts.uplink.stats().spool.pending_records == 60);
    assert_eq!(env.records("acme"), 20);
    proxy.set_partitioned(false);
    wait_for("recovery", || env.records("acme") == 80);
    wait_for("the spool to drain", || parts.uplink.stats().spool.pending_records == 0);
    assert_eq!(parts.uplink.stats().dropped_records(), 0);
    parts.uplink.stop();
}

#[test]
fn a_link_cut_over_and_over_still_stores_every_record_exactly_once() {
    let env = Env::new();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let proxy = FaultProxy::start(env.hub.address()).unwrap();
    proxy.set_cut_after(Some(14_000));
    let address = proxy.address().to_string();
    let mut parts =
        boot(&env, &identity, &address, |settings| settings.batch_max_records = 10, None);
    publish(&mut parts, 1, 300);
    wait_for("every record", || env.records("acme") == 300);
    wait_for("the spool to drain", || parts.uplink.stats().spool.pending_records == 0);
    assert_eq!(env.records("acme"), 300);
    let stats = parts.uplink.stats();
    assert!(stats.connection_losses + stats.failed_attempts > 0, "{stats:?}");
    parts.uplink.stop();
}

#[test]
fn message_loss_duplication_and_reordering_still_deliver_everything_once() {
    let env = Env::new();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let factory: ScriptFactory = Box::new(|| {
        Box::new(|direction, index, message: &Message| match (direction, message) {
            (Direction::Outgoing, Message::Batch(_)) if index % 4 == 1 => Fault::Drop,
            (Direction::Outgoing, Message::Batch(_)) if index % 4 == 2 => Fault::Duplicate,
            (Direction::Incoming, Message::Ack(_)) if index % 5 == 3 => Fault::Hold,
            _ => Fault::Pass,
        })
    });
    let address = env.hub.address().to_string();
    let mut parts =
        boot(&env, &identity, &address, |settings| settings.batch_max_records = 5, Some(factory));
    publish(&mut parts, 1, 60);
    wait_for("every record", || env.records("acme") == 60);
    wait_for("the spool to drain", || parts.uplink.stats().spool.pending_records == 0);
    assert_eq!(env.records("acme"), 60);
    let stats = parts.uplink.stats();
    assert!(stats.connection_losses > 0, "{stats:?}");
    parts.uplink.stop();
}

#[test]
fn spool_overflow_during_a_partition_loses_the_oldest_records_in_order_and_says_so() {
    let env = Env::new();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let proxy = FaultProxy::start(env.hub.address()).unwrap();
    proxy.set_partitioned(true);
    let mut parts = boot(
        &env,
        &identity,
        &proxy.address().to_string(),
        |settings| settings.spool.max_records = 40,
        None,
    );
    for from in (1..=400).step_by(20) {
        publish(&mut parts, from, from + 19);
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_for("overflow accounting", || {
        let stats = parts.uplink.stats();
        stats.spool.pending_records + stats.dropped_records() == 400
    });
    let dropped = parts.uplink.stats().dropped_records();
    assert!(dropped >= 360);
    proxy.set_partitioned(false);
    wait_for("recovery", || {
        parts.uplink.stats().spool.pending_records == 0 && env.records("acme") > 0
    });
    assert_eq!(env.records("acme"), 400 - dropped);
    let spool = env.hosts("acme")[0]["spool"].clone();
    wait_for("the Hub to learn the loss", || {
        env.hosts("acme")[0]["spool"]["dropped_records"].as_u64() == Some(dropped)
    });
    assert!(spool.is_object());
    parts.uplink.stop();
}
