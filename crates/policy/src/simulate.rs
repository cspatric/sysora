use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;
use sysora_telemetry::Timestamp;
use sysora_tool::{
    Capability, Grant, Provenance, Registry, RiskClass, Sensitivity, ToolFacts, check_identifier,
};
use thiserror::Error;

use crate::calendar::{DateError, parse_utc};
use crate::decision::Evaluation;
use crate::engine::authorize_with;
use crate::policy::Policy;
use crate::rate::RateLedger;
use crate::request::Request;
use crate::resolve::PathResolver;

pub const MAX_CALLS: usize = 1_000;
pub const MAX_CALL_FILE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Error)]
pub enum SimulationError {
    #[error("the call file is larger than {MAX_CALL_FILE_BYTES} bytes")]
    TooLarge,
    #[error("the call file does not hold calls: {0}")]
    Parse(String),
    #[error("the file holds more than {MAX_CALLS} calls")]
    TooMany,
    #[error("call {index}: `at` is not a time: {error}")]
    At { index: usize, error: DateError },
    #[error(
        "call {index}: the tool `{tool}` is not known here, so say its risk and its data class in the call"
    )]
    UnknownTool { index: usize, tool: String },
    #[error("call {index}: the call says {field} is {given} but the tool is {known}")]
    Contradicts { index: usize, field: &'static str, given: String, known: String },
    #[error("call {index}: {problem}")]
    Invalid { index: usize, problem: String },
}

pub trait FactSource {
    fn facts(&self, tool: &str) -> Option<ToolFacts>;
}

impl FactSource for Registry {
    fn facts(&self, tool: &str) -> Option<ToolFacts> {
        Registry::facts(self, tool)
    }
}

impl FactSource for BTreeMap<String, ToolFacts> {
    fn facts(&self, tool: &str) -> Option<ToolFacts> {
        self.get(tool).copied()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallSpec {
    pub id: Option<String>,
    pub role: String,
    pub tool: String,
    #[serde(default)]
    pub arguments: Value,
    pub risk: Option<RiskClass>,
    pub sensitivity: Option<Sensitivity>,
    pub reversible: Option<bool>,
    pub provenance: Option<Provenance>,
    #[serde(default)]
    pub argument_provenance: BTreeMap<String, Provenance>,
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    pub at: Option<String>,
    #[serde(default)]
    pub approved: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CallList {
    calls: Vec<CallSpec>,
}

pub fn parse_calls(text: &str) -> Result<Vec<CallSpec>, SimulationError> {
    if text.len() > MAX_CALL_FILE_BYTES {
        return Err(SimulationError::TooLarge);
    }
    let value: Value =
        serde_json::from_str(text).map_err(|error| SimulationError::Parse(error.to_string()))?;
    let calls: Vec<CallSpec> = match value {
        Value::Array(_) => serde_json::from_value(value),
        Value::Object(ref map) if map.contains_key("calls") => {
            serde_json::from_value::<CallList>(value).map(|list| list.calls)
        }
        other => serde_json::from_value::<CallSpec>(other).map(|call| vec![call]),
    }
    .map_err(|error| SimulationError::Parse(error.to_string()))?;
    if calls.len() > MAX_CALLS {
        return Err(SimulationError::TooMany);
    }
    Ok(calls)
}

#[derive(Clone, Debug)]
pub struct Simulated {
    pub index: usize,
    pub id: String,
    pub role: String,
    pub tool: String,
    pub at: Timestamp,
    pub evaluation: Evaluation,
    pub notes: Vec<String>,
}

fn contradiction<T: PartialEq + ToString>(
    index: usize,
    field: &'static str,
    given: Option<T>,
    known: &T,
) -> Result<(), SimulationError> {
    match given {
        Some(value) if value != *known => Err(SimulationError::Contradicts {
            index,
            field,
            given: value.to_string(),
            known: known.to_string(),
        }),
        _ => Ok(()),
    }
}

fn resolve_facts(
    index: usize,
    spec: &CallSpec,
    facts: &dyn FactSource,
) -> Result<ToolFacts, SimulationError> {
    if let Some(known) = facts.facts(&spec.tool) {
        contradiction(index, "the risk", spec.risk, &known.risk)?;
        contradiction(index, "the data class", spec.sensitivity, &known.sensitivity)?;
        contradiction(index, "reversible", spec.reversible, &known.reversible)?;
        return Ok(known);
    }
    match (spec.risk, spec.sensitivity) {
        (Some(risk), Some(sensitivity)) => {
            Ok(ToolFacts { risk, sensitivity, reversible: spec.reversible.unwrap_or(false) })
        }
        _ => {
            Err(SimulationError::UnknownTool { index, tool: spec.tool.chars().take(40).collect() })
        }
    }
}

pub fn simulate(
    policy: &Policy,
    calls: &[CallSpec],
    facts: &dyn FactSource,
    resolver: &dyn PathResolver,
    now: Timestamp,
) -> Result<Vec<Simulated>, SimulationError> {
    let mut ledger = RateLedger::new();
    let mut results = Vec::with_capacity(calls.len());
    for (offset, spec) in calls.iter().enumerate() {
        let index = offset + 1;
        let known = resolve_facts(index, spec, facts)?;
        let at = match &spec.at {
            Some(text) => parse_utc(text).map_err(|error| SimulationError::At { index, error })?,
            None => now,
        };
        let id = spec.id.clone().unwrap_or_else(|| format!("call-{index}"));
        if check_identifier(&id).is_err() {
            return Err(SimulationError::Invalid {
                index,
                problem: "the id is not an identifier".to_owned(),
            });
        }
        let grant =
            Grant::new("simulation", &spec.role, spec.capabilities.clone(), RiskClass::Privileged)
                .map_err(|error| SimulationError::Invalid { index, problem: error.to_string() })?;
        let request = Request {
            role: spec.role.clone(),
            tool: spec.tool.clone(),
            risk: known.risk,
            reversible: known.reversible,
            output_sensitivity: known.sensitivity,
            arguments: spec.arguments.clone(),
            argument_provenance: spec.argument_provenance.clone(),
            default_provenance: spec.provenance.unwrap_or(Provenance::ModelGenerated),
            requirements: spec.capabilities.clone(),
            grant,
            at,
            approved: spec.approved,
            canonical: BTreeMap::new(),
        };
        let evaluation = authorize_with(policy, &mut ledger, resolver, request);
        let mut notes =
            vec!["the grant is assumed to cover the capabilities listed in the call".to_owned()];
        if spec.approved {
            notes.push("the call is treated as already approved by a human".to_owned());
        }
        results.push(Simulated {
            index,
            id,
            role: spec.role.clone(),
            tool: spec.tool.clone(),
            at,
            evaluation,
            notes,
        });
    }
    Ok(results)
}
