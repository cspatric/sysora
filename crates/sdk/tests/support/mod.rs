#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sysora_agent::{
    Agent, Config, Header, HubConfig, ModelsConfig, Outbound, Record, Sink, StatusConfig,
    StatusReport,
};
use sysora_cognition::CaseFile;
use sysora_host::HostPaths;
use sysora_hub::{Hub, HubSettings, request_unix};
use sysora_observers::{
    Domain, Finding, Incident, IncidentChange, IncidentEvent, Member, Phase, Severity, Subject,
};
use sysora_protocol::Limits;
use sysora_telemetry::Timestamp;
use sysora_transport::{ClientSettings, EnrollmentToken, enroll};
use sysora_uplink::{Parts, Strict, SystemClock, TlsDialer, UplinkSettings, start};
use tempfile::TempDir;

pub struct Env {
    pub dir: TempDir,
    pub hub: Hub,
}

impl Env {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let settings = HubSettings {
            data_dir: dir.path().join("hub"),
            listen: "127.0.0.1:0".to_owned(),
            operator_listen: "127.0.0.1:0".to_owned(),
            server_names: vec!["localhost".to_owned(), "127.0.0.1".to_owned()],
            api_listen: format!("unix:{}", dir.path().join("api.sock").display()),
            io_timeout: Duration::from_secs(5),
            records_per_minute: u32::MAX,
            ..HubSettings::default()
        };
        let hub = Hub::start(settings).unwrap();
        Self { dir, hub }
    }

    pub fn socket(&self) -> PathBuf {
        self.hub.api_socket().clone()
    }

    pub fn operator_address(&self) -> String {
        self.hub.operator_address().unwrap().to_string()
    }

    pub fn api(&self, method: &str, target: &str, body: Option<&Value>) -> (u16, Value) {
        request_unix(self.hub.api_socket(), method, target, body, Duration::from_secs(5)).unwrap()
    }

    pub fn get(&self, target: &str) -> Value {
        let (status, value) = self.api("GET", target, None);
        assert_eq!(status, 200, "{target}: {value}");
        value
    }

    fn settings(&self, address: &str) -> ClientSettings {
        ClientSettings {
            address: address.to_owned(),
            server_name: "localhost".to_owned(),
            pin: self.hub.pin(),
            connect_timeout: Duration::from_secs(5),
            io_timeout: Duration::from_secs(5),
            limits: Limits::default(),
        }
    }

    fn enroll_as(&self, tenant: &str, name: &str, role: &str) -> (PathBuf, String) {
        let (status, value) = self.api(
            "POST",
            "/v1/enroll",
            Some(&json!({"tenant": tenant, "name": name, "role": role})),
        );
        assert_eq!(status, 200, "{value}");
        let token = EnrollmentToken::parse(value["token"].as_str().unwrap()).unwrap();
        let identity =
            enroll(&self.settings(&self.hub.address().to_string()), &token, "0.1.0-test", name)
                .unwrap();
        let path = self.dir.path().join(format!("{role}-{tenant}-{name}.pem"));
        identity.save(&path).unwrap();
        (path, identity.info().host_id.clone())
    }

    pub fn enroll_host(&self, tenant: &str, name: &str) -> (PathBuf, String) {
        self.enroll_as(tenant, name, "host")
    }

    pub fn enroll_operator(&self, tenant: &str, name: &str) -> PathBuf {
        self.enroll_as(tenant, name, "operator").0
    }

    pub fn hosts(&self, tenant: &str) -> Vec<Value> {
        self.get(&format!("/v1/hosts?tenant={tenant}"))["hosts"].as_array().unwrap().clone()
    }

    pub fn incidents(&self, tenant: &str) -> Vec<Value> {
        self.get(&format!("/v1/incidents?tenant={tenant}&limit=1000"))["incidents"]
            .as_array()
            .unwrap()
            .clone()
    }
}

pub fn producer(env: &Env, identity: &Path, tag: &str, boot: &str) -> Parts {
    let address = env.hub.address().to_string();
    let config = HubConfig {
        enabled: true,
        address: address.clone(),
        server_name: "localhost".to_owned(),
        identity: identity.to_path_buf(),
        spool_dir: env.dir.path().join(format!("spool-{tag}")),
        send_status: true,
        send_cases: true,
        ..HubConfig::default()
    };
    let mut settings = UplinkSettings::from_config(&config, "0.1.0-test");
    settings.backoff_min = Duration::from_millis(30);
    settings.backoff_max = Duration::from_millis(200);
    settings.io_timeout = Duration::from_secs(3);
    settings.feed.status_period = Some(Duration::from_millis(100));
    let dialer = TlsDialer::new(
        &address,
        "localhost",
        Duration::from_secs(2),
        Duration::from_secs(3),
        settings.ceiling,
    );
    let mut parts =
        start(settings, Box::new(dialer), Arc::new(SystemClock), Box::new(Strict)).unwrap();
    parts.outbound.attach(boot, &BTreeMap::from([("host.name".to_owned(), tag.to_owned())]));
    parts
}

pub fn finding(boot: &str, seq: u64) -> Record {
    Record::Finding {
        header: Header::new(boot, seq),
        resource: BTreeMap::new(),
        finding: Finding {
            at: Timestamp::from_unix_millis(1_000 + seq),
            observer: "threshold".to_owned(),
            rule: "memory.high_usage".to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            phase: Phase::Raised,
            subject: Subject { metric: "mem.used_percent".to_owned(), labels: BTreeMap::new() },
            summary: "high".to_owned(),
            evidence: BTreeMap::new(),
            windows: Vec::new(),
        },
    }
}

pub fn member(observer: &str, rule: &str, metric: &str, summary: &str, since: u64) -> Member {
    let subject = Subject {
        metric: metric.to_owned(),
        labels: BTreeMap::from([("resource".to_owned(), "memory".to_owned())]),
    };
    Member {
        finding: format!("{observer}/{rule}/{subject}"),
        rule: rule.to_owned(),
        subject,
        severity: Severity::Warning,
        summary: summary.to_owned(),
        since: Timestamp::from_unix_millis(since),
        cleared_at: None,
        occurrences: 1,
        last_raised_at: None,
    }
}

pub fn incident(
    boot: &str,
    seq: u64,
    id: &str,
    change: IncidentChange,
    members: Vec<Member>,
) -> Record {
    let resolved = (change == IncidentChange::Resolved).then(|| Timestamp::from_unix_millis(5_000));
    Record::Incident {
        header: Header::new(boot, seq),
        resource: BTreeMap::new(),
        event: IncidentEvent {
            change,
            incident: Incident {
                id: id.to_owned(),
                domain: Domain::Memory,
                severity: Severity::Warning,
                peak_severity: Severity::Warning,
                opened_at: Timestamp::from_unix_millis(1_000),
                updated_at: Timestamp::from_unix_millis(1_000 + seq),
                resolved_at: resolved,
                members,
            },
        },
    }
}

pub fn report(ticks: u64) -> StatusReport {
    let dir = TempDir::new().unwrap();
    let config = Config {
        paths: HostPaths::under(dir.path()),
        sinks: Vec::new(),
        status: StatusConfig { enabled: false, ..StatusConfig::default() },
        models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
        ..Config::default()
    };
    let mut agent = Agent::new(config).unwrap();
    for round in 0..ticks {
        agent.tick(Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000));
    }
    agent.status(Timestamp::from_unix_millis(1_700_000_000_000 + ticks * 10_000))
}

pub fn case(id: &str) -> CaseFile {
    serde_json::from_value(json!({
        "schema": 1,
        "id": id,
        "opened_at": 1_700_000_000_000_u64,
        "trigger": "memory",
        "policy": "information_gain_per_cost",
        "table_version": 1,
        "stop": "confident",
        "leading": "memory_cgroup_limit",
        "leading_belief": 0.91,
        "hypotheses": [
            {"mechanism": "memory_cgroup_limit", "belief": 0.91,
             "supporting": ["cgroup_memory_near_limit", "cgroup_memory_events"],
             "contradicting": [], "falsifying": []},
            {"mechanism": "cpu_throttling", "belief": 0.0,
             "supporting": [], "contradicting": [], "falsifying": ["cgroup_memory_near_limit"]}
        ],
        "evidence": [
            {"probe": "cgroup.memory", "fact": "cgroup_memory_near_limit", "holds": true},
            {"probe": "cgroup.cpu", "fact": "cgroup_throttled", "holds": false}
        ],
        "probes": [
            {"probe": "cgroup.memory", "state": "observed", "cost": "c1", "elapsed_micros": 120,
             "output_bytes": 400, "sources": ["/sys/fs/cgroup/memory.max"]}
        ],
        "cpu_micros": 900,
        "wall_micros": 1200,
        "limitations": ["no container runtime was inspected"]
    }))
    .unwrap()
}

pub fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn at(millis: u64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + millis)
}

pub struct Fleet {
    pub env: Env,
    pub operator: PathBuf,
    pub hosts: Vec<String>,
    pub parts: Vec<Parts>,
}

pub fn fleet(count: usize) -> Fleet {
    let env = Env::new();
    let status = report(1);
    let mut parts = Vec::new();
    let mut hosts = Vec::new();
    for index in 0..count {
        let name = format!("node-{index}");
        let (identity, host) = env.enroll_host("acme", &name);
        let mut agent = producer(&env, &identity, &name, "boot-1");
        wait_for("the link", || agent.uplink.stats().connected());
        wait_for("the status gate", || agent.outbound.status_due(Instant::now()));
        agent.outbound.status(&status, at(1_000));
        agent.outbound.case_file(&case(&format!("memory-{index}")), at(2_000));
        let members = vec![
            member("threshold", "memory.high_usage", "mem.used_percent", "memory is high", 1_000),
            member(
                "model",
                "model.memory_pressure",
                "model.score",
                "the model score is high",
                1_100,
            ),
        ];
        agent
            .sink
            .publish(&[
                incident("boot-1", 1, &format!("memory-{index}"), IncidentChange::Opened, members),
                incident("boot-1", 2, &format!("disk-{index}"), IncidentChange::Opened, Vec::new()),
                incident(
                    "boot-1",
                    3,
                    &format!("disk-{index}"),
                    IncidentChange::Resolved,
                    Vec::new(),
                ),
            ])
            .unwrap();
        hosts.push(host);
        parts.push(agent);
    }
    wait_for("every incident", || env.incidents("acme").len() == count * 2);
    wait_for("every status", || env.hosts("acme").iter().all(|host| host["status"]["ticks"] == 1));
    wait_for("every case file", || {
        hosts.iter().enumerate().all(|(index, host)| {
            env.api("GET", &format!("/v1/cases?tenant=acme&host={host}&id=memory-{index}"), None).0
                == 200
        })
    });
    let operator = env.enroll_operator("acme", "alice");
    Fleet { env, operator, hosts, parts }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        for parts in self.parts.drain(..) {
            parts.uplink.stop();
        }
    }
}
