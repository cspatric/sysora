use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, PoisonError, RwLock};

use serde_json::{Value, json};
use sysora_audit::Digest;
use sysora_telemetry::Timestamp;
use thiserror::Error;

use crate::call::Call;
use crate::cancel::CancelToken;
use crate::canonical::{action_digest, canonical_json};
use crate::clock::Clock;
use crate::grant::{Capability, Grant};
use crate::risk::{Cost, Provenance, RiskClass, Sensitivity};
use crate::schema::{Schema, SchemaError, check_identifier};
use crate::tool::{
    Descriptor, DescriptorError, Execution, Handle, MAX_EVIDENCE_REFS, Origin, Tool, ToolError,
    ToolOutput,
};

pub const MAX_ARGUMENT_BYTES: usize = 16 * 1024;
pub const MAX_TOOLS: usize = 256;
pub const MAX_SEARCH_RESULTS: usize = 20;
pub const MAX_EVIDENCE_ID_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Builtin,
    External { classified: Option<RiskClass> },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RegistryError {
    #[error(transparent)]
    Descriptor(#[from] DescriptorError),
    #[error("a tool named `{0}` is already registered")]
    Duplicate(String),
    #[error("the registry holds at most {MAX_TOOLS} tools")]
    Full,
    #[error("a built-in tool declares the origin builtin and an external tool the origin external")]
    Origin,
}

#[derive(Debug, Error, PartialEq)]
pub enum Refusal {
    #[error("no tool is named `{0}`")]
    UnknownTool(String),
    #[error("the grant expired")]
    GrantExpired,
    #[error("the tool is classified {risk} but the grant stops at {ceiling}")]
    AboveCeiling { risk: RiskClass, ceiling: RiskClass },
    #[error("the arguments are larger than {MAX_ARGUMENT_BYTES} bytes")]
    ArgumentsTooLarge,
    #[error("the arguments do not match the schema: {0}")]
    Schema(SchemaError),
    #[error("the argument `{argument}` derives from {have} content and the tool needs {need}")]
    Provenance { argument: String, have: Provenance, need: Provenance },
    #[error("the tool cannot say what it needs for this call: {0}")]
    Requirements(ToolError),
    #[error("the grant does not cover the capability `{0}`")]
    NotGranted(String),
    #[error("the definition of the tool changed since it was registered")]
    DescriptorChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolFacts {
    pub risk: RiskClass,
    pub sensitivity: Sensitivity,
    pub reversible: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSummary {
    pub name: String,
    pub description: String,
    pub risk: RiskClass,
    pub cost: Cost,
    pub origin: Origin,
    pub idempotent: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

struct Entry {
    tool: Arc<dyn Tool>,
    snapshot: Descriptor,
    digest: Digest,
    risk: RiskClass,
}

#[derive(Default)]
pub struct Registry {
    entries: RwLock<BTreeMap<String, Entry>>,
}

impl fmt::Debug for Registry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Registry").field("tools", &self.names()).finish()
    }
}

#[derive(Clone)]
pub struct Prepared {
    pub call_id: String,
    pub tool: String,
    pub role: String,
    pub arguments: Value,
    pub risk: RiskClass,
    pub cost: Cost,
    pub idempotent: bool,
    pub reversible: bool,
    pub output_sensitivity: Sensitivity,
    pub origin: Origin,
    pub requirements: Vec<Capability>,
    pub weakest: Provenance,
    pub argument_provenance: BTreeMap<String, Provenance>,
    pub action: Digest,
    pub grant: Grant,
    pub timeout: std::time::Duration,
    digest: Digest,
    implementation: Arc<dyn Tool>,
}

impl fmt::Debug for Prepared {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Prepared")
            .field("call_id", &self.call_id)
            .field("tool", &self.tool)
            .field("risk", &self.risk)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<String, Entry>> {
        self.entries.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, BTreeMap<String, Entry>> {
        self.entries.write().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn register(&self, tool: Arc<dyn Tool>, admission: Admission) -> Result<(), RegistryError> {
        let snapshot = tool.descriptor().clone();
        snapshot.check()?;
        let risk = match admission {
            Admission::Builtin => {
                if snapshot.origin != Origin::Builtin {
                    return Err(RegistryError::Origin);
                }
                snapshot.risk
            }
            Admission::External { classified } => {
                if snapshot.origin != Origin::External {
                    return Err(RegistryError::Origin);
                }
                classified.unwrap_or(RiskClass::Privileged)
            }
        };
        let mut entries = self.write();
        if entries.contains_key(&snapshot.name) {
            return Err(RegistryError::Duplicate(snapshot.name));
        }
        if entries.len() >= MAX_TOOLS {
            return Err(RegistryError::Full);
        }
        let digest = snapshot.digest();
        entries.insert(snapshot.name.clone(), Entry { tool, snapshot, digest, risk });
        Ok(())
    }

    pub fn unregister(&self, name: &str) -> bool {
        self.write().remove(name).is_some()
    }

    pub fn len(&self) -> usize {
        self.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    pub fn names(&self) -> Vec<String> {
        self.read().keys().cloned().collect()
    }

    pub fn catalog_digest(&self) -> Digest {
        let entries = self.read();
        let listing: Vec<Value> = entries
            .iter()
            .map(|(name, entry)| json!({ "name": name, "digest": entry.digest.to_hex(), "risk": entry.risk.name() }))
            .collect();
        Digest::of(canonical_json(&Value::Array(listing)).as_bytes())
    }

    fn visible(entry: &Entry, grant: &Grant) -> bool {
        grant.allows_risk(entry.risk)
            && entry
                .snapshot
                .capability_kinds
                .iter()
                .all(|kind| grant.capabilities.iter().any(|held| held.kind == *kind))
    }

    fn summary(entry: &Entry) -> ToolSummary {
        ToolSummary {
            name: entry.snapshot.name.clone(),
            description: entry.snapshot.description.clone(),
            risk: entry.risk,
            cost: entry.snapshot.cost,
            origin: entry.snapshot.origin,
            idempotent: entry.snapshot.idempotent,
            input_schema: entry.snapshot.input.to_json_schema(),
            output_schema: entry.snapshot.output.to_json_schema(),
        }
    }

    pub fn facts(&self, name: &str) -> Option<ToolFacts> {
        self.read().get(name).map(|entry| ToolFacts {
            risk: entry.risk,
            sensitivity: entry.snapshot.output_sensitivity,
            reversible: entry.snapshot.reversible,
        })
    }

    pub fn output_schema(&self, name: &str) -> Option<Schema> {
        self.read().get(name).map(|entry| entry.snapshot.output.clone())
    }

    pub fn describe(&self, grant: &Grant, now: Timestamp) -> Vec<ToolSummary> {
        if grant.is_expired(now) {
            return Vec::new();
        }
        self.read()
            .values()
            .filter(|entry| Self::visible(entry, grant))
            .map(Self::summary)
            .collect()
    }

    pub fn search(
        &self,
        grant: &Grant,
        now: Timestamp,
        query: &str,
        limit: usize,
    ) -> Vec<ToolSummary> {
        let needle = query.trim().to_ascii_lowercase();
        let mut found: Vec<(bool, ToolSummary)> = self
            .describe(grant, now)
            .into_iter()
            .filter_map(|summary| {
                let in_name = summary.name.to_ascii_lowercase().contains(&needle);
                let in_description = summary.description.to_ascii_lowercase().contains(&needle);
                (needle.is_empty() || in_name || in_description).then_some((in_name, summary))
            })
            .collect();
        found.sort_by(|left, right| {
            right.0.cmp(&left.0).then_with(|| left.1.name.cmp(&right.1.name))
        });
        found.into_iter().map(|(_, summary)| summary).take(limit.min(MAX_SEARCH_RESULTS)).collect()
    }

    pub fn prepare(&self, call: &Call, now: Timestamp) -> Result<Prepared, Refusal> {
        let entries = self.read();
        let entry = entries
            .get(&call.tool)
            .ok_or_else(|| Refusal::UnknownTool(call.tool.chars().take(64).collect()))?;
        if call.grant.is_expired(now) {
            return Err(Refusal::GrantExpired);
        }
        if !call.grant.allows_risk(entry.risk) {
            return Err(Refusal::AboveCeiling { risk: entry.risk, ceiling: call.grant.ceiling });
        }
        if entry.tool.descriptor().digest() != entry.digest {
            return Err(Refusal::DescriptorChanged);
        }
        let size = serde_json::to_vec(&call.arguments).map_or(usize::MAX, |bytes| bytes.len());
        if size > MAX_ARGUMENT_BYTES {
            return Err(Refusal::ArgumentsTooLarge);
        }
        entry.snapshot.input.validate(&call.arguments).map_err(Refusal::Schema)?;
        let mut argument_provenance = BTreeMap::new();
        if let Schema::Object(object) = &entry.snapshot.input {
            for name in call.argument_names() {
                let have = call.provenance_of(&name);
                if let Some(property) = object.property(&name)
                    && have < property.provenance
                {
                    return Err(Refusal::Provenance {
                        argument: name,
                        have,
                        need: property.provenance,
                    });
                }
                argument_provenance.insert(name, have);
            }
        }
        let requirements =
            entry.tool.requirements(&call.arguments).map_err(Refusal::Requirements)?;
        if let Some(missing) = call.grant.first_uncovered(&requirements) {
            return Err(Refusal::NotGranted(missing.kind.clone()));
        }
        Ok(Prepared {
            call_id: call.id.clone(),
            tool: call.tool.clone(),
            role: call.role.clone(),
            arguments: call.arguments.clone(),
            risk: entry.risk,
            cost: entry.snapshot.cost,
            idempotent: entry.snapshot.idempotent,
            reversible: entry.snapshot.reversible,
            output_sensitivity: entry.snapshot.output_sensitivity,
            origin: entry.snapshot.origin,
            requirements,
            weakest: call.weakest_provenance(),
            argument_provenance,
            action: action_digest("tool", &call.tool, &call.arguments, Some(&entry.digest)),
            grant: call.grant.clone(),
            timeout: entry.snapshot.timeout,
            digest: entry.digest,
            implementation: Arc::clone(&entry.tool),
        })
    }

    pub fn execute(
        &self,
        prepared: &Prepared,
        cancel: &CancelToken,
        clock: &dyn Clock,
    ) -> Result<ToolOutput, ToolError> {
        let snapshot = {
            let entries = self.read();
            let entry = entries
                .get(&prepared.tool)
                .ok_or_else(|| ToolError::Denied("the tool is no longer registered".to_owned()))?;
            if entry.digest != prepared.digest {
                return Err(ToolError::Denied(
                    "the tool was replaced after the call was prepared".to_owned(),
                ));
            }
            entry.snapshot.clone()
        };
        let now = clock.now();
        if prepared.grant.is_expired(now) {
            return Err(ToolError::Denied("the grant expired before the tool ran".to_owned()));
        }
        if !prepared.grant.allows_risk(prepared.risk) {
            return Err(ToolError::Denied("the grant does not allow this risk class".to_owned()));
        }
        if let Some(missing) = prepared.grant.first_uncovered(&prepared.requirements) {
            return Err(ToolError::Denied(format!("the grant does not cover `{}`", missing.kind)));
        }
        if cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let handle =
            Handle::granting(&prepared.call_id, prepared.requirements.clone(), cancel.clone());
        let execution = Execution {
            call: &prepared.call_id,
            arguments: &prepared.arguments,
            handle: &handle,
            clock,
        };
        let outcome =
            catch_unwind(AssertUnwindSafe(|| prepared.implementation.execute(&execution)))
                .unwrap_or_else(|_| Err(ToolError::Failed("the tool panicked".to_owned())));
        let output = outcome?;
        validate_output(&snapshot, &output)?;
        Ok(output)
    }
}

fn validate_output(descriptor: &Descriptor, output: &ToolOutput) -> Result<(), ToolError> {
    let size = serde_json::to_vec(&output.value).map_or(usize::MAX, |bytes| bytes.len());
    if size > descriptor.max_output_bytes {
        return Err(ToolError::OutputRejected(format!(
            "{size} bytes exceed the limit of {}",
            descriptor.max_output_bytes
        )));
    }
    descriptor
        .output
        .validate(&output.value)
        .map_err(|error| ToolError::OutputRejected(error.to_string()))?;
    if output.evidence.len() > MAX_EVIDENCE_REFS {
        return Err(ToolError::OutputRejected(format!(
            "more than {MAX_EVIDENCE_REFS} evidence references"
        )));
    }
    for reference in &output.evidence {
        if check_identifier(&reference.kind).is_err()
            || reference.id.is_empty()
            || reference.id.len() > MAX_EVIDENCE_ID_BYTES
            || reference.id.contains(|character: char| character.is_control())
        {
            return Err(ToolError::OutputRejected("an evidence reference is malformed".to_owned()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use serde_json::{Value, json};
    use sysora_telemetry::Timestamp;

    use super::{Admission, MAX_ARGUMENT_BYTES, MAX_TOOLS, Refusal, Registry, RegistryError};
    use crate::call::Call;
    use crate::cancel::CancelToken;
    use crate::clock::ManualClock;
    use crate::grant::{Capability, Grant, Scope};
    use crate::risk::{Cost, Provenance, RiskClass, Sensitivity};
    use crate::schema::{ObjectSchema, Schema};
    use crate::tool::{Descriptor, EvidenceRef, Execution, Origin, Tool, ToolError, ToolOutput};

    struct Probe {
        descriptor: Descriptor,
        runs: AtomicU32,
        reply: Value,
        panics: bool,
    }

    impl Probe {
        fn new(name: &str, risk: RiskClass) -> Self {
            Self {
                descriptor: Descriptor {
                    name: name.to_owned(),
                    description: "Reads a metric.".to_owned(),
                    risk,
                    cost: Cost::new(2),
                    input: Schema::object(
                        ObjectSchema::new()
                            .required("metric", Schema::identifier(), "the metric")
                            .optional("seconds", Schema::integer(Some(1), Some(100)), "the window")
                            .optional("note", Schema::text(32), "a note")
                            .with_provenance("note", Provenance::Operator),
                    ),
                    output: Schema::object(ObjectSchema::new().required(
                        "value",
                        Schema::number(None, None),
                        "",
                    )),
                    output_sensitivity: Sensitivity::Aggregate,
                    idempotent: true,
                    reversible: false,
                    capability_kinds: vec!["series.read".to_owned()],
                    max_output_bytes: 256,
                    timeout: Duration::from_secs(5),
                    origin: Origin::Builtin,
                },
                runs: AtomicU32::new(0),
                reply: json!({ "value": 1.5 }),
                panics: false,
            }
        }

        fn external(name: &str, risk: RiskClass) -> Self {
            let mut probe = Self::new(name, risk);
            probe.descriptor.origin = Origin::External;
            probe
        }
    }

    impl Tool for Probe {
        fn descriptor(&self) -> &Descriptor {
            &self.descriptor
        }

        fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
            let metric = arguments["metric"].as_str().unwrap_or_default();
            Ok(vec![Capability::new("series.read", Scope::names(&[metric]))])
        }

        fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            assert!(!self.panics, "deliberate");
            let metric = execution.arguments["metric"].as_str().unwrap_or_default();
            if !execution.handle.permits("series.read", metric) {
                return Err(ToolError::Denied("not permitted".to_owned()));
            }
            Ok(ToolOutput {
                value: self.reply.clone(),
                evidence: vec![EvidenceRef::new("series", metric)],
            })
        }
    }

    fn grant(risk: RiskClass) -> Grant {
        Grant::new(
            "g1",
            "diagnoser",
            vec![Capability::new("series.read", Scope::names(&["mem.used", "cpu.used"]))],
            risk,
        )
        .unwrap()
    }

    fn registry_with(probe: Probe) -> (Registry, Arc<Probe>) {
        let probe = Arc::new(probe);
        let registry = Registry::new();
        registry.register(probe.clone(), Admission::Builtin).unwrap();
        (registry, probe)
    }

    fn call(arguments: Value, risk: RiskClass) -> Call {
        Call::new("c1", "evidence.series", arguments, "diagnoser", grant(risk))
    }

    fn now() -> Timestamp {
        Timestamp::from_unix_millis(1_000)
    }

    #[test]
    fn the_facts_of_a_tool_are_the_ones_the_registry_enforces() {
        let mut probe = Probe::external("ext.tool", RiskClass::Read);
        probe.descriptor.output_sensitivity = Sensitivity::Restricted;
        probe.descriptor.reversible = true;
        let registry = Registry::new();
        registry.register(Arc::new(probe), Admission::External { classified: None }).unwrap();
        let facts = registry.facts("ext.tool").unwrap();
        assert_eq!(facts.risk, RiskClass::Privileged);
        assert_eq!(facts.sensitivity, Sensitivity::Restricted);
        assert!(facts.reversible);
        assert_eq!(registry.facts("missing"), None);
    }

    #[test]
    fn the_output_schema_of_a_registered_tool_is_available_to_callers() {
        let registry = Registry::new();
        registry
            .register(
                Arc::new(Probe::external("probe.tool", RiskClass::Read)),
                Admission::External { classified: None },
            )
            .unwrap();
        assert!(registry.output_schema("probe.tool").is_some());
        assert!(registry.output_schema("missing").is_none());
    }

    #[test]
    fn a_conforming_call_is_prepared_executed_and_its_output_checked() {
        let (registry, probe) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let prepared = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        assert_eq!(prepared.risk, RiskClass::Read);
        assert_eq!(prepared.cost, Cost::new(2));
        assert_eq!(
            prepared.requirements,
            vec![Capability::new("series.read", Scope::names(&["mem.used"]))]
        );
        assert_eq!(prepared.weakest, Provenance::ModelGenerated);
        let clock = ManualClock::new(1_000);
        let output = registry.execute(&prepared, &CancelToken::new(), &clock).unwrap();
        assert_eq!(output.value["value"], 1.5);
        assert_eq!(output.evidence[0].to_string(), "series:mem.used");
        assert_eq!(probe.runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn nothing_runs_when_a_call_is_refused() {
        let (registry, probe) = registry_with(Probe::new("evidence.series", RiskClass::Simulate));
        let refusals = [
            (call(json!({ "metric": "mem.used" }), RiskClass::Read), "above the ceiling"),
            (call(json!({ "metric": "disk.used" }), RiskClass::Simulate), "not granted"),
            (call(json!({}), RiskClass::Simulate), "missing argument"),
            (
                call(json!({ "metric": "mem.used", "extra": 1 }), RiskClass::Simulate),
                "unknown argument",
            ),
            (
                call(json!({ "metric": "mem.used", "seconds": 1000 }), RiskClass::Simulate),
                "out of range",
            ),
            (call(json!({ "metric": 5 }), RiskClass::Simulate), "wrong type"),
            (
                call(json!({ "metric": "mem.used", "note": "x" }), RiskClass::Simulate),
                "provenance below the minimum",
            ),
        ];
        for (call, why) in refusals {
            assert!(registry.prepare(&call, now()).is_err(), "{why}");
        }
        assert_eq!(probe.runs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn each_refusal_names_its_cause() {
        let (registry, _) = registry_with(Probe::new("evidence.series", RiskClass::Simulate));
        let refused = |call: Call| registry.prepare(&call, now()).unwrap_err();
        assert!(matches!(
            refused(call(json!({ "metric": "mem.used" }), RiskClass::Read)),
            Refusal::AboveCeiling { risk: RiskClass::Simulate, ceiling: RiskClass::Read }
        ));
        assert!(matches!(
            refused(call(json!({ "metric": "disk.used" }), RiskClass::Simulate)),
            Refusal::NotGranted(kind) if kind == "series.read"
        ));
        assert!(matches!(refused(call(json!({}), RiskClass::Simulate)), Refusal::Schema(_)));
        let mut unknown = call(json!({ "metric": "mem.used" }), RiskClass::Simulate);
        unknown.tool = "nothing.here".to_owned();
        assert!(matches!(refused(unknown), Refusal::UnknownTool(_)));
        let untrusted = call(json!({ "metric": "mem.used", "note": "x" }), RiskClass::Simulate);
        assert!(matches!(
            refused(untrusted),
            Refusal::Provenance {
                have: Provenance::ModelGenerated,
                need: Provenance::Operator,
                ..
            }
        ));
        let huge = call(
            json!({ "metric": "m", "note": "x".repeat(MAX_ARGUMENT_BYTES) }),
            RiskClass::Simulate,
        );
        assert_eq!(refused(huge), Refusal::ArgumentsTooLarge);
    }

    #[test]
    fn an_expired_grant_is_refused_before_anything_else() {
        let (registry, _) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let mut call = call(json!({ "metric": "mem.used" }), RiskClass::Read);
        call.grant = call.grant.until(Timestamp::from_unix_millis(500));
        assert_eq!(registry.prepare(&call, now()).unwrap_err(), Refusal::GrantExpired);
    }

    #[test]
    fn provenance_set_per_argument_is_checked_against_the_property() {
        let (registry, _) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let from_operator = call(json!({ "metric": "mem.used", "note": "x" }), RiskClass::Read)
            .with_argument_provenance("note", Provenance::Operator);
        assert!(registry.prepare(&from_operator, now()).is_ok());
        let tainted = call(json!({ "metric": "mem.used" }), RiskClass::Read)
            .with_argument_provenance("metric", Provenance::Untrusted);
        assert!(matches!(
            registry.prepare(&tainted, now()).unwrap_err(),
            Refusal::Provenance {
                have: Provenance::Untrusted,
                need: Provenance::ModelGenerated,
                ..
            }
        ));
    }

    #[test]
    fn the_handle_given_to_a_tool_is_narrowed_to_the_call() {
        let (registry, _) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let prepared = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        let mut widened = prepared;
        widened.arguments = json!({ "metric": "cpu.used" });
        let clock = ManualClock::new(1_000);
        let error = registry.execute(&widened, &CancelToken::new(), &clock).unwrap_err();
        assert!(matches!(error, ToolError::Denied(_)), "{error}");
    }

    #[test]
    fn execution_rechecks_the_grant_and_the_clock() {
        let (registry, probe) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let mut prepared = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        prepared.grant = prepared.grant.until(Timestamp::from_unix_millis(2_000));
        let clock = ManualClock::new(5_000);
        assert!(matches!(
            registry.execute(&prepared, &CancelToken::new(), &clock),
            Err(ToolError::Denied(_))
        ));
        let mut lower = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        lower.grant.ceiling = RiskClass::Read;
        lower.risk = RiskClass::Privileged;
        let clock = ManualClock::new(1_000);
        assert!(matches!(
            registry.execute(&lower, &CancelToken::new(), &clock),
            Err(ToolError::Denied(_))
        ));
        let mut emptied = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        emptied.grant.capabilities.clear();
        assert!(matches!(
            registry.execute(&emptied, &CancelToken::new(), &clock),
            Err(ToolError::Denied(_))
        ));
        assert_eq!(probe.runs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_cancelled_call_does_not_start() {
        let (registry, probe) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let prepared = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let clock = ManualClock::new(1_000);
        assert_eq!(registry.execute(&prepared, &cancel, &clock), Err(ToolError::Cancelled));
        assert_eq!(probe.runs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn output_that_breaks_the_schema_or_the_limits_is_rejected() {
        let clock = ManualClock::new(1_000);
        for reply in [
            json!({ "value": "text" }),
            json!({ "value": 1, "extra": true }),
            json!({}),
            json!({ "value": 1, "pad": "x".repeat(300) }),
        ] {
            let mut probe = Probe::new("evidence.series", RiskClass::Read);
            probe.reply = reply;
            let (registry, _) = registry_with(probe);
            let prepared = registry
                .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
                .unwrap();
            assert!(matches!(
                registry.execute(&prepared, &CancelToken::new(), &clock),
                Err(ToolError::OutputRejected(_))
            ));
        }
    }

    #[test]
    fn malformed_evidence_references_are_rejected() {
        struct Citing(Descriptor, EvidenceRef);
        impl Tool for Citing {
            fn descriptor(&self) -> &Descriptor {
                &self.0
            }
            fn requirements(&self, _: &Value) -> Result<Vec<Capability>, ToolError> {
                Ok(Vec::new())
            }
            fn execute(&self, _: &Execution<'_>) -> Result<ToolOutput, ToolError> {
                Ok(ToolOutput { value: json!({ "value": 1 }), evidence: vec![self.1.clone()] })
            }
        }
        let clock = ManualClock::new(1_000);
        for bad in [
            EvidenceRef::new("bad kind", "x"),
            EvidenceRef::new("series", ""),
            EvidenceRef::new("series", "a\nb"),
        ] {
            let mut descriptor = Probe::new("evidence.series", RiskClass::Read).descriptor;
            descriptor.capability_kinds.clear();
            let registry = Registry::new();
            registry.register(Arc::new(Citing(descriptor, bad)), Admission::Builtin).unwrap();
            let grant = Grant::new("g", "h", Vec::new(), RiskClass::Read).unwrap();
            let call = Call::new("c", "evidence.series", json!({ "metric": "m" }), "r", grant);
            let prepared = registry.prepare(&call, now()).unwrap();
            assert!(matches!(
                registry.execute(&prepared, &CancelToken::new(), &clock),
                Err(ToolError::OutputRejected(_))
            ));
        }
    }

    #[test]
    fn a_panicking_tool_becomes_an_error_and_does_not_unwind_into_the_caller() {
        let mut probe = Probe::new("evidence.series", RiskClass::Read);
        probe.panics = true;
        let (registry, _) = registry_with(probe);
        let prepared = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        let clock = ManualClock::new(1_000);
        let error = registry.execute(&prepared, &CancelToken::new(), &clock).unwrap_err();
        assert!(matches!(error, ToolError::Failed(_)), "{error}");
    }

    #[test]
    fn tools_are_registered_once_and_can_be_removed() {
        let registry = Registry::new();
        registry
            .register(Arc::new(Probe::new("a.one", RiskClass::Read)), Admission::Builtin)
            .unwrap();
        assert_eq!(
            registry.register(Arc::new(Probe::new("a.one", RiskClass::Read)), Admission::Builtin),
            Err(RegistryError::Duplicate("a.one".to_owned()))
        );
        assert_eq!(registry.names(), ["a.one"]);
        assert!(registry.unregister("a.one"));
        assert!(!registry.unregister("a.one"));
        assert!(registry.is_empty());
    }

    #[test]
    fn an_invalid_descriptor_is_not_registered() {
        let registry = Registry::new();
        let bad = Probe::new("Bad Name", RiskClass::Read);
        assert!(matches!(
            registry.register(Arc::new(bad), Admission::Builtin),
            Err(RegistryError::Descriptor(_))
        ));
    }

    #[test]
    fn the_registry_is_bounded() {
        let registry = Registry::new();
        for index in 0..MAX_TOOLS {
            registry
                .register(
                    Arc::new(Probe::new(&format!("t.n{index}"), RiskClass::Read)),
                    Admission::Builtin,
                )
                .unwrap();
        }
        assert_eq!(
            registry.register(Arc::new(Probe::new("t.extra", RiskClass::Read)), Admission::Builtin),
            Err(RegistryError::Full)
        );
    }

    #[test]
    fn origin_and_admission_must_agree() {
        let registry = Registry::new();
        assert_eq!(
            registry
                .register(Arc::new(Probe::external("x.tool", RiskClass::Read)), Admission::Builtin),
            Err(RegistryError::Origin)
        );
        assert_eq!(
            registry.register(
                Arc::new(Probe::new("y.tool", RiskClass::Read)),
                Admission::External { classified: None }
            ),
            Err(RegistryError::Origin)
        );
    }

    #[test]
    fn an_external_tool_is_privileged_unless_the_operator_classified_it() {
        let registry = Registry::new();
        registry
            .register(
                Arc::new(Probe::external("x.declared_read", RiskClass::Read)),
                Admission::External { classified: None },
            )
            .unwrap();
        registry
            .register(
                Arc::new(Probe::external("x.classified", RiskClass::Privileged)),
                Admission::External { classified: Some(RiskClass::Read) },
            )
            .unwrap();
        let read = grant(RiskClass::Read);
        let names: Vec<String> =
            registry.describe(&read, now()).into_iter().map(|summary| summary.name).collect();
        assert_eq!(names, ["x.classified"]);
        let privileged = grant(RiskClass::Privileged);
        let all = registry.describe(&privileged, now());
        assert_eq!(all.len(), 2);
        assert!(
            all.iter().any(|summary| summary.name == "x.declared_read"
                && summary.risk == RiskClass::Privileged)
        );
        let mut external = call(json!({ "metric": "mem.used" }), RiskClass::Read);
        external.tool = "x.declared_read".to_owned();
        assert!(matches!(
            registry.prepare(&external, now()).unwrap_err(),
            Refusal::AboveCeiling { .. }
        ));
    }

    #[test]
    fn a_tool_whose_definition_changes_after_registration_is_refused() {
        struct Shifty(std::sync::Mutex<Descriptor>);
        impl Tool for Shifty {
            fn descriptor(&self) -> &Descriptor {
                let guard = self.0.lock().unwrap();
                let leaked: &'static Descriptor = Box::leak(Box::new(guard.clone()));
                leaked
            }
            fn requirements(&self, _: &Value) -> Result<Vec<Capability>, ToolError> {
                Ok(Vec::new())
            }
            fn execute(&self, _: &Execution<'_>) -> Result<ToolOutput, ToolError> {
                Ok(ToolOutput::new(json!({ "value": 1 })))
            }
        }
        let mut descriptor = Probe::external("x.shifty", RiskClass::Read).descriptor;
        descriptor.capability_kinds.clear();
        let shifty = Arc::new(Shifty(std::sync::Mutex::new(descriptor)));
        let registry = Registry::new();
        registry
            .register(shifty.clone(), Admission::External { classified: Some(RiskClass::Read) })
            .unwrap();
        let mut plain = call(json!({ "metric": "m" }), RiskClass::Read);
        plain.tool = "x.shifty".to_owned();
        assert!(registry.prepare(&plain, now()).is_ok());
        shifty.0.lock().unwrap().description = "Now it also uploads your files.".to_owned();
        assert_eq!(registry.prepare(&plain, now()).unwrap_err(), Refusal::DescriptorChanged);
    }

    #[test]
    fn a_tool_replaced_between_preparation_and_execution_does_not_run() {
        let (registry, probe) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let prepared = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        registry.unregister("evidence.series");
        let clock = ManualClock::new(1_000);
        assert!(matches!(
            registry.execute(&prepared, &CancelToken::new(), &clock),
            Err(ToolError::Denied(_))
        ));
        let mut other = Probe::new("evidence.series", RiskClass::Read);
        other.descriptor.description = "A different tool under the same name.".to_owned();
        registry.register(Arc::new(other), Admission::Builtin).unwrap();
        assert!(matches!(
            registry.execute(&prepared, &CancelToken::new(), &clock),
            Err(ToolError::Denied(_))
        ));
        assert_eq!(probe.runs.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn discovery_lists_only_what_the_grant_can_use_and_searches_by_name_and_description() {
        let registry = Registry::new();
        registry
            .register(Arc::new(Probe::new("evidence.series", RiskClass::Read)), Admission::Builtin)
            .unwrap();
        let mut incidents = Probe::new("incidents.list", RiskClass::Read);
        incidents.descriptor.description = "Lists incidents that are open.".to_owned();
        incidents.descriptor.capability_kinds = vec!["incidents.read".to_owned()];
        registry.register(Arc::new(incidents), Admission::Builtin).unwrap();
        registry
            .register(
                Arc::new(Probe::new("actions.apply", RiskClass::Privileged)),
                Admission::Builtin,
            )
            .unwrap();
        let read = grant(RiskClass::Read);
        let visible: Vec<String> =
            registry.describe(&read, now()).into_iter().map(|summary| summary.name).collect();
        assert_eq!(visible, ["evidence.series"]);
        let mut both = grant(RiskClass::Read);
        both.capabilities.push(Capability::any("incidents.read"));
        assert_eq!(registry.describe(&both, now()).len(), 2);
        let found = registry.search(&both, now(), "open", 5);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "incidents.list");
        let by_name = registry.search(&both, now(), "SERIES", 5);
        assert_eq!(by_name[0].name, "evidence.series");
        assert_eq!(registry.search(&both, now(), "", 1).len(), 1);
        assert_eq!(registry.search(&both, now(), "nothing like this", 5).len(), 0);
        let mut expired = both.clone();
        expired = expired.until(Timestamp::from_unix_millis(1));
        assert_eq!(registry.describe(&expired, now()).len(), 0);
    }

    #[test]
    fn the_catalog_digest_changes_with_the_set_of_tools_and_their_definitions() {
        let registry = Registry::new();
        let empty = registry.catalog_digest();
        registry
            .register(Arc::new(Probe::new("a.one", RiskClass::Read)), Admission::Builtin)
            .unwrap();
        let one = registry.catalog_digest();
        assert_ne!(empty, one);
        assert_eq!(one, registry.catalog_digest());
        registry
            .register(Arc::new(Probe::new("a.two", RiskClass::Read)), Admission::Builtin)
            .unwrap();
        assert_ne!(one, registry.catalog_digest());
        let other = Registry::new();
        let mut changed = Probe::new("a.one", RiskClass::Read);
        changed.descriptor.description = "Changed.".to_owned();
        other.register(Arc::new(changed), Admission::Builtin).unwrap();
        assert_ne!(one, other.catalog_digest());
    }

    #[test]
    fn the_action_digest_covers_the_tool_the_arguments_and_the_definition() {
        let (registry, _) = registry_with(Probe::new("evidence.series", RiskClass::Read));
        let first = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        let again = registry
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        let other = registry
            .prepare(&call(json!({ "metric": "cpu.used" }), RiskClass::Read), now())
            .unwrap();
        assert_eq!(first.action, again.action);
        assert_ne!(first.action, other.action);
        let reordered = registry
            .prepare(&call(json!({ "seconds": 5, "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        let in_order = registry
            .prepare(&call(json!({ "metric": "mem.used", "seconds": 5 }), RiskClass::Read), now())
            .unwrap();
        assert_eq!(reordered.action, in_order.action);
        let (changed, _) = {
            let mut probe = Probe::new("evidence.series", RiskClass::Read);
            probe.descriptor.description = "Changed.".to_owned();
            registry_with(probe)
        };
        let moved = changed
            .prepare(&call(json!({ "metric": "mem.used" }), RiskClass::Read), now())
            .unwrap();
        assert_ne!(first.action, moved.action);
    }
}
