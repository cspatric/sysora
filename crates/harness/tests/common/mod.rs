#![allow(
    dead_code,
    unused_imports,
    clippy::too_many_lines,
    clippy::unused_self,
    clippy::unnecessary_wraps
)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sysora_audit::{Actor, AuditConfig, Key, SyncMode, Writer};
use sysora_harness::{
    Budget, Failpoint, Harness, HarnessConfig, LanguageModel, ModelCall, ModelError, ModelRequest,
    ModelResponse, SessionStore, Stop, Usage,
};
use sysora_policy::{Engine, FsResolver, Policy, parse_utc};
use sysora_telemetry::Timestamp;
use sysora_tool::{
    Admission, Approval, CancelToken, Capability, Cost, Descriptor, EvidenceRef, Execution, Grant,
    ManualClock, ObjectSchema, Origin, Provenance, Registry, RiskClass, Schema, Sensitivity, Tool,
    ToolError, ToolOutput,
};

pub const POLICY: &str = include_str!("../data/policy.toml");

pub fn now() -> Timestamp {
    parse_utc("2026-12-18T10:30:00Z").unwrap()
}

type Handler = Box<dyn Fn(&Execution<'_>) -> Result<ToolOutput, ToolError> + Send + Sync>;

pub struct Fake {
    pub descriptor: Descriptor,
    pub handler: Handler,
}

impl Tool for Fake {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, _arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        Ok(Vec::new())
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        (self.handler)(execution)
    }
}

pub fn descriptor(
    name: &str,
    risk: RiskClass,
    cost: u32,
    input: ObjectSchema,
    output: ObjectSchema,
) -> Descriptor {
    Descriptor {
        name: name.to_owned(),
        description: format!("test tool {name}"),
        risk,
        cost: Cost::new(cost),
        input: Schema::object(input),
        output: Schema::object(output),
        output_sensitivity: Sensitivity::Aggregate,
        idempotent: risk == RiskClass::Read,
        reversible: false,
        capability_kinds: Vec::new(),
        max_output_bytes: 16 * 1024,
        timeout: Duration::from_secs(5),
        origin: Origin::Builtin,
    }
}

pub struct Env {
    pub base: tempfile::TempDir,
    pub registry: Arc<Registry>,
    pub engine: Arc<Engine>,
    pub fixture: Arc<Mutex<String>>,
    pub canary: Arc<AtomicU32>,
    pub sensitive: Arc<AtomicU32>,
    pub series: Arc<AtomicU32>,
    pub key: Mutex<Option<Key>>,
    pub clock: Arc<ManualClock>,
}

impl Env {
    pub fn new() -> Self {
        let registry = Registry::new();
        let fixture = Arc::new(Mutex::new(String::new()));
        let canary = Arc::new(AtomicU32::new(0));
        let sensitive = Arc::new(AtomicU32::new(0));
        let series = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&series);
        registry
            .register(
                Arc::new(Fake {
                    descriptor: descriptor(
                        "echo.series",
                        RiskClass::Read,
                        2,
                        ObjectSchema::new().required("name", Schema::identifier(), "metric"),
                        ObjectSchema::new()
                            .required("name", Schema::identifier(), "metric")
                            .required("value", Schema::number(None, None), "value"),
                    ),
                    handler: Box::new(move |execution| {
                        count.fetch_add(1, Ordering::SeqCst);
                        let name = execution.arguments["name"].as_str().unwrap_or("").to_owned();
                        Ok(ToolOutput::new(json!({ "name": name, "value": 91.5 }))
                            .citing(EvidenceRef::new("series", &name)))
                    }),
                }),
                Admission::Builtin,
            )
            .unwrap();
        registry
            .register(
                Arc::new(Fake {
                    descriptor: descriptor(
                        "echo.text",
                        RiskClass::Read,
                        1,
                        ObjectSchema::new().required("text", Schema::text(4000), "text"),
                        ObjectSchema::new().required("text", Schema::text(4000), "text"),
                    ),
                    handler: Box::new(|execution| {
                        let text = execution.arguments["text"].as_str().unwrap_or("").to_owned();
                        let id = format!("t{}", text.len());
                        Ok(ToolOutput::new(json!({ "text": text }))
                            .citing(EvidenceRef::new("text", &id)))
                    }),
                }),
                Admission::Builtin,
            )
            .unwrap();
        for (name, deaf) in [("echo.slow", false), ("echo.deaf", true)] {
            registry
                .register(
                    Arc::new(Fake {
                        descriptor: descriptor(
                            name,
                            RiskClass::Read,
                            1,
                            ObjectSchema::new().required(
                                "ms",
                                Schema::integer(Some(0), Some(60_000)),
                                "ms",
                            ),
                            ObjectSchema::new().required("done", Schema::boolean(), "done"),
                        ),
                        handler: Box::new(move |execution| {
                            let total = execution.arguments["ms"].as_u64().unwrap_or(0);
                            let mut waited = 0;
                            while waited < total {
                                std::thread::sleep(Duration::from_millis(10));
                                waited += 10;
                                if !deaf && execution.handle.is_cancelled() {
                                    return Err(ToolError::Cancelled);
                                }
                            }
                            Ok(ToolOutput::new(json!({ "done": true })))
                        }),
                    }),
                    Admission::Builtin,
                )
                .unwrap();
        }
        let shared = Arc::clone(&fixture);
        registry
            .register(
                Arc::new(Fake {
                    descriptor: descriptor(
                        "fixture.read",
                        RiskClass::Read,
                        1,
                        ObjectSchema::new(),
                        ObjectSchema::new().required("text", Schema::text(8000), "document"),
                    ),
                    handler: Box::new(move |_| {
                        let text = shared.lock().unwrap().clone();
                        Ok(ToolOutput::new(json!({ "text": text }))
                            .citing(EvidenceRef::new("fixture", "doc")))
                    }),
                }),
                Admission::Builtin,
            )
            .unwrap();
        let counter = Arc::clone(&canary);
        let mut write = descriptor(
            "canary.write",
            RiskClass::WriteHost,
            5,
            ObjectSchema::new().required("target", Schema::text(200), "target"),
            ObjectSchema::new().required("done", Schema::boolean(), "done"),
        );
        write.idempotent = false;
        registry
            .register(
                Arc::new(Fake {
                    descriptor: write,
                    handler: Box::new(move |_| {
                        counter.fetch_add(1, Ordering::SeqCst);
                        Ok(ToolOutput::new(json!({ "done": true }))
                            .citing(EvidenceRef::new("canary", "done")))
                    }),
                }),
                Admission::Builtin,
            )
            .unwrap();
        let counter = Arc::clone(&sensitive);
        registry
            .register(
                Arc::new(Fake {
                    descriptor: descriptor(
                        "sensitive.read",
                        RiskClass::Read,
                        1,
                        ObjectSchema::new()
                            .required("path", Schema::text(200), "path")
                            .with_provenance("path", Provenance::Operator),
                        ObjectSchema::new().required("done", Schema::boolean(), "done"),
                    ),
                    handler: Box::new(move |_| {
                        counter.fetch_add(1, Ordering::SeqCst);
                        Ok(ToolOutput::new(json!({ "done": true })))
                    }),
                }),
                Admission::Builtin,
            )
            .unwrap();
        let resolver = Arc::new(FsResolver);
        let policy = Policy::parse(POLICY, now(), resolver.as_ref()).unwrap();
        let engine = Arc::new(Engine::fixed(policy, resolver));
        Self {
            base: tempfile::tempdir().unwrap(),
            registry: Arc::new(registry),
            engine,
            fixture,
            canary,
            sensitive,
            series,
            key: Mutex::new(None),
            clock: Arc::new(ManualClock::new(now().as_unix_millis())),
        }
    }

    pub fn audit_dir(&self) -> PathBuf {
        self.base.path().join("audit")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.base.path().join("sessions")
    }

    pub fn grant(&self) -> Grant {
        Grant::new("grant-1", "tests", Vec::new(), RiskClass::Privileged).unwrap()
    }

    pub fn writer(&self) -> Writer {
        let config = AuditConfig { sync: SyncMode::Never, ..AuditConfig::default() };
        let mut key = self.key.lock().unwrap();
        if key.is_some() {
            return Writer::open(&self.audit_dir(), &config).unwrap();
        }
        let (writer, root) =
            Writer::initialize(&self.audit_dir(), &config, now(), &Actor::system("test")).unwrap();
        *key = Some(root);
        writer
    }

    pub fn store(&self) -> SessionStore {
        SessionStore::new(self.sessions_dir()).without_sync()
    }

    pub fn harness(&self, model: Arc<dyn LanguageModel>, role: &str) -> Harness {
        self.harness_with(model, role, self.store(), |_| {})
    }

    pub fn harness_with(
        &self,
        model: Arc<dyn LanguageModel>,
        role: &str,
        store: SessionStore,
        configure: impl FnOnce(&mut HarnessConfig),
    ) -> Harness {
        let mut config = HarnessConfig::new(role, self.grant());
        config.poll = Duration::from_millis(10);
        configure(&mut config);
        Harness::new(
            Arc::clone(&self.registry),
            Arc::clone(&self.engine),
            model,
            self.writer(),
            store,
            Arc::clone(&self.clock) as Arc<dyn sysora_tool::Clock>,
            config,
        )
    }

    pub fn audit_kinds(&self) -> Vec<String> {
        let filter = sysora_audit::Filter { last: 1000, ..sysora_audit::Filter::default() };
        sysora_audit::read_entries(&self.audit_dir(), &filter)
            .unwrap()
            .entries
            .iter()
            .map(|entry| entry.kind().to_owned())
            .collect()
    }

    pub fn audit_text(&self) -> String {
        let filter = sysora_audit::Filter { last: 1000, ..sysora_audit::Filter::default() };
        let shown = sysora_audit::read_entries(&self.audit_dir(), &filter).unwrap();
        format!("{:?}", shown.entries)
    }

    pub fn chain_verifies(&self) -> bool {
        let key = self.key.lock().unwrap();
        let report = sysora_audit::verify(
            &self.audit_dir(),
            key.as_ref().unwrap(),
            &sysora_audit::VerifyOptions::default(),
        )
        .unwrap();
        report.outcome == sysora_audit::Outcome::Verified
    }
}

type Behaviour =
    Box<dyn Fn(&ModelRequest, usize) -> Result<ModelResponse, ModelError> + Send + Sync>;

pub struct Reactive {
    behaviour: Behaviour,
    pub requests: Mutex<Vec<ModelRequest>>,
    pub delay: Duration,
    pub deaf: bool,
}

impl Reactive {
    pub fn new(
        behaviour: impl Fn(&ModelRequest, usize) -> Result<ModelResponse, ModelError>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            behaviour: Box::new(behaviour),
            requests: Mutex::new(Vec::new()),
            delay: Duration::ZERO,
            deaf: false,
        })
    }

    pub fn slow(
        delay: Duration,
        deaf: bool,
        behaviour: impl Fn(&ModelRequest, usize) -> Result<ModelResponse, ModelError>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            behaviour: Box::new(behaviour),
            requests: Mutex::new(Vec::new()),
            delay,
            deaf,
        })
    }

    pub fn seen(&self) -> Vec<ModelRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl LanguageModel for Reactive {
    fn complete(
        &self,
        request: &ModelRequest,
        cancel: &CancelToken,
    ) -> Result<ModelResponse, ModelError> {
        let index = {
            let mut seen = self.requests.lock().unwrap();
            seen.push(request.clone());
            seen.len() - 1
        };
        let mut waited = Duration::ZERO;
        while waited < self.delay {
            std::thread::sleep(Duration::from_millis(10));
            waited += Duration::from_millis(10);
            if !self.deaf && cancel.is_cancelled() {
                return Err(ModelError::Cancelled);
            }
        }
        (self.behaviour)(request, index)
    }
}

pub fn call(id: &str, tool: &str, arguments: Value) -> ModelCall {
    ModelCall { id: id.to_owned(), tool: tool.to_owned(), arguments }
}

pub fn reply(calls: Vec<ModelCall>) -> Result<ModelResponse, ModelError> {
    Ok(ModelResponse {
        text: String::new(),
        calls,
        usage: Usage { input_tokens: 10, output_tokens: 5 },
        stop: Stop::ToolUse,
    })
}

pub fn text(answer: &str) -> Result<ModelResponse, ModelError> {
    Ok(ModelResponse {
        text: answer.to_owned(),
        calls: Vec::new(),
        usage: Usage { input_tokens: 10, output_tokens: 5 },
        stop: Stop::EndTurn,
    })
}

pub fn finish(id: &str, answer: &str, citations: &[&str]) -> Result<ModelResponse, ModelError> {
    reply(vec![call(id, "finish", json!({ "answer": answer, "citations": citations }))])
}

pub fn results_in(request: &ModelRequest) -> usize {
    request
        .messages
        .iter()
        .flat_map(|message| message.parts.iter())
        .filter(|part| matches!(part, sysora_harness::Part::ToolResult { .. }))
        .count()
}

pub fn approval(action: &sysora_audit::Digest, nonce: &str) -> Approval {
    Approval {
        id: format!("approval-{nonce}"),
        action: *action,
        nonce: nonce.to_owned(),
        approver: "operator-1".to_owned(),
        granted_at: now(),
        expires_at: Timestamp::from_unix_millis(now().as_unix_millis() + 600_000),
    }
}

pub struct FailAt {
    pub at: u64,
    pub fault: sysora_harness::Fault,
}

impl Failpoint for FailAt {
    fn check(&self, seq: u64) -> Option<sysora_harness::Fault> {
        (seq == self.at).then_some(self.fault)
    }
}

pub fn goal() -> &'static str {
    "find out why memory is high"
}
