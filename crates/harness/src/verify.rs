use serde::Deserialize;
use serde_json::Value;
use sysora_audit::CheckRecord;

use crate::session::{State, ToolResult};

pub const MAX_ANSWER_BYTES: usize = 4000;
pub const MAX_CITATIONS: usize = 16;
pub const MAX_CLAIMS: usize = 8;
pub const MAX_PROBES: usize = 4;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Expect {
    pub equals: Option<Value>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Expect {
    pub fn holds(&self, value: &Value) -> bool {
        if let Some(expected) = &self.equals
            && expected != value
        {
            return false;
        }
        if self.min.is_some() || self.max.is_some() {
            let Some(number) = value.as_f64() else {
                return false;
            };
            if self.min.is_some_and(|min| number < min) || self.max.is_some_and(|max| number > max)
            {
                return false;
            }
        }
        self.equals.is_some() || self.min.is_some() || self.max.is_some()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Claim {
    pub call: String,
    pub pointer: String,
    #[serde(flatten)]
    pub expect: Expect,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Probe {
    pub tool: String,
    pub arguments: Value,
    pub pointer: String,
    #[serde(flatten)]
    pub expect: Expect,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub answer: String,
    #[serde(default)]
    pub citations: Vec<String>,
    #[serde(default)]
    pub claims: Vec<Claim>,
    #[serde(default)]
    pub probes: Vec<Probe>,
}

pub fn parse_answer(arguments: &Value) -> Result<Answer, String> {
    let answer: Answer = serde_json::from_value(arguments.clone())
        .map_err(|_| "the finish call does not match its schema".to_owned())?;
    if answer.answer.trim().is_empty() || answer.answer.len() > MAX_ANSWER_BYTES {
        return Err("the answer must be 1 to 4000 bytes".to_owned());
    }
    if answer.citations.len() > MAX_CITATIONS
        || answer.claims.len() > MAX_CLAIMS
        || answer.probes.len() > MAX_PROBES
    {
        return Err("the answer carries more citations, claims or probes than allowed".to_owned());
    }
    Ok(answer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    Inconclusive,
}

impl Verdict {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Inconclusive => "inconclusive",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verification {
    pub verdict: Verdict,
    pub checks: Vec<CheckRecord>,
}

pub trait ProbeRunner {
    fn run(&self, tool: &str, arguments: &Value) -> Result<Value, String>;
}

pub trait Verifier: Send + Sync {
    fn verify(&self, answer: &Answer, state: &State, probes: &dyn ProbeRunner) -> Verification;
}

#[derive(Clone, Copy, Debug)]
pub struct PipelineV1 {
    pub require_citations: bool,
}

impl Default for PipelineV1 {
    fn default() -> Self {
        Self { require_citations: true }
    }
}

impl Verifier for PipelineV1 {
    fn verify(&self, answer: &Answer, state: &State, probes: &dyn ProbeRunner) -> Verification {
        let mut checks = Vec::new();
        let mut fail = false;
        let mut inconclusive = false;
        checks.push(CheckRecord::new("schema", "pass", "the answer fits its schema"));
        if self.require_citations && answer.citations.is_empty() {
            fail = true;
            checks.push(CheckRecord::new("citations", "fail", "the answer cites no evidence"));
        }
        for citation in &answer.citations {
            if state.evidence.contains(citation) {
                checks.push(CheckRecord::new("citation", "pass", citation));
            } else {
                fail = true;
                checks.push(CheckRecord::new(
                    "citation",
                    "fail",
                    "a cited reference was never observed",
                ));
            }
        }
        for claim in &answer.claims {
            let outcome = match state.results.get(&claim.call) {
                Some((_, ToolResult::Ok { value, .. })) => match value.pointer(&claim.pointer) {
                    Some(found) if claim.expect.holds(found) => {
                        ("pass", "the recorded value matches")
                    }
                    Some(_) => ("fail", "the recorded value does not match the claim"),
                    None => ("fail", "the pointer does not resolve in the recorded result"),
                },
                _ => ("fail", "the claim names a call without a recorded result"),
            };
            fail |= outcome.0 == "fail";
            checks.push(CheckRecord::new("claim", outcome.0, outcome.1));
        }
        for probe in &answer.probes {
            match probes.run(&probe.tool, &probe.arguments) {
                Ok(value) => match value.pointer(&probe.pointer) {
                    Some(found) if probe.expect.holds(found) => {
                        checks.push(CheckRecord::new("probe", "pass", &probe.tool));
                    }
                    _ => {
                        fail = true;
                        checks.push(CheckRecord::new("probe", "fail", &probe.tool));
                    }
                },
                Err(reason) => {
                    inconclusive = true;
                    checks.push(CheckRecord::new("probe", "inconclusive", &reason));
                }
            }
        }
        let verdict = if fail {
            Verdict::Fail
        } else if inconclusive {
            Verdict::Inconclusive
        } else {
            Verdict::Pass
        };
        Verification { verdict, checks }
    }
}
