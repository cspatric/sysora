use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use sysora_cognition::{CpuClock, Fact, Scope, facts_from, fd_fact};
use sysora_probes::{CostClass, Family, ProbeResult, ProbeState, Request, Runner, Top};
use sysora_telemetry::Timestamp;
use sysora_tool::{
    Capability, Cost, Descriptor, EvidenceRef, Execution, ObjectSchema, Origin as ToolOrigin,
    RiskClass, Schema, Sensitivity, Tool, ToolError, ToolOutput,
};

use crate::evidence::{Item, clean, fact_name};
use crate::role::{CAPABILITY_PROBE, ProbeAllowance, TOOL_PROBE_RUN};

pub const MAX_MEASURES: usize = 48;
pub const MAX_ARRAY_ELEMENTS: usize = 8;
pub const MAX_MEASURE_DEPTH: usize = 5;
pub const MAX_MEASURE_NAME_BYTES: usize = 96;
pub const MAX_CHECK_RUNS: usize = 12;
pub const TOP_LIMIT: usize = 5;
pub const MODEL_EVIDENCE: &str = "run";
pub const CHECK_EVIDENCE: &str = "check";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Model,
    Check,
}

impl Origin {
    pub const fn evidence_kind(self) -> &'static str {
        match self {
            Self::Model => MODEL_EVIDENCE,
            Self::Check => CHECK_EVIDENCE,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunRecord {
    pub id: String,
    pub origin: Origin,
    pub probe: String,
    pub target: Option<String>,
    pub state: ProbeState,
    pub facts: Vec<(Fact, bool)>,
    pub measures: BTreeMap<String, f64>,
    pub cost: CostClass,
    pub weight: u32,
    pub elapsed_micros: u64,
    pub cpu_micros: u64,
    pub output_bytes: usize,
}

impl RunRecord {
    pub fn item(&self) -> Item {
        let target = self.target.as_deref().map(|name| format!(" on {name}")).unwrap_or_default();
        Item {
            reference: EvidenceRef::new(self.origin.evidence_kind(), &self.id_number()),
            facts: if self.state == ProbeState::Observed { self.facts.clone() } else { Vec::new() },
            numbers: self.measures.clone(),
            text: clean(
                &format!("probe {}{target} ended {}", self.probe, state_name(self.state)),
                crate::evidence::MAX_TEXT_BYTES,
            ),
        }
    }

    fn id_number(&self) -> String {
        self.id.split_once(':').map(|(_, number)| number.to_owned()).unwrap_or_default()
    }
}

#[derive(Debug, Default)]
struct Inner {
    records: Vec<RunRecord>,
    checking: bool,
}

#[derive(Debug, Default)]
pub struct Ledger {
    inner: Mutex<Inner>,
}

#[derive(Debug)]
pub struct CheckGuard<'a> {
    ledger: &'a Ledger,
}

impl Drop for CheckGuard<'_> {
    fn drop(&mut self) {
        self.ledger.lock().checking = false;
    }
}

impl Ledger {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn records(&self) -> Vec<RunRecord> {
        self.lock().records.clone()
    }

    pub fn model_items(&self) -> Vec<Item> {
        self.lock()
            .records
            .iter()
            .filter(|record| record.origin == Origin::Model)
            .map(RunRecord::item)
            .collect()
    }

    pub fn begin_checks(&self) -> CheckGuard<'_> {
        self.lock().checking = true;
        CheckGuard { ledger: self }
    }

    fn origin(&self) -> Origin {
        if self.lock().checking { Origin::Check } else { Origin::Model }
    }

    fn spent(&self, origin: Origin) -> Spent {
        let inner = self.lock();
        let mut spent = Spent::default();
        for record in inner.records.iter().filter(|record| record.origin == origin) {
            spent.probes += 1;
            spent.weight += record.weight;
            spent.cpu_micros += record.cpu_micros;
        }
        spent
    }

    fn push(&self, mut record: RunRecord) -> RunRecord {
        let mut inner = self.lock();
        let number = inner.records.iter().filter(|other| other.origin == record.origin).count() + 1;
        record.id = format!("{}:{number}", record.origin.evidence_kind());
        inner.records.push(record.clone());
        record
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    pub probes: u32,
    pub weight: u32,
    pub cpu_micros: u64,
}

pub fn state_name(state: ProbeState) -> &'static str {
    match state {
        ProbeState::Observed => "observed",
        ProbeState::Denied => "denied",
        ProbeState::Absent => "absent",
        ProbeState::Raced => "raced",
        ProbeState::Truncated => "truncated",
    }
}

pub fn cost_name(cost: CostClass) -> &'static str {
    match cost {
        CostClass::C0 => "c0",
        CostClass::C1 => "c1",
        CostClass::C2 => "c2",
        CostClass::C3 => "c3",
    }
}

fn weight(class: CostClass) -> u32 {
    match class {
        CostClass::C0 => 1,
        CostClass::C1 => 2,
        CostClass::C2 => 5,
        CostClass::C3 => 20,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeArgs {
    pub probe: String,
    pub target: Option<String>,
    pub family: Option<Family>,
}

impl ProbeArgs {
    pub fn parse(arguments: &Value) -> Result<Self, ToolError> {
        let invalid = |message: &str| ToolError::Invalid(message.to_owned());
        let object =
            arguments.as_object().ok_or_else(|| invalid("the arguments must be an object"))?;
        let probe = object
            .get("probe")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("probe must be a probe name"))?
            .to_owned();
        let target = match object.get("target") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return Err(invalid("target must be text")),
        };
        let family = match object.get("family") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(match text.as_str() {
                "cpu" => Family::Cpu,
                "memory" => Family::Memory,
                "threads" => Family::Threads,
                _ => return Err(invalid("family must be cpu, memory or threads")),
            }),
            Some(_) => return Err(invalid("family must be text")),
        };
        Ok(Self { probe, target, family })
    }

    pub fn to_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("probe".to_owned(), Value::String(self.probe.clone()));
        if let Some(target) = &self.target {
            object.insert("target".to_owned(), Value::String(target.clone()));
        }
        if let Some(family) = self.family {
            let name = match family {
                Family::Cpu => "cpu",
                Family::Memory => "memory",
                Family::Threads => "threads",
            };
            object.insert("family".to_owned(), Value::String(name.to_owned()));
        }
        Value::Object(object)
    }
}

pub struct LocalProbes {
    runner: Mutex<Runner>,
    scope: Scope,
    allowance: ProbeAllowance,
    clock: Box<dyn CpuClock + Send + Sync>,
    ledger: Arc<Ledger>,
}

impl std::fmt::Debug for LocalProbes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalProbes")
            .field("scope", &self.scope)
            .field("allowance", &self.allowance)
            .finish_non_exhaustive()
    }
}

impl LocalProbes {
    pub fn new(
        runner: Runner,
        scope: Scope,
        allowance: ProbeAllowance,
        clock: Box<dyn CpuClock + Send + Sync>,
        ledger: Arc<Ledger>,
    ) -> Self {
        Self { runner: Mutex::new(runner), scope, allowance, clock, ledger }
    }

    pub fn ledger(&self) -> &Arc<Ledger> {
        &self.ledger
    }

    pub fn allowance(&self) -> &ProbeAllowance {
        &self.allowance
    }

    pub fn target_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.scope.cgroup.is_some() {
            names.push("cgroup".to_owned());
        }
        if self.scope.process.is_some() {
            names.push("process".to_owned());
        }
        for index in 0..self.scope.mounts.len() {
            names.push(format!("mount_{}", index + 1));
        }
        names
    }

    fn requests(&self, args: &ProbeArgs) -> Result<Vec<Request>, ToolError> {
        let invalid = |message: &str| ToolError::Invalid(message.to_owned());
        let missing = |message: &str| ToolError::NotFound(message.to_owned());
        let target = args.target.as_deref();
        if args.family.is_some() && args.probe != "top_entities" {
            return Err(invalid("family applies to top_entities only"));
        }
        let process = || {
            if target.is_some_and(|name| name != "process") {
                return Err(invalid("this probe takes the target process"));
            }
            self.scope.process.ok_or_else(|| missing("the case names no process"))
        };
        match args.probe.as_str() {
            "host_pressure" | "host_memory" | "host_limits" | "disk_activity" => {
                if target.is_some() {
                    return Err(invalid("this probe takes no target"));
                }
                Ok(vec![match args.probe.as_str() {
                    "host_pressure" => Request::HostPressure,
                    "host_memory" => Request::HostMemory,
                    "host_limits" => Request::HostLimits,
                    _ => Request::DiskActivity,
                }])
            }
            "cgroup_stats" => {
                if target.is_some_and(|name| name != "cgroup") {
                    return Err(invalid("this probe takes the target cgroup"));
                }
                let cgroup = self
                    .scope
                    .cgroup
                    .clone()
                    .ok_or_else(|| missing("the case names no control group"))?;
                Ok(vec![Request::CgroupStats { cgroup }])
            }
            "filesystem" => {
                let index = match target {
                    None => 0,
                    Some(name) => name
                        .strip_prefix("mount_")
                        .and_then(|number| number.parse::<usize>().ok())
                        .and_then(|number| number.checked_sub(1))
                        .ok_or_else(|| invalid("this probe takes a target such as mount_1"))?,
                };
                let mount = self
                    .scope
                    .mounts
                    .get(index)
                    .ok_or_else(|| missing("the case names no such mount"))?;
                Ok(vec![Request::Filesystem { mount: mount.clone() }])
            }
            "fd_summary" => {
                let target = process()?;
                Ok(vec![Request::FdSummary { target }, Request::Limits { target }])
            }
            "status" => Ok(vec![Request::Status { target: process()? }]),
            "io" => Ok(vec![Request::Io { target: process()? }]),
            "limits" => Ok(vec![Request::Limits { target: process()? }]),
            "smaps_rollup" => Ok(vec![Request::SmapsRollup { target: process()? }]),
            "top_entities" => {
                if target.is_some() {
                    return Err(invalid("this probe takes no target"));
                }
                Ok(vec![Request::TopEntities {
                    top: Top { family: args.family.unwrap_or(Family::Cpu), limit: TOP_LIMIT },
                }])
            }
            _ => Err(invalid("unknown probe")),
        }
    }

    fn admit(&self, origin: Origin, requests: &[Request]) -> Result<(), ToolError> {
        let denied = |message: String| Err(ToolError::Denied(message));
        let spent = self.ledger.spent(origin);
        let class =
            requests.iter().map(|request| request.spec().cost).max().unwrap_or(CostClass::C0);
        let added: u32 = requests.iter().map(|request| weight(request.spec().cost)).sum();
        let cpu_cap = u64::try_from(self.allowance.cpu().as_micros()).unwrap_or(u64::MAX);
        match origin {
            Origin::Model => {
                if spent.probes >= self.allowance.max_probes {
                    return denied(format!(
                        "the probe allowance of {} probes is spent",
                        self.allowance.max_probes
                    ));
                }
                if spent.weight + added > self.allowance.max_cost {
                    return denied(format!(
                        "the probe cost allowance of {} is spent",
                        self.allowance.max_cost
                    ));
                }
            }
            Origin::Check => {
                if usize::try_from(spent.probes).unwrap_or(usize::MAX) >= MAX_CHECK_RUNS {
                    return denied(format!("at most {MAX_CHECK_RUNS} checking probes may run"));
                }
            }
        }
        if class > self.allowance.max_class {
            return denied("the probe is costlier than the allowance".to_owned());
        }
        if spent.cpu_micros >= cpu_cap {
            return denied(format!(
                "the CPU allowance of {} ms is spent",
                self.allowance.cpu_millis
            ));
        }
        Ok(())
    }

    pub fn run(&self, args: &ProbeArgs, at: Timestamp) -> Result<RunRecord, ToolError> {
        if !self.allowance.permits(&args.probe) {
            return Err(ToolError::Denied("the probe is not allowed for this role".to_owned()));
        }
        let requests = self.requests(args)?;
        let runner = self.runner.lock().unwrap_or_else(PoisonError::into_inner);
        let origin = self.ledger.origin();
        self.admit(origin, &requests)?;
        let mut results: Vec<ProbeResult> = Vec::new();
        let mut cpu = Duration::ZERO;
        for request in &requests {
            let before = self.clock.now();
            results.push(runner.run(request, at));
            cpu += self.clock.now().saturating_sub(before);
        }
        drop(runner);
        let mut facts = Vec::new();
        for (request, result) in requests.iter().zip(&results) {
            facts.extend(
                facts_from(request, result)
                    .into_iter()
                    .filter(|(fact, _)| grounded(request, &result.value, *fact)),
            );
        }
        if let [summary, limits] = results.as_slice()
            && args.probe == "fd_summary"
            && let Some(fact) = fd_fact(summary, limits)
        {
            facts.push(fact);
        }
        let state = results
            .iter()
            .map(|result| result.state)
            .find(|state| *state != ProbeState::Observed)
            .unwrap_or(ProbeState::Observed);
        let mut measures = BTreeMap::new();
        for (index, result) in results.iter().enumerate() {
            let prefix = if index == 0 { "" } else { "limits" };
            flatten(prefix, &result.value, 0, &mut measures);
        }
        let class =
            requests.iter().map(|request| request.spec().cost).max().unwrap_or(CostClass::C0);
        let record = RunRecord {
            id: String::new(),
            origin,
            probe: args.probe.clone(),
            target: args.target.clone(),
            state,
            facts,
            measures,
            cost: class,
            weight: requests.iter().map(|request| weight(request.spec().cost)).sum(),
            elapsed_micros: results.iter().map(|result| result.elapsed_micros).sum(),
            cpu_micros: u64::try_from(cpu.as_micros()).unwrap_or(u64::MAX),
            output_bytes: results.iter().map(|result| result.output_bytes).sum(),
        };
        Ok(self.ledger.push(record))
    }
}

fn grounded(request: &Request, value: &Value, fact: Fact) -> bool {
    let has = |key: &str| value.get(key).is_some_and(Value::is_number);
    let stall = |key: &str| {
        value.get(key).and_then(|stall| stall.get("some_avg10")).is_some_and(Value::is_number)
    };
    if !matches!(request, Request::CgroupStats { .. }) {
        return true;
    }
    match fact {
        Fact::CgroupMemoryNearLimit => has("memory_current"),
        Fact::CgroupMemoryEvents => has("memory_max_events") || has("memory_oom_kills"),
        Fact::CgroupMemoryPressure => stall("memory_pressure"),
        Fact::CgroupCpuPressure => stall("cpu_pressure"),
        Fact::CgroupIoPressure => stall("io_pressure"),
        Fact::CgroupThrottled => has("cpu_throttled_periods") && has("cpu_periods"),
        Fact::PidsNearLimit => has("pids_current"),
        _ => true,
    }
}

fn key_syntax(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && key.len() <= 32
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn join(prefix: &str, segment: &str) -> String {
    if prefix.is_empty() { segment.to_owned() } else { format!("{prefix}.{segment}") }
}

pub fn flatten(prefix: &str, value: &Value, depth: usize, out: &mut BTreeMap<String, f64>) {
    if out.len() >= MAX_MEASURES
        || depth > MAX_MEASURE_DEPTH
        || prefix.len() > MAX_MEASURE_NAME_BYTES
    {
        return;
    }
    match value {
        Value::Number(number) => {
            if let Some(found) = number.as_f64().filter(|found| found.is_finite())
                && !prefix.is_empty()
            {
                out.insert(prefix.to_owned(), found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().take(MAX_ARRAY_ELEMENTS).enumerate() {
                flatten(&join(prefix, &index.to_string()), item, depth + 1, out);
            }
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().filter(|key| key_syntax(key)).collect();
            keys.sort();
            for key in keys {
                if let Some(item) = map.get(key) {
                    flatten(&join(prefix, key), item, depth + 1, out);
                }
            }
        }
        Value::Bool(_) | Value::Null | Value::String(_) => {}
    }
}

#[derive(Debug)]
pub struct ProbeTool {
    descriptor: Descriptor,
    local: Arc<LocalProbes>,
}

impl ProbeTool {
    pub fn new(local: Arc<LocalProbes>) -> Option<Self> {
        let permitted = local.allowance().permitted();
        if permitted.is_empty() {
            return None;
        }
        let fact_names: Vec<String> = Fact::ALL.iter().map(|fact| fact_name(*fact)).collect();
        let mut facts = ObjectSchema::new();
        for name in &fact_names {
            facts =
                facts.optional(name, Schema::boolean(), "whether the fact held when the probe ran");
        }
        let descriptor = Descriptor {
            name: TOOL_PROBE_RUN.to_owned(),
            description: "Runs one read-only probe on this host and returns the facts it observed and its numeric measures. The result is evidence you may cite by its id.".to_owned(),
            risk: RiskClass::Read,
            cost: Cost::new(2),
            input: Schema::object(
                ObjectSchema::new()
                    .required("probe", Schema::choice(&permitted), "the probe to run")
                    .optional("target", Schema::identifier(), "a target id listed in the case data: cgroup, process or mount_1")
                    .optional("family", Schema::choice(&["cpu", "memory", "threads"]), "the resource that top_entities ranks by"),
            ),
            output: Schema::object(
                ObjectSchema::new()
                    .required("probe", Schema::identifier(), "the probe that ran")
                    .required("state", Schema::choice(&["observed", "denied", "absent", "raced", "truncated"]), "how the probe ended")
                    .required("evidence", Schema::identifier(), "the id to cite for this result")
                    .required("cost", Schema::choice(&["c0", "c1", "c2", "c3"]), "the cost class of the probe")
                    .required("facts", Schema::object(facts), "the facts the probe observed")
                    .required(
                        "measures",
                        Schema::list(
                            Schema::object(
                                ObjectSchema::new()
                                    .required("name", Schema::identifier(), "the name of the number")
                                    .required("value", Schema::number(None, None), "the number"),
                            ),
                            MAX_MEASURES,
                        ),
                        "the numbers the probe measured",
                    )
                    .required("elapsed_micros", Schema::integer(Some(0), None), "wall time of the probe")
                    .required("cpu_micros", Schema::integer(Some(0), None), "CPU time of the probe"),
            ),
            output_sensitivity: Sensitivity::Identifying,
            idempotent: true,
            reversible: false,
            capability_kinds: vec![CAPABILITY_PROBE.to_owned()],
            max_output_bytes: 8_192,
            timeout: Duration::from_secs(5),
            origin: ToolOrigin::Builtin,
        };
        Some(Self { descriptor, local })
    }

    fn render(record: &RunRecord) -> Value {
        let mut facts = Map::new();
        if record.state == ProbeState::Observed {
            for (fact, holds) in &record.facts {
                facts.insert(fact_name(*fact), Value::Bool(*holds));
            }
        }
        let measures: Vec<Value> = record
            .measures
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect();
        json!({
            "probe": record.probe,
            "state": state_name(record.state),
            "evidence": record.id,
            "cost": cost_name(record.cost),
            "facts": Value::Object(facts),
            "measures": measures,
            "elapsed_micros": record.elapsed_micros,
            "cpu_micros": record.cpu_micros,
        })
    }
}

impl Tool for ProbeTool {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let args = ProbeArgs::parse(arguments)?;
        Ok(vec![Capability::new(
            CAPABILITY_PROBE,
            sysora_tool::Scope::names(&[args.probe.as_str()]),
        )])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        if execution.handle.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let args = ProbeArgs::parse(execution.arguments)?;
        if !execution.handle.permits(CAPABILITY_PROBE, &args.probe) {
            return Err(ToolError::Denied("the grant does not cover this probe".to_owned()));
        }
        let record = self.local.run(&args, execution.clock.now())?;
        let reference = EvidenceRef::new(record.origin.evidence_kind(), &record.id_number());
        Ok(ToolOutput { value: Self::render(&record), evidence: vec![reference] })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use sysora_tool::{Tool, ToolError};

    use super::{CHECK_EVIDENCE, MODEL_EVIDENCE, Origin, ProbeArgs, ProbeTool, flatten};
    use crate::role::ProbeAllowance;
    use crate::testing::{call, near_limit, probes_over};

    #[test]
    fn a_probe_returns_typed_facts_and_a_citable_run_id() {
        let (_host, local) = probes_over(&near_limit(), ProbeAllowance::default(), false);
        let tool = ProbeTool::new(local).unwrap();
        let value = call(&tool, &json!({"probe": "cgroup_stats", "target": "cgroup"})).unwrap();
        tool.descriptor().output.validate(&value).unwrap();
        assert_eq!(value["evidence"], "run:1");
        assert_eq!(value["state"], "observed");
        assert_eq!(value["facts"]["cgroup_memory_near_limit"], true);
        assert_eq!(value["facts"]["cgroup_memory_events"], true);
    }

    #[test]
    fn a_counter_that_was_never_recorded_yields_no_fact() {
        let (_host, local) = probes_over(&near_limit(), ProbeAllowance::default(), false);
        let tool = ProbeTool::new(local).unwrap();
        let value = call(&tool, &json!({"probe": "cgroup_stats"})).unwrap();
        assert!(value["facts"].get("cgroup_throttled").is_none());
        assert!(value["facts"].get("pids_near_limit").is_none());
        assert!(value["facts"].get("cgroup_cpu_pressure").is_none());
        assert_eq!(value["facts"]["cgroup_memory_pressure"], true);
    }

    #[test]
    fn a_missing_source_is_an_explicit_state_with_no_facts() {
        let (_host, local) = probes_over(&near_limit(), ProbeAllowance::default(), false);
        let tool = ProbeTool::new(local).unwrap();
        let value = call(&tool, &json!({"probe": "host_pressure"})).unwrap();
        assert_ne!(value["state"], "observed");
        assert_eq!(value["facts"], json!({}));
    }

    #[test]
    fn sensitive_and_unlisted_probes_and_wrong_targets_are_refused() {
        let (_host, local) = probes_over(&near_limit(), ProbeAllowance::default(), false);
        let tool = ProbeTool::new(local).unwrap();
        assert!(matches!(call(&tool, &json!({"probe": "fd_summary"})), Err(ToolError::Denied(_))));
        assert!(matches!(call(&tool, &json!({"probe": "stack"})), Err(ToolError::Denied(_))));
        assert!(matches!(call(&tool, &json!({"probe": "status"})), Err(ToolError::NotFound(_))));
        assert!(matches!(
            call(&tool, &json!({"probe": "host_memory", "target": "cgroup"})),
            Err(ToolError::Invalid(_))
        ));
        assert!(matches!(
            call(&tool, &json!({"probe": "filesystem", "target": "mount_9"})),
            Err(ToolError::NotFound(_))
        ));
        assert!(matches!(
            call(&tool, &json!({"probe": "cgroup_stats", "target": "../etc"})),
            Err(ToolError::Invalid(_))
        ));
    }

    #[test]
    fn the_allowance_bounds_the_number_of_probes() {
        let allowance = ProbeAllowance { max_probes: 2, ..ProbeAllowance::default() };
        let (_host, local) = probes_over(&near_limit(), allowance, false);
        let tool = ProbeTool::new(local).unwrap();
        assert!(call(&tool, &json!({"probe": "host_memory"})).is_ok());
        assert!(call(&tool, &json!({"probe": "host_memory"})).is_ok());
        assert!(matches!(call(&tool, &json!({"probe": "host_memory"})), Err(ToolError::Denied(_))));
    }

    #[test]
    fn the_allowance_bounds_the_cost() {
        let allowance = ProbeAllowance { max_cost: 3, ..ProbeAllowance::default() };
        let (_host, local) = probes_over(&near_limit(), allowance, false);
        let tool = ProbeTool::new(local).unwrap();
        assert!(call(&tool, &json!({"probe": "cgroup_stats"})).is_ok());
        let refused = call(&tool, &json!({"probe": "filesystem"}));
        assert!(matches!(refused, Err(ToolError::Denied(_))));
    }

    #[test]
    fn the_allowance_bounds_the_cpu_time_and_the_probe_class() {
        let allowance = ProbeAllowance { cpu_millis: 500, ..ProbeAllowance::default() };
        let (_host, local) = probes_over(&near_limit(), allowance, true);
        let tool = ProbeTool::new(local).unwrap();
        assert!(call(&tool, &json!({"probe": "host_memory"})).is_ok());
        assert!(call(&tool, &json!({"probe": "host_memory"})).is_ok());
        let refused = call(&tool, &json!({"probe": "host_memory"}));
        assert!(matches!(refused, Err(ToolError::Denied(message)) if message.contains("CPU")));
        let narrow =
            ProbeAllowance { max_class: sysora_probes::CostClass::C0, ..ProbeAllowance::default() };
        let (_host, local) = probes_over(&near_limit(), narrow, false);
        assert!(!local.allowance().permits("top_entities"));
    }

    #[test]
    fn checking_probes_are_numbered_apart_and_have_their_own_cap() {
        let allowance = ProbeAllowance { max_probes: 1, ..ProbeAllowance::default() };
        let (_host, local) = probes_over(&near_limit(), allowance, false);
        let tool = ProbeTool::new(Arc::clone(&local)).unwrap();
        let model = call(&tool, &json!({"probe": "host_memory"})).unwrap();
        assert!(model["evidence"].as_str().unwrap().starts_with(MODEL_EVIDENCE));
        assert!(call(&tool, &json!({"probe": "host_memory"})).is_err());
        let guard = local.ledger().begin_checks();
        let check = call(&tool, &json!({"probe": "host_memory"})).unwrap();
        drop(guard);
        assert_eq!(check["evidence"], "check:1");
        assert!(check["evidence"].as_str().unwrap().starts_with(CHECK_EVIDENCE));
        let records = local.ledger().records();
        assert_eq!(records.iter().filter(|record| record.origin == Origin::Check).count(), 1);
        assert_eq!(local.ledger().model_items().len(), 1);
    }

    #[test]
    fn a_tool_with_no_permitted_probe_is_not_built() {
        let none =
            ProbeAllowance { max_class: sysora_probes::CostClass::C0, ..ProbeAllowance::default() };
        let (_host, local) = probes_over(&near_limit(), none, false);
        assert_eq!(local.allowance().permitted().is_empty(), ProbeTool::new(local).is_none());
    }

    #[test]
    fn measures_keep_numbers_under_plain_keys_and_nothing_else() {
        let value = json!({
            "used_percent": 97.5,
            "name": "text is dropped",
            "Bad Key": 4,
            "nested": {"count": 3, "flag": true, "list": [1, 2]},
            "devices": [{"in_flight": 9}]
        });
        let mut out = std::collections::BTreeMap::new();
        flatten("", &value, 0, &mut out);
        let names: Vec<&str> = out.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "devices.0.in_flight",
                "nested.count",
                "nested.list.0",
                "nested.list.1",
                "used_percent"
            ]
        );
    }

    #[test]
    fn arguments_survive_a_round_trip_and_reject_bad_types() {
        let args = ProbeArgs::parse(&json!({"probe": "top_entities", "family": "memory"})).unwrap();
        assert_eq!(ProbeArgs::parse(&args.to_value()).unwrap(), args);
        assert!(ProbeArgs::parse(&json!({"probe": 3})).is_err());
        assert!(ProbeArgs::parse(&json!({"probe": "x", "family": "disk"})).is_err());
    }
}
