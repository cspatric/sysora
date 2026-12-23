use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use sysora_audit::CheckRecord;
use sysora_code::{
    ApplyOptions, FileKind, FilePatch, Patch, apply_patch, is_test_path, parse_patch,
};
use sysora_harness::{
    Answer, PipelineV1, ProbeRunner, State, Verdict as HarnessVerdict, Verification, Verifier,
};

use crate::compare::{Change, Comparison, TestChange, compare};
use crate::error::CoderError;
use crate::fingerprint::{TreeDigest, digest_tree};
use crate::measure::{MeasureOptions, Measurement, Reliability, Verdict, measure};
use crate::review::{Review, Severity, review_diff};
use crate::testplan::TestCommand;
use crate::testrun::RunStatus;
use crate::tools::Shared;
use crate::treediff::TreeDiff;
use crate::util::clip;
use crate::workspace::RunTree;

const MAX_LISTED: usize = 5;
const DETAIL_BYTES: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Judgement {
    Verified,
    Rejected,
    Inconclusive,
}

impl Judgement {
    pub fn label(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Rejected => "rejected",
            Self::Inconclusive => "inconclusive",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Pass,
    Fail,
    Inconclusive,
}

impl CheckOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Inconclusive => "inconclusive",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub outcome: CheckOutcome,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Proof {
    None,
    FixedFailingTests,
    ReproductionTest,
}

#[derive(Clone, Debug, Serialize)]
pub struct Assessment {
    pub judgement: Judgement,
    pub proof: Proof,
    pub checks: Vec<Check>,
    pub diff: TreeDiff,
    pub review: Option<Review>,
    pub patched: Option<Measurement>,
    pub comparison: Option<Comparison>,
    pub reproduction: Option<Measurement>,
    pub fixed: Vec<String>,
    pub reproduced: Vec<String>,
    pub still_failing: Vec<String>,
    pub regressions: Vec<String>,
}

impl Assessment {
    fn new(diff: TreeDiff) -> Self {
        Self {
            judgement: Judgement::Rejected,
            proof: Proof::None,
            checks: Vec::new(),
            diff,
            review: None,
            patched: None,
            comparison: None,
            reproduction: None,
            fixed: Vec::new(),
            reproduced: Vec::new(),
            still_failing: Vec::new(),
            regressions: Vec::new(),
        }
    }

    fn note(&mut self, name: &str, outcome: CheckOutcome, detail: &str) {
        self.checks.push(Check {
            name: name.to_owned(),
            outcome,
            detail: clip(detail, DETAIL_BYTES),
        });
    }

    fn pass(&mut self, name: &str, detail: &str) {
        self.note(name, CheckOutcome::Pass, detail);
    }

    fn fail(&mut self, name: &str, detail: &str) {
        self.note(name, CheckOutcome::Fail, detail);
    }

    fn unknown(&mut self, name: &str, detail: &str) {
        self.note(name, CheckOutcome::Inconclusive, detail);
    }
}

enum Flow {
    Go,
    Stop(Judgement),
}

fn listed(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(MAX_LISTED).map(String::as_str).collect();
    let more = names.len().saturating_sub(MAX_LISTED);
    if more == 0 { shown.join(", ") } else { format!("{} and {more} more", shown.join(", ")) }
}

#[derive(Debug)]
pub struct JudgeParts {
    pub shared: Arc<Shared>,
    pub command: TestCommand,
    pub base: Measurement,
    pub budget: Duration,
}

#[derive(Debug)]
pub struct Judge {
    shared: Arc<Shared>,
    command: TestCommand,
    base: Measurement,
    budget: Duration,
    cache: Mutex<Option<Arc<Assessment>>>,
}

impl Judge {
    pub fn new(parts: JudgeParts) -> Self {
        Self {
            shared: parts.shared,
            command: parts.command,
            base: parts.base,
            budget: parts.budget,
            cache: Mutex::new(None),
        }
    }

    pub fn base(&self) -> &Measurement {
        &self.base
    }

    pub fn assess(&self) -> Result<Arc<Assessment>, CoderError> {
        let (diff, edited) = {
            let _edits = self.shared.edit_guard();
            (self.shared.diff()?, self.shared.workspace.current_digest()?)
        };
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = cache.as_ref()
            && held.diff.digest == diff.digest
        {
            return Ok(Arc::clone(held));
        }
        let mut assessment = Assessment::new(diff);
        assessment.judgement = self.evaluate(&mut assessment, &edited)?;
        let shared = Arc::new(assessment);
        *cache = Some(Arc::clone(&shared));
        Ok(shared)
    }

    fn options(&self) -> MeasureOptions {
        MeasureOptions {
            repetitions: self.base.executed.max(1),
            seed: self.base.seed,
            budget: self.budget,
        }
    }

    fn evaluate(
        &self,
        assessment: &mut Assessment,
        edited: &TreeDigest,
    ) -> Result<Judgement, CoderError> {
        if let Flow::Stop(done) = self.inspect(assessment)? {
            return Ok(done);
        }
        let patch = parse_patch(&assessment.diff.patch, &self.shared.patch_limits)?;
        let fresh = self.shared.workspace.fresh_copy_of_base()?;
        if let Flow::Stop(done) = self.rebuild(&patch, &fresh, edited, assessment)? {
            return Ok(done);
        }
        if self.base.reliability == Reliability::Unusable {
            let reason = self.base.reason.as_deref().unwrap_or("no run gave a result");
            assessment.unknown("base", &format!("the tests did not run on the original: {reason}"));
            return Ok(Judgement::Inconclusive);
        }
        let options = self.options();
        let patched = measure(&*self.shared.executor, &fresh, &self.command, &options);
        drop(fresh);
        if let Flow::Stop(done) = self.compare_runs(patched, assessment) {
            return Ok(done);
        }
        self.prove(&patch, assessment, &options)
    }

    fn inspect(&self, assessment: &mut Assessment) -> Result<Flow, CoderError> {
        if assessment.diff.is_empty() {
            assessment.fail("change", "the working copy does not differ from the original");
            return Ok(Flow::Stop(Judgement::Rejected));
        }
        if !assessment.diff.unsupported.is_empty() {
            for note in assessment.diff.unsupported.clone().iter().take(MAX_LISTED) {
                assessment.fail("change", note);
            }
            return Ok(Flow::Stop(Judgement::Rejected));
        }
        let found = review_diff(&assessment.diff, &self.shared.patch_limits, &self.shared.review)?;
        let mut blocked = false;
        for finding in &found.findings {
            let text = self.shared.safe(&finding.describe(), DETAIL_BYTES);
            if finding.severity == Severity::Block {
                blocked = true;
                assessment.fail("review", &text);
            } else {
                assessment.pass("review", &format!("warning: {text}"));
            }
        }
        if !blocked {
            assessment.pass(
                "review",
                &format!(
                    "{} files, {} lines added, {} removed, no blocking finding",
                    found.files, found.added_lines, found.removed_lines
                ),
            );
        }
        assessment.review = Some(found);
        Ok(if blocked { Flow::Stop(Judgement::Rejected) } else { Flow::Go })
    }

    fn rebuild(
        &self,
        patch: &Patch,
        fresh: &RunTree,
        edited: &TreeDigest,
        assessment: &mut Assessment,
    ) -> Result<Flow, CoderError> {
        let options = ApplyOptions {
            dry_run: false,
            reverse: false,
            max_offset: 0,
            limits: self.shared.patch_limits.clone(),
        };
        if let Err(error) = apply_patch(patch, fresh.root(), &options) {
            assessment.fail(
                "applies",
                &format!("the patch does not apply to a clean copy of the original: {error}"),
            );
            return Ok(Flow::Stop(Judgement::Rejected));
        }
        let rebuilt = digest_tree(fresh.root(), &|_| false, self.shared.workspace.limits())?;
        if rebuilt != *edited {
            assessment.fail(
                "applies",
                "the patch does not recreate the edited files exactly when applied to the original",
            );
            return Ok(Flow::Stop(Judgement::Rejected));
        }
        assessment.pass(
            "applies",
            "the patch applies to a clean copy of the original and recreates the edited files exactly",
        );
        Ok(Flow::Go)
    }

    fn compare_runs(&self, patched: Measurement, assessment: &mut Assessment) -> Flow {
        if patched.reliability == Reliability::Unusable {
            let infrastructure =
                patched.runs.iter().all(|run| run.status == RunStatus::NotRunnable);
            let reason = patched.reason.as_deref().unwrap_or("no run gave a result");
            let tail = patched.sample.as_ref().map(|run| run.tail.as_str()).unwrap_or_default();
            let detail =
                self.shared.safe(&format!("{reason} {}", clip(tail.trim(), 240)), DETAIL_BYTES);
            assessment.patched = Some(patched);
            if infrastructure {
                assessment.unknown("tests", &format!("the tests could not run: {detail}"));
                return Flow::Stop(Judgement::Inconclusive);
            }
            assessment.fail("tests", &format!("the tests no longer run with the patch: {detail}"));
            return Flow::Stop(Judgement::Rejected);
        }
        let comparison = compare(&self.base, &patched);
        assessment.patched = Some(patched);
        if !comparison.comparable {
            let note = comparison.note.as_deref().unwrap_or("the runs are not comparable");
            assessment.unknown("tests", note);
            assessment.comparison = Some(comparison);
            return Flow::Stop(Judgement::Inconclusive);
        }
        assessment.fixed = names_of(&comparison.fixed());
        assessment.still_failing = names_of(&comparison.still_failing());
        let blocking: Vec<TestChange> = comparison.blocking().into_iter().cloned().collect();
        assessment.comparison = Some(comparison);
        for found in &blocking {
            let text = self
                .shared
                .safe(&format!("{} {}", describe(found.change), found.name), DETAIL_BYTES);
            assessment.fail("tests", &text);
            if matches!(found.change, Change::Regression) {
                assessment.regressions.push(found.name.clone());
            }
        }
        if blocking.is_empty() {
            assessment.pass(
                "tests",
                "no test regressed, became flaky, was skipped, was removed or newly fails",
            );
            return Flow::Go;
        }
        Flow::Stop(Judgement::Rejected)
    }

    fn prove(
        &self,
        patch: &Patch,
        assessment: &mut Assessment,
        options: &MeasureOptions,
    ) -> Result<Judgement, CoderError> {
        if !assessment.fixed.is_empty() {
            assessment.proof = Proof::FixedFailingTests;
            let detail = format!(
                "tests that failed on every run of the original pass on every run with the patch: {}",
                self.shared.safe(&listed(&assessment.fixed), DETAIL_BYTES)
            );
            assessment.pass("fix", &detail);
            if !assessment.still_failing.is_empty() {
                let rest = self.shared.safe(&listed(&assessment.still_failing), DETAIL_BYTES);
                assessment.pass(
                    "remaining",
                    &format!("these tests failed before and still fail: {rest}"),
                );
            }
            return Ok(Judgement::Verified);
        }
        let failing = names_of(&self.base.failing());
        if !failing.is_empty() {
            let text = self.shared.safe(&listed(&failing), DETAIL_BYTES);
            assessment.fail(
                "fix",
                &format!("the tests that failed on the original are not fixed: {text}"),
            );
            return Ok(Judgement::Rejected);
        }
        self.reproduce(patch, assessment, options)
    }

    fn reproduce(
        &self,
        patch: &Patch,
        assessment: &mut Assessment,
        options: &MeasureOptions,
    ) -> Result<Judgement, CoderError> {
        let candidates = new_passing(assessment);
        let only: Vec<FilePatch> = patch
            .files
            .iter()
            .filter(|file| file.kind != FileKind::Delete && file.target().is_some_and(is_test_path))
            .cloned()
            .collect();
        if only.is_empty() || candidates.is_empty() {
            assessment.fail(
                "fix",
                "no test failed on the original and the change adds no passing test that could show the defect: add a test that fails without the fix",
            );
            return Ok(Judgement::Rejected);
        }
        let tree = self.shared.workspace.fresh_copy_of_base()?;
        let apply = ApplyOptions {
            dry_run: false,
            reverse: false,
            max_offset: 0,
            limits: self.shared.patch_limits.clone(),
        };
        if apply_patch(&Patch { files: only }, tree.root(), &apply).is_err() {
            assessment.fail(
                "reproduction",
                "the new tests do not apply to the original without the other changes",
            );
            return Ok(Judgement::Rejected);
        }
        let reproduction = measure(&*self.shared.executor, &tree, &self.command, options);
        drop(tree);
        let reproduced: Vec<String> = candidates
            .iter()
            .filter(|name| {
                reproduction.tests.get(*name).is_some_and(|found| found.verdict == Verdict::Failing)
            })
            .cloned()
            .collect();
        assessment.reproduction = Some(reproduction);
        if reproduced.is_empty() {
            assessment.fail(
                "reproduction",
                "the new tests do not fail on the original, so they do not show the defect",
            );
            return Ok(Judgement::Rejected);
        }
        let text = self.shared.safe(&listed(&reproduced), DETAIL_BYTES);
        assessment.pass(
            "reproduction",
            &format!("new tests fail on the original and pass with the patch: {text}"),
        );
        assessment.proof = Proof::ReproductionTest;
        assessment.reproduced = reproduced;
        Ok(Judgement::Verified)
    }
}

fn names_of(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn new_passing(assessment: &Assessment) -> Vec<String> {
    assessment.comparison.as_ref().map(|found| names_of(&found.new_passing())).unwrap_or_default()
}

fn describe(change: Change) -> &'static str {
    match change {
        Change::Regression => "passed on the original and now fails:",
        Change::NewlyFlaky => "passed on every run of the original and is now flaky:",
        Change::NowSkipped => "passed on the original and is now skipped:",
        Change::NewFailing => "is new and does not pass:",
        Change::Removed => "ran on the original and no longer runs:",
        Change::Fixed
        | Change::StillFailing
        | Change::Flaky
        | Change::Unchanged
        | Change::NewPassing => "changed:",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Attempt {
    pub verdict: String,
    pub checks: Vec<Check>,
}

#[derive(Debug, Default)]
pub struct Attempts {
    records: Mutex<Vec<Attempt>>,
}

impl Attempts {
    pub fn record(&self, attempt: Attempt) {
        self.records.lock().unwrap_or_else(PoisonError::into_inner).push(attempt);
    }

    pub fn all(&self) -> Vec<Attempt> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn latest(&self) -> Option<Attempt> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner).last().cloned()
    }
}

fn outcome_of(label: &str) -> CheckOutcome {
    match label {
        "pass" => CheckOutcome::Pass,
        "fail" => CheckOutcome::Fail,
        _ => CheckOutcome::Inconclusive,
    }
}

#[derive(Debug)]
pub struct DiffVerifier {
    judge: Arc<Judge>,
    pipeline: PipelineV1,
    attempts: Arc<Attempts>,
}

impl DiffVerifier {
    pub fn new(judge: Arc<Judge>, attempts: Arc<Attempts>) -> Self {
        Self { judge, pipeline: PipelineV1::default(), attempts }
    }

    fn judge_diff(
        &self,
        answer: &Answer,
        verdict: HarnessVerdict,
        checks: &mut Vec<CheckRecord>,
    ) -> HarnessVerdict {
        let assessment = match self.judge.assess() {
            Ok(found) => found,
            Err(error) => {
                checks.push(CheckRecord::new(
                    "assessment",
                    "inconclusive",
                    &clip(&error.to_string(), DETAIL_BYTES),
                ));
                return merge(verdict, Judgement::Inconclusive);
            }
        };
        if assessment.diff.is_empty() {
            checks.push(CheckRecord::new(
                "change",
                "pass",
                "the answer proposes no change, so it is recorded as no patch",
            ));
            return verdict;
        }
        let reference = assessment.diff.reference();
        let mut verdict = verdict;
        if answer.citations.contains(&reference) {
            checks.push(CheckRecord::new("diff", "pass", &reference));
        } else {
            verdict = HarnessVerdict::Fail;
            checks.push(CheckRecord::new(
                "diff",
                "fail",
                &format!("the answer must cite the current change as {reference}"),
            ));
        }
        for check in &assessment.checks {
            checks.push(CheckRecord::new(&check.name, check.outcome.label(), &check.detail));
        }
        merge(verdict, assessment.judgement)
    }
}

impl Verifier for DiffVerifier {
    fn verify(&self, answer: &Answer, state: &State, probes: &dyn ProbeRunner) -> Verification {
        let mut verification = self.pipeline.verify(answer, state, probes);
        let mut checks = std::mem::take(&mut verification.checks);
        let verdict = self.judge_diff(answer, verification.verdict, &mut checks);
        self.attempts.record(Attempt {
            verdict: verdict.name().to_owned(),
            checks: checks
                .iter()
                .map(|record| Check {
                    name: record.name.clone(),
                    outcome: outcome_of(&record.outcome),
                    detail: record.detail.clone(),
                })
                .collect(),
        });
        Verification { verdict, checks }
    }
}

fn merge(current: HarnessVerdict, judgement: Judgement) -> HarnessVerdict {
    match (current, judgement) {
        (HarnessVerdict::Fail, _) | (_, Judgement::Rejected) => HarnessVerdict::Fail,
        (HarnessVerdict::Inconclusive, _) | (_, Judgement::Inconclusive) => {
            HarnessVerdict::Inconclusive
        }
        (HarnessVerdict::Pass, Judgement::Verified) => HarnessVerdict::Pass,
    }
}

#[cfg(test)]
mod tests;
