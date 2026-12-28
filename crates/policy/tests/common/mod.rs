#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use sysora_policy::{FixedResolver, Policy, PolicyError, Request, parse_utc};
use sysora_telemetry::Timestamp;
use sysora_tool::{
    Capability, Cost, Descriptor, EvidenceRef, Execution, Grant, ObjectSchema, Origin, Provenance,
    RiskClass, Schema, Scope, Sensitivity, Tool, ToolError, ToolOutput,
};

pub const SAMPLE: &str = include_str!("../data/sample.toml");
pub const NOW: &str = "2026-12-18T10:30:00Z";
pub const SATURDAY_NIGHT: &str = "2026-12-19T03:00:00Z";
pub const FRIDAY_NOON: &str = "2026-12-18T12:30:00Z";

pub fn now() -> Timestamp {
    parse_utc(NOW).unwrap()
}

pub fn at(text: &str) -> Timestamp {
    parse_utc(text).unwrap()
}

pub fn resolver() -> FixedResolver {
    FixedResolver::new()
        .mapping("/var/lib/sysora", "/var/lib/sysora")
        .mapping("/var/log", "/var/log")
        .mapping("/etc/shadow", "/etc/shadow")
        .mapping("/root", "/root")
        .mapping("/sys/fs/cgroup/system.slice", "/sys/fs/cgroup/system.slice")
}

pub fn try_parse(text: &str) -> Result<Policy, PolicyError> {
    Policy::parse(text, now(), &resolver())
}

pub fn parse(text: &str) -> Policy {
    try_parse(text).unwrap()
}

pub fn sample() -> Policy {
    parse(SAMPLE)
}

pub fn wide_grant() -> Grant {
    Grant::new("wide", "tests", Vec::new(), RiskClass::Privileged).unwrap()
}

pub fn request(role: &str, tool: &str, risk: RiskClass, arguments: Value) -> Request {
    Request {
        role: role.to_owned(),
        tool: tool.to_owned(),
        risk,
        reversible: false,
        output_sensitivity: Sensitivity::Aggregate,
        arguments,
        argument_provenance: BTreeMap::new(),
        default_provenance: Provenance::ModelGenerated,
        requirements: Vec::new(),
        grant: wide_grant(),
        at: now(),
        approved: false,
        canonical: BTreeMap::new(),
    }
}

pub fn resolved(mut request: Request, policy: &Policy) -> Request {
    request.resolve_paths(policy.path_arguments(), &resolver());
    request
}

pub fn series(role: &str, name: &str) -> Request {
    request(role, "evidence.series", RiskClass::Read, json!({ "series": name, "seconds": 60 }))
}

pub fn seeds() -> u64 {
    std::env::var("SYSORA_ROBUSTNESS_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(200)
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

pub struct Probe {
    descriptor: Descriptor,
    pub runs: AtomicU32,
}

impl Probe {
    pub fn new(
        name: &str,
        risk: RiskClass,
        sensitivity: Sensitivity,
        reversible: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            descriptor: Descriptor {
                name: name.to_owned(),
                description: "A probe that counts how often it ran.".to_owned(),
                risk,
                cost: Cost::new(1),
                input: Schema::object(
                    ObjectSchema::new()
                        .required("target", Schema::identifier(), "what to touch")
                        .optional("seconds", Schema::integer(Some(1), Some(10_000)), "a window"),
                ),
                output: Schema::object(ObjectSchema::new().required(
                    "done",
                    Schema::Boolean,
                    "whether it ran",
                )),
                output_sensitivity: sensitivity,
                idempotent: !risk.changes_state(),
                reversible,
                capability_kinds: vec!["probe.use".to_owned()],
                max_output_bytes: 256,
                timeout: Duration::from_secs(5),
                origin: Origin::Builtin,
            },
            runs: AtomicU32::new(0),
        })
    }

    pub fn runs(&self) -> u32 {
        self.runs.load(Ordering::SeqCst)
    }
}

impl Tool for Probe {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let target = arguments["target"].as_str().unwrap_or_default();
        Ok(vec![Capability::new("probe.use", Scope::names(&[target]))])
    }

    fn execute(&self, _execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput {
            value: json!({ "done": true }),
            evidence: vec![EvidenceRef::new("probe", "x")],
        })
    }
}
