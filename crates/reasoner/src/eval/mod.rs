mod investigate;
mod key;
mod lab;
mod replay;
mod score;
mod trace;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use serde::Serialize;
use sysora_audit::{Actor, AuditConfig, SyncMode, Writer};
use sysora_cognition::{CaseFile, Mechanism, StopReason};
use sysora_harness::SessionStore;
use sysora_probes::CostClass;
use sysora_provider::{Cancel, Gateway};
use sysora_redact::PrivacySettings;
use sysora_telemetry::Timestamp;
use sysora_tool::{CancelToken, SystemClock};

pub use investigate::{CheapestFirst, VirtualCpu, investigate, shipping};
pub use key::{AnswerKey, BUILTIN, KEY_SCHEMA, KeyEntry};
pub use lab::{
    Condition, Fault, Finding, LabRun, MAX_RUNS, TIMELINE_SCHEMA, run_directories, runs_in,
};
pub use replay::{Replay, replay_host};
pub use score::{
    Answer, CaseResult, EVAL_SCHEMA, Kind, Tally, Verdict, judge, probe_cost, tally,
    unsupported_claims,
};
pub use trace::Recording;

use crate::context::redactor;
use crate::driver::{Environment, ModelHandle, Reasoner, default_engine};
use crate::error::ReasonerError;
use crate::report::{Report, Status};
use crate::role::Role;
use crate::snapshot::Materialized;

pub const ARM_RAW: &str = "raw_case_dump";
pub const ARM_CHEAPEST: &str = "cheapest_first";
pub const ARM_REASONER: &str = "reasoner";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub run: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ArmReport {
    pub name: &'static str,
    pub description: &'static str,
    pub ran: bool,
    pub note: Option<String>,
    pub groups: BTreeMap<String, Tally>,
    pub results: Vec<CaseResult>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scorecard {
    pub schema: u32,
    pub runs: usize,
    pub cases: usize,
    pub skipped: Vec<Skipped>,
    pub arms: Vec<ArmReport>,
}

#[derive(Debug)]
pub struct ModelArm {
    pub gateway: Arc<Gateway>,
    pub role: Role,
}

struct Prepared<'a> {
    run: &'a LabRun,
    labs: Vec<String>,
    accept: Vec<Mechanism>,
    kind: Kind,
    replay: Replay,
    trigger: String,
}

fn prepare<'a>(run: &'a LabRun, key: &AnswerKey) -> Result<Prepared<'a>, String> {
    let mut entries = Vec::new();
    for fault in &run.faults {
        let Some(entry) = key.get(&fault.mechanism) else {
            return Err("the answer key has no entry for the fault of this run".to_owned());
        };
        entries.push(entry);
    }
    let Some(finding) = run.trigger() else {
        let reason = if run.is_control() {
            "the run raised no finding outside its known conditions, so nothing would be escalated"
        } else {
            "no finding that the timeline attributes to the fault was raised, so no investigation would open"
        };
        return Err(reason.to_owned());
    };
    let mut accept: Vec<Mechanism> =
        entries.iter().flat_map(|entry| entry.accept.iter().copied()).collect();
    accept.dedup();
    Ok(Prepared {
        run,
        labs: run.faults.iter().map(|fault| fault.mechanism.clone()).collect(),
        accept,
        kind: Kind::of(&entries),
        replay: replay_host(&run.recording, finding),
        trigger: finding.domain.clone(),
    })
}

fn unresolved(case: &CaseFile) -> &'static str {
    if case.leading == Mechanism::Undetermined {
        "undetermined"
    } else {
        case.stop.map_or("not_stopped", StopReason::as_str)
    }
}

fn baseline(prepared: &Prepared<'_>, case: &CaseFile) -> CaseResult {
    let resolved =
        case.stop == Some(StopReason::Confident) && case.leading != Mechanism::Undetermined;
    let answer =
        if resolved { Answer::of(case.leading, case.leading_belief) } else { Answer::abstained() };
    CaseResult {
        run: prepared.run.name.clone(),
        lab: prepared.labs.clone(),
        kind: prepared.kind,
        verdict: judge(&prepared.accept, &answer),
        answer,
        probes: case.probes.len(),
        probe_cost: probe_cost(case),
        unsupported_claims: if resolved { unsupported_claims(case) } else { 0 },
        escalated: !resolved,
        note: (!resolved).then(|| unresolved(case).to_owned()),
    }
}

fn class_weight(name: &str) -> f64 {
    serde_json::from_value::<CostClass>(serde_json::Value::String(name.to_owned()))
        .map_or(0.0, CostClass::weight)
}

fn reasoned(prepared: &Prepared<'_>, outcome: Result<Report, ReasonerError>) -> CaseResult {
    let mut result = CaseResult {
        run: prepared.run.name.clone(),
        lab: prepared.labs.clone(),
        kind: prepared.kind,
        answer: Answer::abstained(),
        verdict: Verdict::Missed,
        probes: 0,
        probe_cost: 0.0,
        unsupported_claims: 0,
        escalated: false,
        note: None,
    };
    match outcome {
        Ok(report) => {
            result.probes = report.probes.len();
            result.probe_cost = report.probes.iter().map(|probe| class_weight(probe.cost)).sum();
            result.unsupported_claims =
                report.verification.as_ref().map_or(0, |check| check.claims_unsupported);
            if report.status == Status::Verified {
                if let Some(leading) = report.diagnosis.as_ref().and_then(|d| d.leading()) {
                    result.answer = Answer::of(leading.mechanism, leading.belief);
                }
            } else {
                result.escalated = true;
                result.note = report
                    .escalation
                    .as_ref()
                    .map(|escalation| escalation.reason.name().to_owned());
            }
        }
        Err(error) => {
            result.escalated = true;
            result.note = Some(error.to_string());
        }
    }
    result.verdict = judge(&prepared.accept, &result.answer);
    result
}

fn model_case(
    arm: &ModelArm,
    case: &CaseFile,
    host: &Materialized,
) -> Result<Report, ReasonerError> {
    let directory = tempfile::tempdir().map_err(|error| ReasonerError::Host(error.to_string()))?;
    let at = Timestamp::now();
    let config = AuditConfig { sync: SyncMode::Never, ..AuditConfig::default() };
    let (writer, _key) =
        Writer::initialize(&directory.path().join("audit"), &config, at, &Actor::system("eval"))
            .map_err(|error| ReasonerError::Session(error.to_string()))?;
    let environment = Environment {
        engine: default_engine(&arm.role, at)?,
        audit: writer,
        store: SessionStore::new(directory.path().join("sessions")).without_sync(),
        clock: Arc::new(SystemClock),
        redactor: redactor(&PrivacySettings::default())
            .map_err(|error| ReasonerError::Policy(error.to_string()))?,
    };
    let model = ModelHandle::connect(&arm.gateway, &arm.role, &Cancel::new())?;
    let reasoner = Reasoner::new(arm.role.clone(), environment, model)?;
    reasoner.run(case, host.runner(), Box::new(VirtualCpu::default()), &CancelToken::new())
}

fn arm(
    name: &'static str,
    description: &'static str,
    ran: bool,
    note: Option<String>,
    results: Vec<CaseResult>,
) -> ArmReport {
    ArmReport { name, description, ran, note, groups: tally(&results), results }
}

#[derive(Debug)]
pub struct Evaluator<'a> {
    key: &'a AnswerKey,
    model: Option<&'a ModelArm>,
    runs: usize,
    skipped: Vec<Skipped>,
    raw: Vec<CaseResult>,
    cheapest: Vec<CaseResult>,
    reasoner: Vec<CaseResult>,
}

impl<'a> Evaluator<'a> {
    pub fn new(key: &'a AnswerKey, model: Option<&'a ModelArm>) -> Result<Self, ReasonerError> {
        if let Some(arm) = model {
            ModelHandle::connect(&arm.gateway, &arm.role, &Cancel::new())?;
        }
        Ok(Self {
            key,
            model,
            runs: 0,
            skipped: Vec::new(),
            raw: Vec::new(),
            cheapest: Vec::new(),
            reasoner: Vec::new(),
        })
    }

    pub fn add(&mut self, run: &LabRun) -> Result<(), ReasonerError> {
        self.runs += 1;
        let prepared = match prepare(run, self.key) {
            Ok(prepared) => prepared,
            Err(reason) => {
                self.skipped.push(Skipped { run: run.name.clone(), reason });
                return Ok(());
            }
        };
        let host = prepared
            .replay
            .snapshot
            .materialize()
            .map_err(|error| ReasonerError::Host(error.to_string()))?;
        let id = format!("{}-eval", run.name);
        let lead = investigate(&host, shipping(), &prepared.replay, &id, &prepared.trigger);
        let cheap =
            investigate(&host, Box::new(CheapestFirst), &prepared.replay, &id, &prepared.trigger);
        self.raw.push(baseline(&prepared, &lead));
        self.cheapest.push(baseline(&prepared, &cheap));
        if let Some(arm) = self.model {
            self.reasoner.push(reasoned(&prepared, model_case(arm, &lead, &host)));
        }
        Ok(())
    }

    pub fn finish(self) -> Scorecard {
        let ran_model = self.model.is_some();
        let model_note = (!ran_model).then(|| {
            "not run: no provider was given, so no model was called (pass --provider NAME)"
                .to_owned()
        });
        Scorecard {
            schema: EVAL_SCHEMA,
            runs: self.runs,
            cases: self.raw.len(),
            skipped: self.skipped,
            arms: vec![
                arm(
                    ARM_RAW,
                    "the case file of the shipping policy as it stands: its leading hypothesis is the answer when the investigation stopped confident, and an escalation when it did not",
                    true,
                    None,
                    self.raw,
                ),
                arm(
                    ARM_CHEAPEST,
                    "the same, with an investigation that always runs the cheapest probe first",
                    true,
                    None,
                    self.cheapest,
                ),
                arm(
                    ARM_REASONER,
                    "the Reasoner on the case file of the shipping policy, probes on the replayed host",
                    ran_model,
                    model_note,
                    self.reasoner,
                ),
            ],
        }
    }
}

pub fn evaluate(
    runs: &[LabRun],
    key: &AnswerKey,
    model: Option<&ModelArm>,
) -> Result<Scorecard, ReasonerError> {
    let mut evaluator = Evaluator::new(key, model)?;
    for run in runs {
        evaluator.add(run)?;
    }
    Ok(evaluator.finish())
}

fn row(out: &mut String, name: &str, tally: &Tally) {
    let _ = writeln!(
        out,
        "  {name:<20} {:>5} {:>7} {:>5} {:>6} {:>9} {:>9} {:>11} {:>6} {:>6.0}",
        tally.cases,
        tally.correct,
        tally.wrong,
        tally.missed,
        tally.abstained,
        tally.escalated,
        tally.unsupported_claims,
        tally.probes,
        tally.probe_cost
    );
}

impl Scorecard {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_owned())
    }

    pub fn to_text(&self) -> String {
        let mut out = format!(
            "evaluation on Lab recordings: {} runs, {} investigated, {} skipped\n",
            self.runs,
            self.cases,
            self.skipped.len()
        );
        for item in self.skipped.iter().take(12) {
            let _ = writeln!(out, "  skipped {}: {}", item.run, item.reason);
        }
        for arm in &self.arms {
            let _ = writeln!(out, "\narm {}: {}", arm.name, arm.description);
            if !arm.ran {
                let _ = writeln!(out, "  {}", arm.note.as_deref().unwrap_or("not run"));
                continue;
            }
            let _ = writeln!(
                out,
                "  {:<20} {:>5} {:>7} {:>5} {:>6} {:>9} {:>9} {:>11} {:>6} {:>6}",
                "group",
                "cases",
                "correct",
                "wrong",
                "missed",
                "abstained",
                "escalated",
                "unsupported",
                "probes",
                "cost"
            );
            for kind in Kind::ALL {
                if let Some(tally) = arm.groups.get(kind.name()) {
                    row(&mut out, kind.name(), tally);
                }
            }
            if let Some(tally) = arm.groups.get("all") {
                row(&mut out, "all", tally);
            }
        }
        out
    }
}
