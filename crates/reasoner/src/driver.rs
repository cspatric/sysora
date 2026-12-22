use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use sysora_audit::Writer;
use sysora_cognition::{CaseFile, CpuClock, ThreadCpu};
use sysora_harness::{
    Budget, BudgetKind, Harness, HarnessConfig, LanguageModel, Outcome, SessionStore, State,
    ToolResult,
};
use sysora_host::HostPaths;
use sysora_policy::{Engine, FsResolver, Policy, format_utc};
use sysora_probes::{HostFs, Runner};
use sysora_provider::{Cancel, Gateway, Sensitivity};
use sysora_redact::Redactor;
use sysora_telemetry::Timestamp;
use sysora_tool::{Admission, CancelToken, Clock, Registry};

use crate::bridge::{
    Discovery, FaultKind, GatewayModel, Mode, ModelStats, SharedStats, discover, new_stats,
};
use crate::casetool::CaseRead;
use crate::context::{Context, build as build_context};
use crate::error::ReasonerError;
use crate::evidence::{EvidenceTable, clean};
use crate::probes::{Ledger, LocalProbes, Origin, ProbeTool};
use crate::report::{
    CheckView, ContextSummary, Escalation, MAX_FAILURES, MAX_TRIED, ModelSummary, ProbeSummary,
    REPORT_SCHEMA, Reason, Report, Spend, Status, Tried, VerificationSummary, brief,
};
use crate::role::{ContextBudget, Role, TOOL_CASE_READ, TOOL_PROBE_RUN};
use crate::verify::{DiagnosisVerifier, Evaluation, Findings, SharedFindings};

pub const TOOLS_OVERHEAD_TOKENS: u32 = 1_200;
pub const MIN_OUTPUT_TOKENS: u32 = 256;
pub const DEFAULT_OUTPUT_TOKENS: u32 = 2_048;
pub const SLACK_BYTES: usize = 32 * 1024;
pub const POLICY_LIFETIME_MILLIS: u64 = 86_400_000;
const POLL: Duration = Duration::from_millis(10);

pub struct Environment {
    pub engine: Arc<Engine>,
    pub audit: Writer,
    pub store: SessionStore,
    pub clock: Arc<dyn Clock>,
    pub redactor: Redactor,
}

impl std::fmt::Debug for Environment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Environment").finish_non_exhaustive()
    }
}

pub struct ModelHandle {
    pub model: Arc<dyn LanguageModel>,
    pub stats: SharedStats,
    pub mode: Option<Mode>,
    pub discovery: Option<Discovery>,
}

impl std::fmt::Debug for ModelHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ModelHandle").field("mode", &self.mode).finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DryRun {
    pub case_id: String,
    pub instructions: String,
    pub goal: String,
    pub context: ContextSummary,
    pub fits: bool,
    pub tools: Vec<ToolInfo>,
    pub steps: u32,
    pub tool_calls: u32,
    pub session_tokens: u64,
    pub wall_seconds: u64,
    pub max_output_tokens: u32,
    pub max_probes: u32,
    pub probe_cost: u32,
    pub probe_cpu_millis: u64,
    pub permitted_probes: Vec<String>,
    pub sends_nothing: bool,
}

#[derive(Debug)]
pub struct Reasoner {
    role: Role,
    environment: Environment,
    model: ModelHandle,
}

pub fn default_engine(role: &Role, now: Timestamp) -> Result<Arc<Engine>, ReasonerError> {
    let expires =
        format_utc(Timestamp::from_unix_millis(now.as_unix_millis() + POLICY_LIFETIME_MILLIS));
    let resolver = Arc::new(FsResolver);
    let policy = Policy::parse(&role.default_policy(&expires), now, resolver.as_ref())
        .map_err(|error| ReasonerError::Policy(error.to_string()))?;
    Ok(Arc::new(Engine::fixed(policy, resolver)))
}

pub fn session_id(case: &str, now: Timestamp) -> String {
    let mut slug = String::new();
    for character in case.chars() {
        let lower = character.to_ascii_lowercase();
        let next = if lower.is_ascii_lowercase() || lower.is_ascii_digit() { lower } else { '-' };
        if next != '-' || !slug.ends_with('-') {
            slug.push(next);
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(36).collect();
    let slug = if slug.is_empty() { "case".to_owned() } else { slug };
    format!("reason-{slug}-{}", now.as_unix_millis())
}

fn evidence_text(arguments: &serde_json::Value) -> String {
    clean(&arguments.to_string(), 100)
}

fn tried(state: &State) -> Vec<Tried> {
    let mut list = Vec::new();
    for reply in &state.replies {
        for call in &reply.calls {
            let outcome = match state.results.get(&call.id) {
                Some((_, ToolResult::Ok { .. })) => "ok".to_owned(),
                Some((_, ToolResult::Error { kind, message })) => {
                    format!("{kind}: {}", brief(message))
                }
                _ => "no result".to_owned(),
            };
            list.push(Tried {
                call: call.id.clone(),
                tool: clean(&call.tool, 64),
                request: evidence_text(&call.arguments),
                outcome,
            });
        }
    }
    list.truncate(MAX_TRIED);
    list
}

struct Parts<'a> {
    case: &'a CaseFile,
    session: String,
    context: &'a Context,
    state: State,
    findings: &'a Findings,
    ledger: &'a Ledger,
    stats: ModelStats,
    mode: Option<Mode>,
    expired: bool,
    cancelled: bool,
}

fn failures(parts: &Parts<'_>, tried: &[Tried]) -> Vec<String> {
    let mut list = Vec::new();
    if let Some(attempt) = parts.findings.latest() {
        for check in attempt
            .checks
            .iter()
            .filter(|check| check.outcome != "pass" && check.outcome != "skipped")
        {
            list.push(format!("{} {}: {}", check.outcome, check.name, check.detail));
        }
    }
    if let Some(fault) = &parts.stats.last_fault {
        list.push(format!("model {}: {}", fault.kind.name(), fault.message));
    }
    for entry in tried.iter().filter(|entry| entry.outcome != "ok") {
        list.push(format!("{} {} -> {}", entry.tool, entry.request, entry.outcome));
    }
    list.truncate(MAX_FAILURES);
    list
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
    let latest = parts.findings.latest();
    match outcome {
        Outcome::Escalated(message) => {
            let reason = match latest {
                Some(attempt) if attempt.verdict == sysora_harness::Verdict::Inconclusive => {
                    Reason::VerificationInconclusive
                }
                Some(attempt) if attempt.evaluation.is_none() => Reason::AnswerInvalid,
                Some(_) => Reason::VerificationFailed,
                None if message.contains("failed verification") => Reason::AnswerInvalid,
                None => Reason::Internal,
            };
            let reason = if message.contains("repeating") { Reason::RepeatedCalls } else { reason };
            (reason, message.clone())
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

fn summarize(evaluation: &Evaluation, findings: &Findings) -> VerificationSummary {
    VerificationSummary {
        verdict: evaluation.verification.verdict.name().to_owned(),
        attempts: u32::try_from(findings.attempts().len()).unwrap_or(u32::MAX),
        claims_total: evaluation.claims_total,
        claims_unsupported: evaluation.claims_unsupported,
        checks: evaluation.verification.checks.iter().map(CheckView::from).collect(),
    }
}

fn assemble(outcome: &Outcome, parts: &Parts<'_>) -> Report {
    let tried = tried(&parts.state);
    let records = parts.ledger.records();
    let spent = Spend {
        steps: parts.state.spent.steps,
        tool_calls: parts.state.spent.tool_calls,
        tokens: parts.state.spent.tokens,
        wall_ms: parts.state.spent.wall_ms,
        model_probes: u32::try_from(
            records.iter().filter(|record| record.origin == Origin::Model).count(),
        )
        .unwrap_or(u32::MAX),
        check_probes: u32::try_from(
            records.iter().filter(|record| record.origin == Origin::Check).count(),
        )
        .unwrap_or(u32::MAX),
        probe_cpu_micros: records.iter().map(|record| record.cpu_micros).sum(),
    };
    let evaluation = parts.findings.latest_evaluation();
    let diagnosis = evaluation.map(|found| found.diagnosis.clone());
    let verification = match (evaluation, parts.findings.latest()) {
        (Some(found), _) => Some(summarize(found, parts.findings)),
        (None, Some(attempt)) => Some(VerificationSummary {
            verdict: attempt.verdict.name().to_owned(),
            attempts: u32::try_from(parts.findings.attempts().len()).unwrap_or(u32::MAX),
            claims_total: 0,
            claims_unsupported: 0,
            checks: attempt.checks.iter().map(CheckView::from).collect(),
        }),
        (None, None) => None,
    };
    let mut report = Report {
        schema: REPORT_SCHEMA,
        case_id: parts.case.id.clone(),
        session: parts.session.clone(),
        status: Status::Escalated,
        verified: false,
        diagnosis,
        verification,
        escalation: None,
        probes: records.iter().map(ProbeSummary::from).collect(),
        spent,
        model: ModelSummary::of(&parts.stats, parts.mode),
        context: ContextSummary {
            estimated_tokens: parts.context.estimated_tokens,
            budget_tokens: parts.context.budget_tokens,
            redactions: parts.context.redactions,
            omitted: parts.context.omitted,
            evidence_ids: parts.context.evidence_ids.len(),
        },
    };
    match outcome {
        Outcome::Finished { verdict, .. } if verdict == "pass" && evaluation.is_some() => {
            let undetermined = report.diagnosis.as_ref().is_some_and(|found| {
                found.leading().is_none_or(|leading| {
                    leading.mechanism == sysora_cognition::Mechanism::Undetermined
                })
            });
            if undetermined {
                report.escalation = Some(Escalation {
                    reason: Reason::Undetermined,
                    detail: "the checked answer says no mechanism could be established".to_owned(),
                    failures: failures(parts, &tried),
                    tried,
                    unverified_diagnosis: false,
                });
            } else {
                report.status = Status::Verified;
                report.verified = true;
            }
        }
        Outcome::Cancelled if !parts.expired && parts.cancelled => {
            report.status = Status::Cancelled;
        }
        other => {
            let (reason, detail) = classify(other, parts);
            report.escalation = Some(Escalation {
                reason,
                detail,
                failures: failures(parts, &tried),
                tried,
                unverified_diagnosis: report.diagnosis.is_some(),
            });
        }
    }
    report
}

fn describe(role: &Role, context: &Context, case: &CaseFile, max_output_tokens: u32) -> DryRun {
    let mut tools = Vec::new();
    if role.tools.iter().any(|tool| tool == TOOL_CASE_READ) {
        tools.push(ToolInfo {
            name: TOOL_CASE_READ.to_owned(),
            description: "reads one section of the case file a page at a time".to_owned(),
        });
    }
    let permitted: Vec<String> =
        role.allowance.permitted().iter().map(|name| (*name).to_owned()).collect();
    if role.tools.iter().any(|tool| tool == TOOL_PROBE_RUN) && !permitted.is_empty() {
        tools.push(ToolInfo {
            name: TOOL_PROBE_RUN.to_owned(),
            description: "runs one read-only probe on this host".to_owned(),
        });
    }
    DryRun {
        case_id: case.id.clone(),
        instructions: context.instructions.clone(),
        goal: context.goal.clone(),
        context: ContextSummary {
            estimated_tokens: context.estimated_tokens,
            budget_tokens: context.budget_tokens,
            redactions: context.redactions,
            omitted: context.omitted,
            evidence_ids: context.evidence_ids.len(),
        },
        fits: context.fits,
        tools,
        steps: role.limits.steps,
        tool_calls: role.limits.tool_calls,
        session_tokens: role.limits.tokens,
        wall_seconds: role.limits.wall_seconds,
        max_output_tokens,
        max_probes: role.allowance.max_probes,
        probe_cost: role.allowance.max_cost,
        probe_cpu_millis: role.allowance.cpu_millis,
        permitted_probes: permitted,
        sends_nothing: true,
    }
}

pub fn dry_run(role: &Role, redactor: &Redactor, case: &CaseFile) -> Result<DryRun, ReasonerError> {
    if let Some(problem) = role.problem() {
        return Err(ReasonerError::Role(problem.to_owned()));
    }
    let table = EvidenceTable::from_case(case);
    let context = build_context(case, &table, &role.instructions, redactor, &role.context);
    Ok(describe(role, &context, case, DEFAULT_OUTPUT_TOKENS))
}

impl ModelHandle {
    pub fn connect(
        gateway: &Arc<Gateway>,
        role: &Role,
        cancel: &Cancel,
    ) -> Result<Self, ReasonerError> {
        let discovery = discover(gateway, &role.name, cancel)
            .map_err(|error| ReasonerError::Provider(error.to_string()))?;
        let stats = new_stats();
        let model = GatewayModel::new(
            Arc::clone(gateway),
            &role.name,
            &role.instructions,
            Sensitivity::Identifying,
            discovery.mode,
            Arc::clone(&stats),
        );
        Ok(Self {
            model: Arc::new(model),
            stats,
            mode: Some(discovery.mode),
            discovery: Some(discovery),
        })
    }
}

impl Reasoner {
    pub fn new(
        role: Role,
        environment: Environment,
        model: ModelHandle,
    ) -> Result<Self, ReasonerError> {
        if let Some(problem) = role.problem() {
            return Err(ReasonerError::Role(problem.to_owned()));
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

    fn effective_budget(&self) -> ContextBudget {
        let mut budget = self.role.context;
        if let Some(window) = self.model.discovery.as_ref().and_then(Discovery::context_window) {
            let reserve = self.max_output_tokens() + TOOLS_OVERHEAD_TOKENS;
            budget.max_tokens = budget.max_tokens.min(window.saturating_sub(reserve));
        }
        budget
    }

    pub fn context(&self, case: &CaseFile) -> Context {
        let table = EvidenceTable::from_case(case);
        build_context(
            case,
            &table,
            &self.role.instructions,
            &self.environment.redactor,
            &self.effective_budget(),
        )
    }

    pub fn dry_run(&self, case: &CaseFile) -> DryRun {
        let table = EvidenceTable::from_case(case);
        let context = build_context(
            case,
            &table,
            &self.role.instructions,
            &self.environment.redactor,
            &self.effective_budget(),
        );
        describe(&self.role, &context, case, self.max_output_tokens())
    }

    fn registry(
        &self,
        case: &CaseFile,
        runner: Runner,
        clock: Box<dyn CpuClock + Send + Sync>,
        ledger: &Arc<Ledger>,
    ) -> Result<Registry, ReasonerError> {
        let registry = Registry::new();
        let refuse = |error: sysora_tool::RegistryError| ReasonerError::Registry(error.to_string());
        if self.role.tools.iter().any(|tool| tool == TOOL_CASE_READ) {
            let tool = CaseRead::new(case.clone(), self.environment.redactor.clone());
            registry.register(Arc::new(tool), Admission::Builtin).map_err(refuse)?;
        }
        if self.role.tools.iter().any(|tool| tool == TOOL_PROBE_RUN) {
            let local = LocalProbes::new(
                runner,
                case.scope.to_scope(),
                self.role.allowance,
                clock,
                Arc::clone(ledger),
            );
            if let Some(tool) = ProbeTool::new(Arc::new(local)) {
                registry.register(Arc::new(tool), Admission::Builtin).map_err(refuse)?;
            }
        }
        Ok(registry)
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

    pub fn run_on_host(
        self,
        case: &CaseFile,
        paths: &HostPaths,
        logs: Vec<PathBuf>,
        cancel: &CancelToken,
    ) -> Result<Report, ReasonerError> {
        let runner = Runner::new(HostFs::new(paths.clone()), logs);
        self.run(case, runner, Box::new(ThreadCpu), cancel)
    }

    pub fn run(
        self,
        case: &CaseFile,
        runner: Runner,
        clock: Box<dyn CpuClock + Send + Sync>,
        cancel: &CancelToken,
    ) -> Result<Report, ReasonerError> {
        let context = self.context(case);
        let now = self.environment.clock.now();
        let session = session_id(&case.id, now);
        let ledger = Arc::new(Ledger::new());
        let findings: SharedFindings = SharedFindings::default();
        if !context.fits {
            return Ok(refused_context(case, &session, &context, &self.model));
        }
        let registry = self.registry(case, runner, clock, &ledger)?;
        let grant =
            self.role.grant(&session).map_err(|error| ReasonerError::Role(error.to_string()))?;
        let limits = self.role.limits;
        let mut config = HarnessConfig::new(&self.role.name, grant);
        config.budget = Budget {
            steps: limits.steps,
            tool_calls: limits.tool_calls,
            tokens: limits.tokens,
            wall_ms: limits.wall_seconds.saturating_mul(1_000),
            tool_cost: u64::from(limits.tool_calls) * 4,
        };
        config.context_bytes = context.goal.len() + SLACK_BYTES;
        config.max_output_tokens = self.max_output_tokens();
        config.poll = POLL;
        let probing = self.role.tools.iter().any(|tool| tool == TOOL_PROBE_RUN)
            && !self.role.allowance.permitted().is_empty()
            && self.role.allowance.max_probes > 0;
        let table = EvidenceTable::from_case(case);
        let verifier = DiagnosisVerifier::new(
            &case.id,
            table,
            Arc::clone(&ledger),
            probing,
            Arc::clone(&findings),
        );
        let harness = Harness::new(
            Arc::new(registry),
            Arc::clone(&self.environment.engine),
            Arc::clone(&self.model.model),
            self.environment.audit,
            self.environment.store,
            Arc::clone(&self.environment.clock),
            config,
        )
        .with_verifier(Box::new(verifier));
        harness
            .start(&session, &context.goal)
            .map_err(|error| ReasonerError::Session(error.to_string()))?;
        let (outcome, expired, interrupted) =
            Self::drive(&harness, &session, Duration::from_secs(limits.wall_seconds), cancel);
        let outcome = outcome.map_err(|error| ReasonerError::Session(error.to_string()))?;
        let state =
            harness.state(&session).map_err(|error| ReasonerError::Session(error.to_string()))?;
        let model_stats = self.model.stats.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let guard = findings.lock().unwrap_or_else(PoisonError::into_inner);
        let parts = Parts {
            case,
            session,
            context: &context,
            state,
            findings: &guard,
            ledger: &ledger,
            stats: model_stats,
            mode: self.model.mode,
            expired,
            cancelled: interrupted,
        };
        Ok(assemble(&outcome, &parts))
    }
}

fn refused_context(
    case: &CaseFile,
    session: &str,
    context: &Context,
    model: &ModelHandle,
) -> Report {
    let stats = model.stats.lock().unwrap_or_else(PoisonError::into_inner).clone();
    Report {
        schema: REPORT_SCHEMA,
        case_id: case.id.clone(),
        session: session.to_owned(),
        status: Status::Escalated,
        verified: false,
        diagnosis: None,
        verification: None,
        escalation: Some(Escalation {
            reason: Reason::ContextDoesNotFit,
            detail: format!(
                "the case needs about {} tokens and the budget is {}, so nothing was sent",
                context.estimated_tokens, context.budget_tokens
            ),
            tried: Vec::new(),
            failures: Vec::new(),
            unverified_diagnosis: false,
        }),
        probes: Vec::new(),
        spent: Spend::default(),
        model: ModelSummary::of(&stats, model.mode),
        context: ContextSummary {
            estimated_tokens: context.estimated_tokens,
            budget_tokens: context.budget_tokens,
            redactions: context.redactions,
            omitted: context.omitted,
            evidence_ids: context.evidence_ids.len(),
        },
    }
}
