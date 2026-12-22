#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sysora_agent::{
    Agent, Config, Header, HubConfig, ModelsConfig, Outbound, Record, StatusConfig, StatusReport,
};
use sysora_cognition::{CASE_SCHEMA, CaseFile, Mechanism, TABLE_VERSION};
use sysora_host::HostPaths;
use sysora_hub::{Hub, HubSettings, TenantId, request_unix};
use sysora_observers::{
    Domain, Finding, Incident, IncidentChange, IncidentEvent, Phase, Severity, Subject,
};
use sysora_protocol::Limits;
use sysora_telemetry::Timestamp;
use sysora_transport::{ClientSettings, EnrollmentToken, Fingerprint, enroll};
use sysora_uplink::{Clock, Parts, Strict, SystemClock, TlsDialer, UplinkSettings, start};
use tempfile::TempDir;

pub struct Env {
    pub dir: TempDir,
    pub hub: Hub,
}

pub fn settings(dir: &Path) -> HubSettings {
    HubSettings {
        data_dir: dir.join("hub"),
        listen: "127.0.0.1:0".to_owned(),
        server_names: vec!["localhost".to_owned(), "127.0.0.1".to_owned()],
        api_listen: format!("unix:{}", dir.join("api.sock").display()),
        io_timeout: Duration::from_secs(5),
        ..HubSettings::default()
    }
}

impl Env {
    pub fn new() -> Self {
        Self::with(|_| {})
    }

    pub fn with(change: impl FnOnce(&mut HubSettings)) -> Self {
        let dir = TempDir::new().unwrap();
        let mut hub_settings = settings(dir.path());
        change(&mut hub_settings);
        let hub = Hub::start(hub_settings).unwrap();
        Self { dir, hub }
    }

    pub fn restart(self) -> Self {
        let Self { dir, hub } = self;
        hub.stop();
        let hub = Hub::start(settings(dir.path())).unwrap();
        Self { dir, hub }
    }

    #[allow(clippy::needless_pass_by_value)]
    pub fn api(&self, method: &str, target: &str, body: Option<Value>) -> (u16, Value) {
        request_unix(self.hub.api_socket(), method, target, body.as_ref(), Duration::from_secs(5))
            .unwrap()
    }

    pub fn get(&self, target: &str) -> Value {
        let (status, value) = self.api("GET", target, None);
        assert_eq!(status, 200, "{target}: {value}");
        value
    }

    pub fn client_settings(&self, address: &str) -> ClientSettings {
        ClientSettings {
            address: address.to_owned(),
            server_name: "localhost".to_owned(),
            pin: self.hub.pin(),
            connect_timeout: Duration::from_secs(5),
            io_timeout: Duration::from_secs(5),
            limits: Limits::default(),
        }
    }

    pub fn token(&self, tenant: &str, name: &str) -> String {
        let (status, value) =
            self.api("POST", "/v1/enroll", Some(json!({"tenant": tenant, "name": name})));
        assert_eq!(status, 200, "{value}");
        value["token"].as_str().unwrap().to_owned()
    }

    pub fn enroll_host(&self, tenant: &str, name: &str) -> (PathBuf, String) {
        let token = EnrollmentToken::parse(&self.token(tenant, name)).unwrap();
        let identity = enroll(
            &self.client_settings(&self.hub.address().to_string()),
            &token,
            "0.1.0-test",
            name,
        )
        .unwrap();
        let path = self.dir.path().join(format!("{tenant}-{name}.pem"));
        identity.save(&path).unwrap();
        (path, identity.info().host_id.clone())
    }

    pub fn hosts(&self, tenant: &str) -> Vec<Value> {
        self.get(&format!("/v1/hosts?tenant={tenant}"))["hosts"].as_array().unwrap().clone()
    }

    pub fn incidents(&self, tenant: &str) -> Vec<Value> {
        self.get(&format!("/v1/incidents?tenant={tenant}"))["incidents"].as_array().unwrap().clone()
    }

    pub fn records(&self, tenant: &str) -> u64 {
        self.hub.store().record_count(&TenantId::new(tenant).unwrap()).unwrap()
    }
}

pub fn agent(
    env: &Env,
    identity: &Path,
    name: &str,
    address: &str,
    clock: Arc<dyn Clock>,
    boot: &str,
) -> Parts {
    let config = HubConfig {
        enabled: true,
        address: address.to_owned(),
        server_name: "localhost".to_owned(),
        identity: identity.to_path_buf(),
        spool_dir: env
            .dir
            .path()
            .join(format!("spool-{}-{boot}", identity.file_stem().unwrap().to_string_lossy())),
        ..HubConfig::default()
    };
    let mut settings = UplinkSettings::from_config(&config, "0.1.0-test");
    settings.backoff_min = Duration::from_millis(30);
    settings.backoff_max = Duration::from_millis(200);
    settings.io_timeout = Duration::from_secs(3);
    let dialer = TlsDialer::new(
        address,
        "localhost",
        Duration::from_secs(2),
        Duration::from_secs(3),
        settings.ceiling,
    );
    let parts = start(settings, Box::new(dialer), clock, Box::new(Strict)).unwrap();
    parts.uplink.describe(boot, &BTreeMap::from([("host.name".to_owned(), name.to_owned())]));
    parts
}

pub fn plain_agent(env: &Env, identity: &Path, name: &str) -> Parts {
    agent(env, identity, name, &env.hub.address().to_string(), Arc::new(SystemClock), "boot-1")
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

pub fn incident(boot: &str, seq: u64, id: &str, change: IncidentChange) -> Record {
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
                members: Vec::new(),
            },
        },
    }
}

pub fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn pin_of(env: &Env) -> Fingerprint {
    env.hub.pin()
}

pub fn producer(env: &Env, identity: &Path, address: &str, boot: &str, tag: &str) -> Parts {
    let config = HubConfig {
        enabled: true,
        address: address.to_owned(),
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
        address,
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

pub fn case(id: &str, belief: f64, padding: usize) -> CaseFile {
    CaseFile {
        schema: CASE_SCHEMA,
        id: id.to_owned(),
        opened_at: Timestamp::from_unix_millis(5),
        trigger: "memory".to_owned(),
        policy: "information_gain_per_cost".to_owned(),
        table_version: TABLE_VERSION,
        stop: None,
        leading: Mechanism::Undetermined,
        leading_belief: belief,
        hypotheses: Vec::new(),
        evidence: Vec::new(),
        probes: Vec::new(),
        cpu_micros: 1,
        wall_micros: 2,
        limitations: if padding == 0 { Vec::new() } else { vec!["x".repeat(padding)] },
    }
}

pub fn due(parts: &mut Parts) -> bool {
    parts.outbound.status_due(Instant::now())
}
