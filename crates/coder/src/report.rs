use std::fmt::Write as _;

use serde::Serialize;

use crate::bridge::{Fault, ModelStats};
use crate::compare::TestChange;
use crate::incident::{Incident, IncidentOrigin};
use crate::locate::Location;
use crate::measure::{Measurement, Reliability};
use crate::source::SourceKind;
use crate::testplan::{Runner, TestCommand};
use crate::testrun::ExecutorInfo;
use crate::tools::RunRecord;
use crate::treediff::{ChangedFile, TreeDiff};
use crate::verify::{Assessment, Check, CheckOutcome, Judgement, Proof};

pub const REPORT_SCHEMA: u32 = 1;
pub const MAX_FAILURES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Verified,
    Unverified,
    NoPatch,
    NotVerifiable,
    Cancelled,
}

impl Status {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Unverified => "unverified",
            Self::NoPatch => "no_patch",
            Self::NotVerifiable => "not_verifiable",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    NoTests,
    TestsDoNotRun,
    NoFixFound,
    VerificationFailed,
    VerificationInconclusive,
    AnswerInvalid,
    RepeatedCalls,
    NeedsApproval,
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
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IncidentView {
    pub id: String,
    pub origin: IncidentOrigin,
    pub bytes: usize,
    pub truncated: bool,
}

impl IncidentView {
    pub fn of(incident: &Incident) -> Self {
        Self {
            id: incident.id.clone(),
            origin: incident.origin,
            bytes: incident.text.len(),
            truncated: incident.truncated,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceView {
    pub kind: SourceKind,
    pub commit: Option<String>,
    pub files: usize,
    pub bytes: u64,
    pub skipped_links: usize,
    pub submodules: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CommandView {
    pub id: String,
    pub command: String,
    pub runner: Runner,
    pub source: String,
}

impl CommandView {
    pub fn of(command: &TestCommand) -> Self {
        Self {
            id: command.id.clone(),
            command: command.display(),
            runner: command.runner,
            source: command.source.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MeasurementView {
    pub requested: u32,
    pub executed: u32,
    pub usable: u32,
    pub seed: u64,
    pub reliability: Reliability,
    pub budget_exhausted: bool,
    pub total_ms: u64,
    pub failing: Vec<String>,
    pub flaky: Vec<String>,
    pub passing: usize,
    pub reason: Option<String>,
}

impl MeasurementView {
    pub fn of(measurement: &Measurement) -> Self {
        let clip = |names: Vec<&str>| names.into_iter().take(20).map(str::to_owned).collect();
        Self {
            requested: measurement.requested,
            executed: measurement.executed,
            usable: measurement.usable,
            seed: measurement.seed,
            reliability: measurement.reliability,
            budget_exhausted: measurement.budget_exhausted,
            total_ms: measurement.total_ms,
            failing: clip(measurement.failing()),
            flaky: clip(measurement.flaky()),
            passing: measurement.passing().len(),
            reason: measurement.reason.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct TestsView {
    pub discovered: usize,
    pub command: Option<CommandView>,
    pub executor: ExecutorInfo,
    pub base: Option<MeasurementView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PatchView {
    pub digest: String,
    pub reference: String,
    pub files: Vec<ChangedFile>,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub file: Option<String>,
}

impl PatchView {
    pub fn of(diff: &TreeDiff) -> Self {
        Self {
            digest: diff.digest.clone(),
            reference: diff.reference(),
            files: diff.files.clone(),
            added_lines: diff.added_lines(),
            removed_lines: diff.removed_lines(),
            file: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct VerificationView {
    pub judgement: Judgement,
    pub proof: Proof,
    pub attempts: u32,
    pub checks: Vec<Check>,
    pub fixed: Vec<String>,
    pub reproduced: Vec<String>,
    pub still_failing: Vec<String>,
    pub regressions: Vec<String>,
    pub patched: Option<MeasurementView>,
    pub reproduction: Option<MeasurementView>,
    pub changes: Vec<TestChange>,
}

impl VerificationView {
    pub fn of(assessment: &Assessment, attempts: u32) -> Self {
        Self {
            judgement: assessment.judgement,
            proof: assessment.proof,
            attempts,
            checks: assessment.checks.clone(),
            fixed: assessment.fixed.clone(),
            reproduced: assessment.reproduced.clone(),
            still_failing: assessment.still_failing.clone(),
            regressions: assessment.regressions.clone(),
            patched: assessment.patched.as_ref().map(MeasurementView::of),
            reproduction: assessment.reproduction.as_ref().map(MeasurementView::of),
            changes: assessment
                .comparison
                .as_ref()
                .map(|found| {
                    found
                        .changes
                        .iter()
                        .filter(|change| change.change != crate::compare::Change::Unchanged)
                        .take(40)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SpendView {
    pub steps: u32,
    pub tool_calls: u32,
    pub tokens: u64,
    pub wall_ms: u64,
    pub test_runs: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelView {
    pub calls: u32,
    pub attempts: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cutoffs: u32,
    pub refusals: u32,
    pub fallbacks: u32,
    pub served_by: Option<(String, String)>,
    pub last_fault: Option<Fault>,
}

impl ModelView {
    pub fn of(stats: &ModelStats) -> Self {
        Self {
            calls: stats.calls,
            attempts: stats.attempts,
            input_tokens: stats.input_tokens,
            output_tokens: stats.output_tokens,
            cutoffs: stats.cutoffs,
            refusals: stats.refusals,
            fallbacks: stats.fallbacks,
            served_by: stats.served_by.clone(),
            last_fault: stats.last_fault.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionView {
    pub id: String,
    pub spent: SpendView,
    pub runs: Vec<RunRecord>,
    pub model: ModelView,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Escalation {
    pub reason: Reason,
    pub detail: String,
    pub failures: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Integrity {
    pub base_unchanged: bool,
    pub source_unchanged: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ArtifactNames {
    pub patch: Option<String>,
    pub report: Option<String>,
    pub summary: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub schema: u32,
    pub incident: IncidentView,
    pub status: Status,
    pub verified: bool,
    pub source: SourceView,
    pub location: Location,
    pub tests: TestsView,
    pub patch: Option<PatchView>,
    pub verification: Option<VerificationView>,
    pub explanation: Option<String>,
    pub session: Option<SessionView>,
    pub escalation: Option<Escalation>,
    pub integrity: Integrity,
    pub artifacts: ArtifactNames,
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

impl Report {
    pub fn render(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "Coder report for {}", self.incident.id);
        let headline = match self.status {
            Status::Verified => "VERIFIED: a patch fixes the defect and the tests agree",
            Status::Unverified => "NOT VERIFIED: a patch exists but it did not pass verification",
            Status::NoPatch => "NO PATCH: the session found no change to propose",
            Status::NotVerifiable => {
                "NOT VERIFIABLE: the tests cannot be run, nothing was attempted"
            }
            Status::Cancelled => "CANCELLED: the session was interrupted",
        };
        let _ = writeln!(text, "{headline}");
        if let Some(patch) = &self.patch {
            let _ = writeln!(
                text,
                "Patch {}: {}, {} lines added, {} removed",
                patch.reference,
                plural(patch.files.len(), "file", "files"),
                patch.added_lines,
                patch.removed_lines
            );
            for file in patch.files.iter().take(10) {
                let _ = writeln!(text, "  {} ({:?})", file.path, file.change);
            }
        }
        if let Some(verification) = &self.verification {
            let _ = writeln!(
                text,
                "Verification: {} (proof: {:?})",
                verification.judgement.label(),
                verification.proof
            );
            for check in verification
                .checks
                .iter()
                .filter(|check| check.outcome != CheckOutcome::Pass)
                .take(6)
            {
                let _ =
                    writeln!(text, "  {} {}: {}", check.outcome.label(), check.name, check.detail);
            }
            if !verification.fixed.is_empty() {
                let _ = writeln!(text, "  fixed tests: {}", verification.fixed.join(", "));
            }
            if !verification.reproduced.is_empty() {
                let _ = writeln!(
                    text,
                    "  reproduced by new tests: {}",
                    verification.reproduced.join(", ")
                );
            }
        }
        if let Some(escalation) = &self.escalation {
            let _ = writeln!(text, "Reason: {:?}: {}", escalation.reason, escalation.detail);
            for failure in escalation.failures.iter().take(MAX_FAILURES) {
                let _ = writeln!(text, "  {failure}");
            }
        }
        if let Some(found) = &self.explanation {
            let _ = writeln!(text, "Explanation written by the model (not verified): {found}");
        }
        if let Some(session) = &self.session {
            let _ = writeln!(
                text,
                "Spent: {} steps, {} tool calls, {} tokens, {} test runs, {} ms",
                session.spent.steps,
                session.spent.tool_calls,
                session.spent.tokens,
                session.spent.test_runs,
                session.spent.wall_ms
            );
        }
        let source = match self.integrity.source_unchanged {
            Some(true) => "the original files are byte for byte unchanged",
            Some(false) => "the original files CHANGED, treat this run as failed",
            None => "the original repository was only read",
        };
        let _ = writeln!(
            text,
            "Integrity: {source}; the pristine copy is {}",
            if self.integrity.base_unchanged { "unchanged" } else { "CHANGED" }
        );
        if let Some(file) = &self.artifacts.patch {
            let _ = writeln!(text, "Apply with: git apply {file} (review it first)");
        }
        text
    }
}

pub fn failures_from(checks: &[Check]) -> Vec<String> {
    checks
        .iter()
        .filter(|check| check.outcome != CheckOutcome::Pass)
        .take(MAX_FAILURES)
        .map(|check| format!("{} {}: {}", check.outcome.label(), check.name, check.detail))
        .collect()
}

#[cfg(test)]
pub(crate) mod sample {
    use super::{
        ArtifactNames, IncidentView, Integrity, MeasurementView, PatchView, REPORT_SCHEMA, Report,
        SourceView, Status, TestsView,
    };
    use crate::incident::IncidentOrigin;
    use crate::locate::{LocateStatus, Location};
    use crate::measure::Reliability;
    use crate::source::SourceKind;
    use crate::testrun::ExecutorInfo;
    use crate::treediff::{ChangeKind, ChangedFile};

    pub fn report(explanation: &str) -> Report {
        Report {
            schema: REPORT_SCHEMA,
            incident: IncidentView {
                id: "case-1".to_owned(),
                origin: IncidentOrigin::Description,
                bytes: 10,
                truncated: false,
            },
            status: Status::Verified,
            verified: true,
            source: SourceView {
                kind: SourceKind::Directory,
                commit: None,
                files: 3,
                bytes: 100,
                skipped_links: 0,
                submodules: 0,
            },
            location: Location {
                status: LocateStatus::Found,
                candidates: Vec::new(),
                unresolved_paths: Vec::new(),
                generic_terms: Vec::new(),
                files_seen: 3,
                truncated: false,
            },
            tests: TestsView {
                discovered: 1,
                command: None,
                executor: ExecutorInfo {
                    kind: "rule".to_owned(),
                    tier: None,
                    backend: None,
                    notes: Vec::new(),
                },
                base: Some(MeasurementView {
                    requested: 2,
                    executed: 2,
                    usable: 2,
                    seed: 1,
                    reliability: Reliability::Complete,
                    budget_exhausted: false,
                    total_ms: 4,
                    failing: vec!["suite::a".to_owned()],
                    flaky: Vec::new(),
                    passing: 1,
                    reason: None,
                }),
            },
            patch: Some(PatchView {
                digest: "0".repeat(64),
                reference: "diff:0000000000000000".to_owned(),
                files: vec![ChangedFile {
                    path: "src/a.txt".to_owned(),
                    change: ChangeKind::Modified,
                    mode_changed: false,
                    added_lines: 1,
                    removed_lines: 1,
                }],
                added_lines: 1,
                removed_lines: 1,
                file: None,
            }),
            verification: None,
            explanation: Some(explanation.to_owned()),
            session: None,
            escalation: None,
            integrity: Integrity { base_unchanged: true, source_unchanged: Some(true) },
            artifacts: ArtifactNames::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ArtifactNames, Integrity, Reason, Status};

    #[test]
    fn statuses_and_reasons_serialize_as_stable_snake_case_names() {
        assert_eq!(serde_json::to_string(&Status::NotVerifiable).unwrap(), "\"not_verifiable\"");
        assert_eq!(serde_json::to_string(&Status::NoPatch).unwrap(), "\"no_patch\"");
        assert_eq!(
            serde_json::to_string(&Reason::VerificationInconclusive).unwrap(),
            "\"verification_inconclusive\""
        );
        assert_eq!(Status::Verified.label(), "verified");
        let integrity = Integrity { base_unchanged: true, source_unchanged: None };
        assert_eq!(
            serde_json::to_value(&integrity).unwrap()["source_unchanged"],
            serde_json::Value::Null
        );
        assert_eq!(ArtifactNames::default().patch, None);
    }
}
