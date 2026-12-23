#![allow(dead_code, clippy::unwrap_used, clippy::too_many_lines)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sysora_audit::{Actor, AuditConfig, Key, SyncMode, Writer};
use sysora_cognition::{
    CASE_SCHEMA, CaseFile, CaseScope, Evidence, Fact, Hypothesis, Mechanism, ProbeLog, StopReason,
    TABLE_VERSION, ThreadCpu,
};
use sysora_harness::SessionStore;
use sysora_policy::{Engine, FsResolver, Policy, parse_utc};
use sysora_probes::{CostClass, ProbeState};
use sysora_provider::{
    Budget, CallOptions, Cleared, DataClass, DeclaredCapabilities, EndpointSpec, ErrorKind,
    FinishReason, Gateway, Health, Limits, Message, ModelCapabilities, Part, Provider,
    ProviderError, Request, Response, RoleSpec, Sensitivity, ToolCall, Usage,
};
use sysora_reasoner::{
    CgroupSnapshot, Environment, GatewayModel, HostSnapshot, ModelHandle, Reasoner, Report, Role,
    discover, new_stats, redactor,
};
use sysora_redact::PrivacySettings;
use sysora_telemetry::Timestamp;
use sysora_tool::{CancelToken, Clock, ManualClock};

pub type Behaviour =
    Box<dyn Fn(&Request, usize, &CallOptions) -> Result<Response, ProviderError> + Send + Sync>;

pub struct Scripted {
    behaviour: Behaviour,
    capabilities: ModelCapabilities,
    pub seen: Mutex<Vec<Request>>,
}

impl std::fmt::Debug for Scripted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Scripted").finish_non_exhaustive()
    }
}

impl Scripted {
    pub fn new(
        declared: DeclaredCapabilities,
        behaviour: impl Fn(&Request, usize, &CallOptions) -> Result<Response, ProviderError>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            behaviour: Box::new(behaviour),
            capabilities: ModelCapabilities::from_declared(declared),
            seen: Mutex::new(Vec::new()),
        })
    }

    pub fn requests(&self) -> Vec<Request> {
        self.seen.lock().unwrap().clone()
    }

    pub fn everything_sent(&self) -> String {
        serde_json::to_string(&self.requests()).unwrap()
    }
}

impl Provider for Scripted {
    fn kind(&self) -> &'static str {
        "scripted"
    }

    fn health(&self, _: &str, _: &CallOptions) -> Result<Health, ProviderError> {
        Ok(Health { latency_millis: 1, model_available: Some(true) })
    }

    fn discover(&self, _: &str, _: &CallOptions) -> Result<ModelCapabilities, ProviderError> {
        Ok(ModelCapabilities::default())
    }

    fn complete(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
    ) -> Result<Response, ProviderError> {
        let index = {
            let mut seen = self.seen.lock().unwrap();
            seen.push(call.request().clone());
            seen.len() - 1
        };
        (self.behaviour)(call.request(), index, options)
    }
}

pub fn tools() -> DeclaredCapabilities {
    DeclaredCapabilities {
        context_window: Some(32_768),
        max_output_tokens: Some(4_096),
        tool_calling: Some(true),
        structured_output: Some(true),
        ..DeclaredCapabilities::default()
    }
}

pub fn json_only() -> DeclaredCapabilities {
    DeclaredCapabilities { tool_calling: Some(false), ..tools() }
}

pub fn prompt_only() -> DeclaredCapabilities {
    DeclaredCapabilities { tool_calling: Some(false), structured_output: Some(false), ..tools() }
}

pub fn text(body: &str) -> Response {
    Response {
        message: Message::new(
            sysora_provider::Role::Assistant,
            vec![Part::Text { text: body.to_owned(), label: Sensitivity::Identifying }],
        ),
        finish: FinishReason::Stop,
        usage: Usage { input_tokens: Some(400), output_tokens: Some(120) },
        model: Some("script-1".to_owned()),
    }
}

pub fn call(index: usize, name: &str, arguments: &Value) -> Response {
    Response {
        message: Message::new(
            sysora_provider::Role::Assistant,
            vec![Part::ToolCall(ToolCall {
                id: format!("t{index}"),
                name: name.to_owned(),
                arguments: arguments.clone(),
                label: Sensitivity::Identifying,
            })],
        ),
        finish: FinishReason::ToolCalls,
        usage: Usage { input_tokens: Some(400), output_tokens: Some(60) },
        model: Some("script-1".to_owned()),
    }
}

pub fn finish(index: usize, proposal: &Value) -> Response {
    call(index, "finish", &json!({ "answer": proposal.to_string() }))
}

pub fn unreachable() -> ProviderError {
    ProviderError::new(ErrorKind::Unreachable, "connection refused")
}

pub fn now() -> Timestamp {
    parse_utc("2026-12-18T10:30:00Z").unwrap()
}

pub fn gateway(
    provider: &Arc<Scripted>,
    class: DataClass,
    declared: DeclaredCapabilities,
    limits: Limits,
    ceiling: Option<Sensitivity>,
) -> Arc<Gateway> {
    let gateway = Gateway::builder()
        .endpoint(EndpointSpec {
            name: "scripted".to_owned(),
            provider: Arc::clone(provider) as Arc<dyn Provider>,
            model: "script-1".to_owned(),
            class,
            ceiling,
            limits,
            declared,
        })
        .role(RoleSpec {
            name: "reasoner".to_owned(),
            provider: "scripted".to_owned(),
            model: None,
            budget: Budget::default(),
            fallbacks: Vec::new(),
        })
        .build()
        .unwrap();
    Arc::new(gateway)
}

pub fn quick_limits() -> Limits {
    Limits { timeout: Duration::from_secs(2), ..Limits::default() }
}

pub struct Rig {
    pub dir: tempfile::TempDir,
    pub key: Key,
    pub clock: Arc<ManualClock>,
}

impl Rig {
    pub fn new() -> (Self, Writer) {
        let dir = tempfile::tempdir().unwrap();
        let config = AuditConfig { sync: SyncMode::Never, ..AuditConfig::default() };
        let (writer, key) =
            Writer::initialize(&dir.path().join("audit"), &config, now(), &Actor::system("test"))
                .unwrap();
        let clock = Arc::new(ManualClock::new(now().as_unix_millis()));
        (Self { dir, key, clock }, writer)
    }

    pub fn audit_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("audit")
    }

    pub fn sessions_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("sessions")
    }

    pub fn chain_verifies(&self) -> bool {
        let report = sysora_audit::verify(
            &self.audit_dir(),
            &self.key,
            &sysora_audit::VerifyOptions::default(),
        )
        .unwrap();
        report.outcome == sysora_audit::Outcome::Verified
    }
}

pub struct Scenario {
    pub role: Role,
    pub declared: DeclaredCapabilities,
    pub class: DataClass,
    pub ceiling: Option<Sensitivity>,
    pub limits: Limits,
    pub policy: Option<String>,
    pub snapshot: HostSnapshot,
    pub case: CaseFile,
}

impl Scenario {
    pub fn new() -> Self {
        Self {
            role: Role::reasoner(),
            declared: tools(),
            class: DataClass::Local,
            ceiling: None,
            limits: quick_limits(),
            policy: None,
            snapshot: near_limit(),
            case: sample_case(),
        }
    }
}

pub struct Outcome {
    pub report: Report,
    pub provider: Arc<Scripted>,
    pub rig: Rig,
}

pub struct Built {
    pub reasoner: Reasoner,
    pub provider: Arc<Scripted>,
    pub rig: Rig,
    pub host: sysora_reasoner::Materialized,
    pub case: CaseFile,
}

pub fn build(
    scenario: Scenario,
    behaviour: impl Fn(&Request, usize, &CallOptions) -> Result<Response, ProviderError>
    + Send
    + Sync
    + 'static,
) -> Built {
    let (rig, writer) = Rig::new();
    let provider = Scripted::new(scenario.declared, behaviour);
    let gateway =
        gateway(&provider, scenario.class, scenario.declared, scenario.limits, scenario.ceiling);
    let probe = discover(&gateway, "reasoner", &sysora_provider::Cancel::new()).unwrap();
    let stats = new_stats();
    let model = GatewayModel::new(
        Arc::clone(&gateway),
        "reasoner",
        &scenario.role.instructions,
        Sensitivity::Identifying,
        probe.mode,
        Arc::clone(&stats),
    );
    let engine = match &scenario.policy {
        Some(text) => {
            let resolver = Arc::new(FsResolver);
            let policy = Policy::parse(text, now(), resolver.as_ref()).unwrap();
            Arc::new(Engine::fixed(policy, resolver))
        }
        None => sysora_reasoner::default_engine(&scenario.role, now()).unwrap(),
    };
    let environment = Environment {
        engine,
        audit: writer,
        store: SessionStore::new(rig.sessions_dir()).without_sync(),
        clock: Arc::clone(&rig.clock) as Arc<dyn Clock>,
        redactor: redactor(&PrivacySettings::default()).unwrap(),
    };
    let handle = ModelHandle {
        model: Arc::new(model),
        stats,
        mode: Some(probe.mode),
        discovery: Some(probe),
    };
    let reasoner = Reasoner::new(scenario.role, environment, handle).unwrap();
    let host = scenario.snapshot.materialize().unwrap();
    Built { reasoner, provider, rig, host, case: scenario.case }
}

pub fn run(
    scenario: Scenario,
    behaviour: impl Fn(&Request, usize, &CallOptions) -> Result<Response, ProviderError>
    + Send
    + Sync
    + 'static,
) -> Outcome {
    run_with_cancel(scenario, behaviour, &CancelToken::new())
}

pub fn run_with_cancel(
    scenario: Scenario,
    behaviour: impl Fn(&Request, usize, &CallOptions) -> Result<Response, ProviderError>
    + Send
    + Sync
    + 'static,
    cancel: &CancelToken,
) -> Outcome {
    let built = build(scenario, behaviour);
    let report =
        built.reasoner.run(&built.case, built.host.runner(), Box::new(ThreadCpu), cancel).unwrap();
    Outcome { report, provider: built.provider, rig: built.rig }
}

pub fn near_limit() -> HostSnapshot {
    HostSnapshot {
        cgroup_path: Some("system.slice/app.service".to_owned()),
        cgroup: CgroupSnapshot {
            memory_current: Some(960),
            memory_max: Some(1_000),
            memory_max_events: Some(7),
            oom_kills: Some(0),
            memory_pressure: Some(31.0),
            ..CgroupSnapshot::default()
        },
        memory_total_kib: Some(1_000_000),
        memory_available_kib: Some(600_000),
        used_basis_points: Some(4_000),
        inodes_used_basis_points: Some(1_000),
        ..HostSnapshot::default()
    }
}

pub fn quiet_cgroup() -> HostSnapshot {
    let mut snapshot = near_limit();
    snapshot.cgroup.memory_max_events = Some(0);
    snapshot.cgroup.oom_kills = Some(0);
    snapshot.cgroup.memory_pressure = Some(1.0);
    snapshot
}

pub fn sample_case() -> CaseFile {
    CaseFile {
        schema: CASE_SCHEMA,
        id: "incident-1".to_owned(),
        opened_at: Timestamp::from_unix_millis(5),
        trigger: "container".to_owned(),
        policy: "information_gain_per_cost".to_owned(),
        table_version: TABLE_VERSION,
        stop: Some(StopReason::Exhausted),
        leading: Mechanism::MemoryCgroupLimit,
        leading_belief: 0.62,
        hypotheses: vec![Hypothesis {
            mechanism: Mechanism::MemoryCgroupLimit,
            belief: 0.62,
            supporting: vec![Fact::CgroupMemoryNearLimit],
            contradicting: vec![Fact::HostMemoryLow],
            falsifying: vec![Fact::CgroupMemoryEvents],
        }],
        evidence: vec![
            Evidence {
                probe: "cgroup_stats".to_owned(),
                fact: Fact::CgroupMemoryNearLimit,
                holds: true,
            },
            Evidence { probe: "host_memory".to_owned(), fact: Fact::HostMemoryLow, holds: false },
        ],
        probes: vec![ProbeLog {
            probe: "cgroup_stats".to_owned(),
            state: ProbeState::Observed,
            cost: CostClass::C1,
            elapsed_micros: 90,
            output_bytes: 410,
            sources: Vec::new(),
        }],
        cpu_micros: 1_200,
        wall_micros: 4_000,
        limitations: vec!["hypothesis likelihoods are hand-set".to_owned()],
        scope: CaseScope {
            cgroup: Some("system.slice/app.service".to_owned()),
            mounts: vec!["/data".to_owned()],
            process: None,
        },
    }
}

pub fn good_proposal() -> Value {
    json!({
        "schema": 1,
        "summary": "The control group sits at its memory limit and has hit it.",
        "confidence": "high",
        "hypotheses": [{
            "mechanism": "memory_cgroup_limit",
            "belief": 0.7,
            "explanation": "memory use is at the limit of the group",
            "supporting": ["fact:cgroup_memory_near_limit"],
            "contradicting": [],
            "falsifiers": [{"probe": "cgroup_stats", "target": "cgroup", "fact": "cgroup_memory_events"}]
        }],
        "quotes": [{"evidence": "case:summary", "name": "leading_belief", "value": 0.62}],
        "unknowns": ["what grew the memory"],
        "not_examined": []
    })
}

pub fn temp_path(dir: &Path, name: &str) -> std::path::PathBuf {
    dir.join(name)
}
