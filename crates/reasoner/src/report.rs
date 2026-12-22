use std::fmt::Write as _;

use serde::Serialize;
use sysora_audit::CheckRecord;

use crate::bridge::{Fault, Mode, ModelStats};
use crate::context::Omitted;
use crate::diagnosis::{Diagnosis, FalsifierOutcome};
use crate::evidence::clean;
use crate::probes::{Origin, RunRecord, state_name};

pub const REPORT_SCHEMA: u32 = 1;
pub const EXIT_VERIFIED: u8 = 0;
pub const EXIT_ERROR: u8 = 1;
pub const EXIT_ESCALATED: u8 = 3;
pub const EXIT_CANCELLED: u8 = 130;
pub const MAX_TRIED: usize = 40;
pub const MAX_FAILURES: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Verified,
    Escalated,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    BudgetSteps,
    BudgetToolCalls,
    BudgetTokens,
    BudgetWallTime,
    BudgetToolCost,
    ModelUnreachable,
    ModelUnauthorized,
    ModelRefused,
    ModelRejected,
    EgressRefused,
    ContextDoesNotFit,
    AnswerInvalid,
    VerificationFailed,
    VerificationInconclusive,
    RepeatedCalls,
    Undetermined,
    NeedsApproval,
    Internal,
}

impl Reason {
    pub const fn name(self) -> &'static str {
        match self {
            Self::BudgetSteps => "budget_steps",
            Self::BudgetToolCalls => "budget_tool_calls",
            Self::BudgetTokens => "budget_tokens",
            Self::BudgetWallTime => "budget_wall_time",
            Self::BudgetToolCost => "budget_tool_cost",
            Self::ModelUnreachable => "model_unreachable",
            Self::ModelUnauthorized => "model_unauthorized",
            Self::ModelRefused => "model_refused",
            Self::ModelRejected => "model_rejected",
            Self::EgressRefused => "egress_refused",
            Self::ContextDoesNotFit => "context_does_not_fit",
            Self::AnswerInvalid => "answer_invalid",
            Self::VerificationFailed => "verification_failed",
            Self::VerificationInconclusive => "verification_inconclusive",
            Self::RepeatedCalls => "repeated_calls",
            Self::Undetermined => "undetermined",
            Self::NeedsApproval => "needs_approval",
            Self::Internal => "internal",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tried {
    pub call: String,
    pub tool: String,
    pub request: String,
    pub outcome: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Escalation {
    pub reason: Reason,
    pub detail: String,
    pub tried: Vec<Tried>,
    pub failures: Vec<String>,
    pub unverified_diagnosis: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckView {
    pub name: String,
    pub outcome: String,
    pub detail: String,
}

impl From<&CheckRecord> for CheckView {
    fn from(check: &CheckRecord) -> Self {
        Self {
            name: check.name.clone(),
            outcome: check.outcome.clone(),
            detail: check.detail.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VerificationSummary {
    pub verdict: String,
    pub attempts: u32,
    pub claims_total: usize,
    pub claims_unsupported: usize,
    pub checks: Vec<CheckView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProbeSummary {
    pub id: String,
    pub origin: &'static str,
    pub probe: String,
    pub target: Option<String>,
    pub state: &'static str,
    pub cost: &'static str,
    pub elapsed_micros: u64,
    pub cpu_micros: u64,
}

impl From<&RunRecord> for ProbeSummary {
    fn from(record: &RunRecord) -> Self {
        Self {
            id: record.id.clone(),
            origin: match record.origin {
                Origin::Model => "model",
                Origin::Check => "check",
            },
            probe: record.probe.clone(),
            target: record.target.clone(),
            state: state_name(record.state),
            cost: crate::probes::cost_name(record.cost),
            elapsed_micros: record.elapsed_micros,
            cpu_micros: record.cpu_micros,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Spend {
    pub steps: u32,
    pub tool_calls: u32,
    pub tokens: u64,
    pub wall_ms: u64,
    pub model_probes: u32,
    pub check_probes: u32,
    pub probe_cpu_micros: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ModelSummary {
    pub mode: Option<&'static str>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub calls: u32,
    pub attempts: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cutoffs: u32,
    pub refusals: u32,
    pub fallbacks: u32,
    pub protocol_violations: u32,
    pub truncated_replies: u32,
    pub last_fault: Option<Fault>,
}

impl ModelSummary {
    pub fn of(stats: &ModelStats, mode: Option<Mode>) -> Self {
        Self {
            mode: mode.map(Mode::name),
            provider: stats.served_by.as_ref().map(|served| served.0.clone()),
            model: stats.served_by.as_ref().map(|served| served.1.clone()),
            calls: stats.calls,
            attempts: stats.attempts,
            input_tokens: stats.input_tokens,
            output_tokens: stats.output_tokens,
            cutoffs: stats.cutoffs,
            refusals: stats.refusals,
            fallbacks: stats.fallbacks,
            protocol_violations: stats.protocol_violations,
            truncated_replies: stats.truncated_replies,
            last_fault: stats.last_fault.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ContextSummary {
    pub estimated_tokens: u64,
    pub budget_tokens: u32,
    pub redactions: u64,
    pub omitted: Omitted,
    pub evidence_ids: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub schema: u32,
    pub case_id: String,
    pub session: String,
    pub status: Status,
    pub verified: bool,
    pub diagnosis: Option<Diagnosis>,
    pub verification: Option<VerificationSummary>,
    pub escalation: Option<Escalation>,
    pub probes: Vec<ProbeSummary>,
    pub spent: Spend,
    pub model: ModelSummary,
    pub context: ContextSummary,
}

impl Report {
    pub const fn exit_code(&self) -> u8 {
        match self.status {
            Status::Verified => EXIT_VERIFIED,
            Status::Escalated => EXIT_ESCALATED,
            Status::Cancelled => EXIT_CANCELLED,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    fn headline(&self, text: &mut String) {
        match (&self.status, &self.escalation) {
            (Status::Verified, _) => {
                let confidence =
                    self.diagnosis.as_ref().map_or("", |diagnosis| diagnosis.confidence.as_str());
                let _ = writeln!(
                    text,
                    "case {}: verified diagnosis, confidence {confidence}",
                    self.case_id
                );
            }
            (Status::Cancelled, _) => {
                let _ =
                    writeln!(text, "case {}: cancelled, no diagnosis was produced", self.case_id);
            }
            (Status::Escalated, Some(escalation)) => {
                let _ = writeln!(
                    text,
                    "case {}: escalated to a person ({}), this is not a verified diagnosis",
                    self.case_id,
                    escalation.reason.name()
                );
                let _ = writeln!(text, "why: {}", escalation.detail);
            }
            (Status::Escalated, None) => {
                let _ = writeln!(text, "case {}: escalated to a person", self.case_id);
            }
        }
    }

    fn diagnosis_text(&self, diagnosis: &Diagnosis, text: &mut String) {
        let label = if self.verified { "summary" } else { "unverified summary" };
        let _ = writeln!(text, "{label}: {}", diagnosis.summary);
        for hypothesis in &diagnosis.hypotheses {
            let _ = writeln!(
                text,
                "  {}. {} belief {:.2} (stated {:.2}): {}",
                hypothesis.rank,
                hypothesis.mechanism.as_str(),
                hypothesis.belief,
                hypothesis.stated_belief,
                hypothesis.explanation
            );
            if !hypothesis.supporting.is_empty() {
                let _ = writeln!(text, "     supported by {}", hypothesis.supporting.join(", "));
            }
            if !hypothesis.contradicting.is_empty() {
                let _ =
                    writeln!(text, "     contradicted by {}", hypothesis.contradicting.join(", "));
            }
            for falsifier in &hypothesis.falsifiers {
                let outcome = match &falsifier.outcome {
                    FalsifierOutcome::NotRun(reason) => format!("not run ({reason})"),
                    other => other.name().to_owned(),
                };
                let cited = falsifier.evidence.as_ref().map(|id| format!(" [{id}]"));
                let _ = writeln!(
                    text,
                    "     probe {} for {}: {outcome}{}",
                    falsifier.probe,
                    crate::evidence::fact_name(falsifier.fact),
                    cited.unwrap_or_default()
                );
            }
        }
        if !diagnosis.unknowns.is_empty() {
            let _ = writeln!(text, "unknown: {}", diagnosis.unknowns.join("; "));
        }
        if !diagnosis.not_examined.is_empty() {
            let _ = writeln!(text, "not examined: {}", diagnosis.not_examined.join("; "));
        }
    }

    fn checks_text(&self, text: &mut String) {
        if let Some(verification) = &self.verification {
            let _ = writeln!(
                text,
                "verification: {} after {} attempt(s), {} of {} claims unsupported",
                verification.verdict,
                verification.attempts,
                verification.claims_unsupported,
                verification.claims_total
            );
            for check in verification.checks.iter().filter(|check| check.outcome != "pass") {
                let _ = writeln!(text, "  {} {}: {}", check.outcome, check.name, check.detail);
            }
        }
        if let Some(escalation) = &self.escalation {
            for failure in &escalation.failures {
                let _ = writeln!(text, "failure: {failure}");
            }
            if !escalation.tried.is_empty() {
                let _ = writeln!(text, "tried:");
                for tried in &escalation.tried {
                    let _ =
                        writeln!(text, "  {} {} -> {}", tried.tool, tried.request, tried.outcome);
                }
            }
        }
    }

    pub fn to_text(&self) -> String {
        let mut text = String::new();
        self.headline(&mut text);
        if let Some(diagnosis) = &self.diagnosis {
            self.diagnosis_text(diagnosis, &mut text);
        }
        self.checks_text(&mut text);
        let _ = writeln!(
            text,
            "spent: {} steps, {} tool calls, {} tokens, {} ms, {} probes ({} to check), {} us of probe CPU",
            self.spent.steps,
            self.spent.tool_calls,
            self.spent.tokens,
            self.spent.wall_ms,
            self.spent.model_probes + self.spent.check_probes,
            self.spent.check_probes,
            self.spent.probe_cpu_micros
        );
        let _ = writeln!(
            text,
            "model: {} through {} calls, {} cutoffs, {} refusals, {} fallbacks",
            self.model.mode.unwrap_or("unknown mode"),
            self.model.calls,
            self.model.cutoffs,
            self.model.refusals,
            self.model.fallbacks
        );
        text
    }
}

pub fn brief(text: &str) -> String {
    clean(text, 160)
}

#[cfg(test)]
mod tests {
    use super::{Reason, Report, Status};

    #[test]
    fn exit_codes_are_distinct_for_verified_escalated_and_cancelled() {
        let mut report = super::tests_support::report(Status::Verified);
        assert_eq!(report.exit_code(), 0);
        report.status = Status::Escalated;
        assert_eq!(report.exit_code(), 3);
        report.status = Status::Cancelled;
        assert_eq!(report.exit_code(), 130);
    }

    #[test]
    fn an_escalation_never_reads_as_a_verified_diagnosis() {
        let mut report: Report = super::tests_support::report(Status::Escalated);
        report.escalation = Some(super::Escalation {
            reason: Reason::VerificationFailed,
            detail: "the probe contradicted the leading hypothesis".to_owned(),
            tried: Vec::new(),
            failures: vec!["cgroup_stats shows cgroup_memory_events: opposite".to_owned()],
            unverified_diagnosis: true,
        });
        let text = report.to_text();
        assert!(text.contains("escalated to a person (verification_failed)"));
        assert!(text.contains("not a verified diagnosis"));
        assert!(!text.contains("verified diagnosis, confidence"));
        assert!(report.to_json().contains("\"verified\": false"));
    }
}

#[cfg(test)]
mod tests_support {
    use super::{ContextSummary, ModelSummary, REPORT_SCHEMA, Report, Spend, Status};

    pub fn report(status: Status) -> Report {
        Report {
            schema: REPORT_SCHEMA,
            case_id: "incident-1".to_owned(),
            session: "reason-incident-1".to_owned(),
            status,
            verified: status == Status::Verified,
            diagnosis: None,
            verification: None,
            escalation: None,
            probes: Vec::new(),
            spent: Spend::default(),
            model: ModelSummary::default(),
            context: ContextSummary::default(),
        }
    }
}
