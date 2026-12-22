use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use sysora_audit::Writer;
use sysora_harness::{
    Budget, BudgetKind, Harness, HarnessConfig, LanguageModel, Outcome, SessionStore, State,
};
use sysora_policy::{Engine, FsResolver, Policy, format_utc};
use sysora_provider::{Cancel, Gateway, Sensitivity};
use sysora_redact::Redactor;
use sysora_telemetry::Timestamp;
use sysora_tool::{CancelToken, Clock};

use crate::bridge::{
    Discovery, FaultKind, GatewayModel, ModelStats, SharedStats, discover, new_stats,
};
use crate::error::CoderError;
use crate::fingerprint::TreeDigest;
use crate::incident::Incident;
use crate::locate::Location;
use crate::measure::{MeasureOptions, Measurement, Reliability, measure};
use crate::prepare::{JobSettings, Prepared, goal};
use crate::report::{
    ArtifactNames, CommandView, Escalation, IncidentView, Integrity, MAX_FAILURES, MeasurementView,
    ModelView, PatchView, REPORT_SCHEMA, Reason, Report, SessionView, SourceView, SpendView,
    Status, TestsView, VerificationView, failures_from,
};
use crate::review::ReviewOptions;
use crate::role::Role;
use crate::source::Source;
use crate::testplan::{TestCommand, TestPlan};
use crate::testrun::TestExecutor;
use crate::tools::{Shared, SharedParts, registry};
use crate::util::{clean, clip};
use crate::verify::{Assessment, Attempts, DiffVerifier, Judge, JudgeParts, Judgement};
use crate::workspace::Workspace;

pub const TOOLS_OVERHEAD_TOKENS: u32 = 2_000;
pub const MIN_OUTPUT_TOKENS: u32 = 512;
pub const DEFAULT_OUTPUT_TOKENS: u32 = 4_096;
pub const CONTEXT_SLACK_BYTES: usize = 160 * 1024;
pub const MIN_CONTEXT_SLACK_BYTES: usize = 8 * 1024;
pub const POLICY_LIFETIME_MILLIS: u64 = 86_400_000;
const POLL: Duration = Duration::from_millis(10);

pub struct Environment {
    pub engine: Arc<Engine>,
    pub audit: Writer,
    pub store: SessionStore,
    pub clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for Environment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Environment").finish_non_exhaustive()
    }
}

pub struct ModelHandle {
    pub model: Arc<dyn LanguageModel>,
    pub stats: SharedStats,
    pub discovery: Option<Discovery>,
}

impl std::fmt::Debug for ModelHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ModelHandle").finish_non_exhaustive()
    }
}

impl ModelHandle {
    pub fn connect(
        gateway: &Arc<Gateway>,
        role: &Role,
        cancel: &Cancel,
    ) -> Result<Self, CoderError> {
        let discovery = discover(gateway, &role.name, cancel)?;
        if let Some(target) = discovery.without_confirmed_tool_calling() {
            let state = if target.tool_calling == Some(false) {
                "does not support tool calling"
            } else {
                "is not known to support tool calling, declare tool_calling = true in the capabilities of the provider if the model does"
            };
            return Err(CoderError::Session(format!(
                "the model {} of the provider {} {state}, which the Coder needs; a prompt-only mode is not built",
                clip(&target.model, 80),
                clip(&target.provider, 80)
            )));
        }
        let stats = new_stats();
        let model = GatewayModel::new(
            Arc::clone(gateway),
            &role.name,
            &role.instructions,
            Sensitivity::Restricted,
            Arc::clone(&stats),
        );
        Ok(Self { model: Arc::new(model), stats, discovery: Some(discovery) })
    }
}

pub fn default_engine(role: &Role, now: Timestamp) -> Result<Arc<Engine>, CoderError> {
    let expires =
        format_utc(Timestamp::from_unix_millis(now.as_unix_millis() + POLICY_LIFETIME_MILLIS));
    let resolver = Arc::new(FsResolver);
    let policy = Policy::parse(&role.default_policy(&expires), now, resolver.as_ref())
        .map_err(|error| CoderError::Session(format!("the default policy is invalid: {error}")))?;
    Ok(Arc::new(Engine::fixed(policy, resolver)))
}

pub fn session_id(incident: &str, now: Timestamp) -> String {
    let mut slug = String::new();
    for character in incident.chars() {
        let lower = character.to_ascii_lowercase();
        let next = if lower.is_ascii_lowercase() || lower.is_ascii_digit() { lower } else { '-' };
        if next != '-' || !slug.ends_with('-') {
            slug.push(next);
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(36).collect();
    let slug = if slug.is_empty() { "incident".to_owned() } else { slug };
    format!("fix-{slug}-{}", now.as_unix_millis())
}

#[derive(Debug)]
pub struct Run {
    pub report: Report,
    pub patch: Option<Vec<u8>>,
}

#[derive(Debug)]
pub struct Coder {
    role: Role,
    environment: Environment,
    model: ModelHandle,
}

struct Frame {
    incident: IncidentView,
    source: SourceView,
    location: Location,
    tests: TestsView,
}

impl Frame {
    fn new(
        incident: &Incident,
        source: &Source,
        workspace: &Workspace,
        location: Location,
        plan: &TestPlan,
        command: Option<&TestCommand>,
        executor: &Arc<dyn TestExecutor>,
    ) -> Self {
        let copied = workspace.copy_report();
        Self {
            incident: IncidentView::of(incident),
            source: SourceView {
                kind: source.kind(),
                commit: source.commit().map(sysora_code::ObjectId::to_hex),
                files: copied.files,
                bytes: copied.bytes,
                skipped_links: copied.skipped_links.len(),
                submodules: copied.submodules.len(),
            },
            location,
            tests: TestsView {
                discovered: plan.commands.len(),
                command: command.map(CommandView::of),
                executor: executor.info(),
                base: None,
            },
        }
    }
}

struct Launch {
    incident: Incident,
    frame: Frame,
    command: TestCommand,
    base: Measurement,
    plan: TestPlan,
    source: Source,
    workspace: Workspace,
    executor: Arc<dyn TestExecutor>,
    settings: JobSettings,
    source_before: Option<TreeDigest>,
    session: String,
}

struct Parts<'a> {
    frame: Frame,
    shared: &'a Arc<Shared>,
    assessment: Option<Arc<Assessment>>,
    attempts: &'a Attempts,
    state: Option<State>,
    stats: ModelStats,
    session: String,
    expired: bool,
    interrupted: bool,
    integrity: Integrity,
    note: Option<String>,
}

fn budget_reason(kind: BudgetKind) -> Reason {
    match kind {
        BudgetKind::Steps => Reason::BudgetSteps,
        BudgetKind::ToolCalls => Reason::BudgetToolCalls,
        BudgetKind::Tokens => Reason::BudgetTokens,
        BudgetKind::WallTime => Reason::BudgetWallTime,
        BudgetKind::ToolCost => Reason::BudgetToolCost,
    }
}

fn fault_reason(kind: FaultKind) -> Reason {
    match kind {
        FaultKind::Unreachable
        | FaultKind::Timeout
        | FaultKind::RateLimited
        | FaultKind::Unavailable
        | FaultKind::InvalidResponse
        | FaultKind::Cancelled => Reason::ModelUnreachable,
        FaultKind::Unauthorized => Reason::ModelUnauthorized,
        FaultKind::Refused => Reason::ModelRefused,
        FaultKind::EgressRefused => Reason::EgressRefused,
        FaultKind::ContextExceeded | FaultKind::BudgetExceeded => Reason::ContextDoesNotFit,
        FaultKind::Misconfigured | FaultKind::Unsupported => Reason::ModelRejected,
    }
}

fn classify(outcome: &Outcome, parts: &Parts<'_>) -> (Reason, String) {
    match outcome {
        Outcome::Escalated(message) => {
            let latest = parts.attempts.latest();
            let reason = match latest {
                Some(attempt) if attempt.verdict == "inconclusive" => {
                    Reason::VerificationInconclusive
                }
                Some(_) => Reason::VerificationFailed,
                None => Reason::AnswerInvalid,
            };
            let reason = if message.contains("repeating") { Reason::RepeatedCalls } else { reason };
            (reason, clean(message, 300))
        }
        Outcome::BudgetExhausted(kind) => {
            (budget_reason(*kind), format!("the {kind:?} budget of the session is spent"))
        }
        Outcome::Cancelled if parts.expired => {
            (Reason::BudgetWallTime, "the time allowed for the session ran out".to_owned())
        }
        Outcome::Cancelled => (Reason::Internal, "the session was cancelled".to_owned()),
        Outcome::Failed(message) => match &parts.stats.last_fault {
            Some(fault) => (fault_reason(fault.kind), clean(&fault.message, 200)),
            None => (Reason::Internal, clean(message, 200)),
        },
        Outcome::AwaitingApproval(_) => (
            Reason::NeedsApproval,
            "a call needed an approval that this session cannot ask for".to_owned(),
        ),
        Outcome::Finished { .. } => {
            (Reason::Internal, "the session finished without a pass".to_owned())
        }
    }
}

fn spend(parts: &Parts<'_>) -> SpendView {
    let runs = u32::try_from(parts.shared.runs().len()).unwrap_or(u32::MAX);
    match &parts.state {
        Some(state) => SpendView {
            steps: state.spent.steps,
            tool_calls: state.spent.tool_calls,
            tokens: state.spent.tokens,
            wall_ms: state.spent.wall_ms,
            test_runs: runs,
        },
        None => SpendView { test_runs: runs, ..SpendView::default() },
    }
}

fn failures(parts: &Parts<'_>) -> Vec<String> {
    let mut list = Vec::new();
    if let Some(attempt) = parts.attempts.latest() {
        list.extend(failures_from(&attempt.checks));
    }
    if let Some(fault) = &parts.stats.last_fault {
        list.push(format!("model {}: {}", fault.kind.name(), fault.message));
    }
    list.truncate(MAX_FAILURES);
    list
}

fn assemble(outcome: &Outcome, base: &Measurement, parts: &Parts<'_>) -> (Report, Option<Vec<u8>>) {
    let diff_present = parts.assessment.as_ref().is_some_and(|found| !found.diff.is_empty());
    let attempts = u32::try_from(parts.attempts.all().len()).unwrap_or(u32::MAX);
    let mut tests = parts.frame.tests.clone();
    tests.base = Some(MeasurementView::of(base));
    let mut report = Report {
        schema: REPORT_SCHEMA,
        incident: parts.frame.incident.clone(),
        status: Status::NoPatch,
        verified: false,
        source: parts.frame.source.clone(),
        location: parts.frame.location.clone(),
        tests,
        patch: parts
            .assessment
            .as_ref()
            .filter(|found| !found.diff.is_empty())
            .map(|found| PatchView::of(&found.diff)),
        verification: parts
            .assessment
            .as_ref()
            .filter(|found| !found.diff.is_empty())
            .map(|found| VerificationView::of(found, attempts)),
        explanation: None,
        session: Some(SessionView {
            id: parts.session.clone(),
            spent: spend(parts),
            runs: parts.shared.runs(),
            model: ModelView::of(&parts.stats),
        }),
        escalation: None,
        integrity: parts.integrity.clone(),
        artifacts: ArtifactNames::default(),
    };
    let judged_verified =
        parts.assessment.as_ref().is_some_and(|found| found.judgement == Judgement::Verified);
    match outcome {
        Outcome::Finished { answer, verdict, .. } if verdict == "pass" => {
            report.explanation = Some(clip(&clean(answer, 1_600), 1_500));
            if !diff_present {
                report.status = Status::NoPatch;
                report.escalation = Some(Escalation {
                    reason: Reason::NoFixFound,
                    detail: "the answer proposes no change".to_owned(),
                    failures: Vec::new(),
                });
            } else if judged_verified {
                report.status = Status::Verified;
                report.verified = true;
            } else {
                report.status = Status::Unverified;
                report.escalation = Some(Escalation {
                    reason: Reason::VerificationFailed,
                    detail: "the final assessment of the change did not pass".to_owned(),
                    failures: failures(parts),
                });
            }
        }
        Outcome::Cancelled if parts.interrupted && !parts.expired => {
            report.status = Status::Cancelled;
            report.patch = None;
            report.verification = None;
        }
        other => {
            let (reason, mut detail) = classify(other, parts);
            if diff_present && judged_verified {
                detail.push_str("; the change passes an independent verification but the session did not finish normally");
            }
            report.status = if diff_present { Status::Unverified } else { Status::NoPatch };
            report.escalation = Some(Escalation { reason, detail, failures: failures(parts) });
        }
    }
    if let Some(note) = &parts.note
        && let Some(escalation) = report.escalation.as_mut()
    {
        escalation.failures.push(clip(note, 300));
    }
    let broken =
        !report.integrity.base_unchanged || report.integrity.source_unchanged == Some(false);
    if broken && report.status == Status::Verified {
        report.status = Status::Unverified;
        report.verified = false;
        report.escalation = Some(Escalation {
            reason: Reason::Internal,
            detail: "an integrity check failed: the pristine copy or the original changed"
                .to_owned(),
            failures: Vec::new(),
        });
    }
    let patch = if matches!(report.status, Status::Verified | Status::Unverified) {
        parts.assessment.as_ref().map(|found| found.diff.patch.clone())
    } else {
        None
    };
    (report, patch)
}

fn drive(
    harness: &Harness,
    session: &str,
    deadline: Duration,
    caller: &CancelToken,
) -> (Result<Outcome, sysora_harness::HarnessError>, bool, bool) {
    let token = CancelToken::new();
    let finished = AtomicBool::new(false);
    let expired = AtomicBool::new(false);
    let interrupted = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            let started = Instant::now();
            while !finished.load(Ordering::Acquire) {
                if caller.is_cancelled() {
                    interrupted.store(true, Ordering::Release);
                    token.cancel();
                    break;
                }
                if started.elapsed() >= deadline {
                    expired.store(true, Ordering::Release);
                    token.cancel();
                    break;
                }
                thread::sleep(POLL);
            }
        });
        let outcome = harness.run(session, &token);
        finished.store(true, Ordering::Release);
        (outcome, expired.load(Ordering::Acquire), interrupted.load(Ordering::Acquire))
    })
}

impl Coder {
    pub fn new(
        role: Role,
        environment: Environment,
        model: ModelHandle,
    ) -> Result<Self, CoderError> {
        if let Some(problem) = role.problem() {
            return Err(CoderError::Usage(problem.to_owned()));
        }
        Ok(Self { role, environment, model })
    }

    fn max_output_tokens(&self) -> u32 {
        self.model
            .discovery
            .as_ref()
            .and_then(Discovery::max_output_tokens)
            .map_or(DEFAULT_OUTPUT_TOKENS, |limit| limit.min(DEFAULT_OUTPUT_TOKENS))
            .max(MIN_OUTPUT_TOKENS)
    }

    fn harness_config(
        &self,
        session: &str,
        ids: &[String],
        goal_bytes: usize,
    ) -> Result<HarnessConfig, CoderError> {
        let grant = self
            .role
            .grant(session, ids)
            .map_err(|error| CoderError::Session(error.to_string()))?;
        let limits = self.role.limits;
        let mut config = HarnessConfig::new(&self.role.name, grant);
        config.budget = Budget {
            steps: limits.steps,
            tool_calls: limits.tool_calls,
            tokens: limits.tokens,
            wall_ms: limits.wall_seconds.saturating_mul(1_000),
            tool_cost: u64::from(limits.tool_calls) * 4 + u64::from(limits.test_runs) * 10,
        };
        let window_bytes =
            self.model.discovery.as_ref().and_then(Discovery::context_window).map(|tokens| {
                let reserve = self.max_output_tokens() + TOOLS_OVERHEAD_TOKENS;
                usize::try_from(tokens.saturating_sub(reserve))
                    .unwrap_or(usize::MAX)
                    .saturating_mul(3)
            });
        config.context_bytes = (goal_bytes + CONTEXT_SLACK_BYTES)
            .min(window_bytes.unwrap_or(usize::MAX))
            .max(goal_bytes + MIN_CONTEXT_SLACK_BYTES);
        config.max_output_tokens = self.max_output_tokens();
        config.poll = POLL;
        Ok(config)
    }

    pub fn run(
        self,
        prepared: Prepared,
        executor: Arc<dyn TestExecutor>,
        cancel: &CancelToken,
    ) -> Result<Run, CoderError> {
        let Prepared {
            incident,
            source,
            workspace,
            location,
            plan,
            command,
            source_before,
            settings,
        } = prepared;
        let session = session_id(&incident.id, self.environment.clock.now());
        let frame = Frame::new(
            &incident,
            &source,
            &workspace,
            location,
            &plan,
            command.as_ref(),
            &executor,
        );
        let Some(command) = command else {
            return Ok(Self::without_session(
                frame,
                &session,
                Reason::NoTests,
                "no test command could be discovered in the repository",
                &workspace,
            ));
        };
        let base_tree = workspace.fresh_copy_of_base()?;
        let options = MeasureOptions {
            repetitions: settings.repetitions,
            seed: settings.seed,
            budget: settings.measure_budget,
        };
        let base = measure(&*executor, &base_tree, &command, &options);
        drop(base_tree);
        if cancel.is_cancelled() {
            return Ok(Self::cancelled(frame, &session, &base, &workspace));
        }
        if base.reliability == Reliability::Unusable {
            let reason = base.reason.clone().unwrap_or_else(|| "no run gave a result".to_owned());
            let detail =
                format!("the tests cannot run on the original code: {}", clip(&reason, 200));
            let mut run =
                Self::without_session(frame, &session, Reason::TestsDoNotRun, &detail, &workspace);
            run.report.tests.base = Some(MeasurementView::of(&base));
            return Ok(run);
        }
        let launch = Launch {
            incident,
            frame,
            command,
            base,
            plan,
            source,
            workspace,
            executor,
            settings,
            source_before,
            session,
        };
        self.conduct(launch, cancel)
    }

    fn conduct(self, launch: Launch, cancel: &CancelToken) -> Result<Run, CoderError> {
        let Launch {
            incident,
            frame,
            command,
            base,
            plan,
            source,
            workspace,
            executor,
            settings,
            source_before,
            session,
        } = launch;
        let mut focused = plan;
        focused.commands.retain(|found| found.id == command.id);
        let shared = Arc::new(Shared::new(SharedParts {
            workspace,
            source,
            plan: focused,
            executor,
            review: ReviewOptions {
                allow_protected: self.role.permissions.allow_protected,
                allow_mode_changes: self.role.permissions.allow_mode_changes,
                ..ReviewOptions::default()
            },
            seed: settings.seed,
            max_runs: self.role.limits.test_runs,
        }));
        let judge = Arc::new(Judge::new(JudgeParts {
            shared: Arc::clone(&shared),
            command: command.clone(),
            base: base.clone(),
            budget: settings.measure_budget,
        }));
        let attempts = Arc::new(Attempts::default());
        let verifier = DiffVerifier::new(Arc::clone(&judge), Arc::clone(&attempts));
        let text = goal(&incident, &frame.location, &command, &base, &Redactor::default());
        let config =
            self.harness_config(&session, std::slice::from_ref(&command.id), text.len())?;
        let wall = Duration::from_secs(self.role.limits.wall_seconds);
        let Self { role: _, environment, model } = self;
        let harness = Harness::new(
            Arc::new(registry(&shared)?),
            environment.engine,
            Arc::clone(&model.model),
            environment.audit,
            environment.store,
            environment.clock,
            config,
        )
        .with_verifier(Box::new(verifier));
        harness.start(&session, &text).map_err(|error| CoderError::Session(error.to_string()))?;
        let (outcome, expired, interrupted) = drive(&harness, &session, wall, cancel);
        let outcome = outcome.map_err(|error| CoderError::Session(error.to_string()))?;
        let (assessment, note) = if interrupted && !expired {
            (None, None)
        } else {
            match judge.assess() {
                Ok(found) => (Some(found), None),
                Err(error) => {
                    let text = clip(&error.to_string(), 200);
                    (None, Some(format!("the final assessment failed: {text}")))
                }
            }
        };
        let after = shared.source.fingerprint(&settings.copy).ok().flatten();
        let parts = Parts {
            frame,
            shared: &shared,
            assessment,
            attempts: &attempts,
            state: harness.state(&session).ok(),
            stats: model.stats.lock().unwrap_or_else(PoisonError::into_inner).clone(),
            session,
            expired,
            interrupted,
            integrity: Integrity {
                base_unchanged: shared.workspace.base_is_untouched().unwrap_or(false),
                source_unchanged: source_before
                    .as_ref()
                    .map(|before| after.as_ref() == Some(before)),
            },
            note,
        };
        let (report, patch) = assemble(&outcome, &base, &parts);
        Ok(Run { report, patch })
    }

    fn without_session(
        frame: Frame,
        session: &str,
        reason: Reason,
        detail: &str,
        workspace: &Workspace,
    ) -> Run {
        let report = Report {
            schema: REPORT_SCHEMA,
            incident: frame.incident,
            status: Status::NotVerifiable,
            verified: false,
            source: frame.source,
            location: frame.location,
            tests: frame.tests,
            patch: None,
            verification: None,
            explanation: None,
            session: Some(SessionView {
                id: session.to_owned(),
                spent: SpendView::default(),
                runs: Vec::new(),
                model: ModelView::of(&ModelStats::default()),
            }),
            escalation: Some(Escalation {
                reason,
                detail: detail.to_owned(),
                failures: Vec::new(),
            }),
            integrity: Integrity {
                base_unchanged: workspace.base_is_untouched().unwrap_or(false),
                source_unchanged: None,
            },
            artifacts: ArtifactNames::default(),
        };
        Run { report, patch: None }
    }

    fn cancelled(frame: Frame, session: &str, base: &Measurement, workspace: &Workspace) -> Run {
        let mut run = Self::without_session(
            frame,
            session,
            Reason::Internal,
            "the run was cancelled",
            workspace,
        );
        run.report.status = Status::Cancelled;
        run.report.escalation = None;
        run.report.tests.base = Some(MeasurementView::of(base));
        run
    }
}

#[cfg(test)]
mod tests;
