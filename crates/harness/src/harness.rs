use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sysora_audit::{
    Actor, ApprovalOutcome, AuditError, BudgetRecord, Digest, Event, Excerpt, ToolOutcome, Writer,
};
use sysora_policy::{Decision, Engine, Request};
use sysora_telemetry::Timestamp;
use sysora_tool::{
    Approval, Call, CancelToken, Clock, Grant, NonceLedger, Prepared, Provenance, Registry,
    Sensitivity, ToolError, canonical_json,
};

use crate::budget::{Budget, BudgetKind, Spent};
use crate::context;
use crate::error::{HarnessError, SessionError};
use crate::hooks::{HookVerdict, Hooks, ToolEvent};
use crate::model::{LanguageModel, ModelCall, ModelError, ModelResponse, Usage};
use crate::session::{Entry, Log, SessionStore, State, Terminal, ToolResult};
use crate::taint;
use crate::verify::{PipelineV1, ProbeRunner, Verdict, Verifier, parse_answer};

pub const MAX_CALLS_PER_STEP: usize = 8;
pub const APPROVAL_LIFETIME: Duration = Duration::from_secs(3600);
const REPEAT_LIMIT: u32 = 3;
const FINISH_RETRIES: u32 = 2;
const MAX_MESSAGE_BYTES: usize = 400;

#[derive(Clone, Debug)]
pub struct HarnessConfig {
    pub role: String,
    pub grant: Grant,
    pub budget: Budget,
    pub context_bytes: usize,
    pub max_output_tokens: u32,
    pub poll: Duration,
}

impl HarnessConfig {
    pub fn new(role: &str, grant: Grant) -> Self {
        Self {
            role: role.to_owned(),
            grant,
            budget: Budget::default(),
            context_bytes: 48 * 1024,
            max_output_tokens: 2048,
            poll: Duration::from_millis(20),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingApproval {
    pub call: String,
    pub tool: String,
    pub approval: String,
    pub action: Digest,
    pub expires_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Finished { answer: String, verdict: String, citations: Vec<String> },
    Escalated(String),
    BudgetExhausted(BudgetKind),
    Cancelled,
    Failed(String),
    AwaitingApproval(Vec<PendingApproval>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decided {
    Grant(Box<Approval>),
    Deny { approver: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolution {
    pub call: String,
    pub decision: Decided,
}

enum Flow {
    Continue,
    Stop(Outcome),
}

struct Run {
    id: String,
    log: Log,
    state: State,
    started: Instant,
    base_ms: u64,
    cancel: CancelToken,
}

impl Run {
    fn record(&mut self, entry: &Entry) -> Result<(), SessionError> {
        self.log.append(entry)?;
        self.state.apply(entry);
        Ok(())
    }

    fn spent(&self) -> Spent {
        let mut spent = self.state.spent;
        spent.wall_ms =
            self.base_ms + u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        spent
    }
}

pub struct Harness {
    registry: Arc<Registry>,
    engine: Arc<Engine>,
    model: Arc<dyn LanguageModel>,
    audit: Mutex<Writer>,
    store: SessionStore,
    clock: Arc<dyn Clock>,
    verifier: Box<dyn Verifier>,
    hooks: Option<Arc<dyn Hooks>>,
    config: HarnessConfig,
    nonces: Mutex<NonceLedger>,
}

fn clip(text: &str) -> String {
    text.chars().take(MAX_MESSAGE_BYTES).collect()
}

fn audit_error(error: &HarnessError) -> Option<&AuditError> {
    match error {
        HarnessError::Audit(inner) => Some(inner),
        _ => None,
    }
}

impl std::fmt::Debug for Harness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Harness").field("role", &self.config.role).finish_non_exhaustive()
    }
}

fn load_nonces(path: &std::path::Path) -> NonceLedger {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_nonces(path: &std::path::Path, ledger: &NonceLedger) -> Result<(), SessionError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let bytes =
        serde_json::to_vec(ledger).map_err(|error| SessionError::Encode(error.to_string()))?;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = std::path::PathBuf::from(temporary);
    let io = |error: std::io::Error| SessionError::Io(error.kind().to_string());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(io)?;
    file.write_all(&bytes).map_err(io)?;
    file.sync_all().map_err(io)?;
    std::fs::rename(&temporary, path).map_err(io)
}

impl Harness {
    pub fn new(
        registry: Arc<Registry>,
        engine: Arc<Engine>,
        model: Arc<dyn LanguageModel>,
        audit: Writer,
        store: SessionStore,
        clock: Arc<dyn Clock>,
        config: HarnessConfig,
    ) -> Self {
        let nonces = load_nonces(&store.nonce_file());
        Self {
            registry,
            engine,
            model,
            audit: Mutex::new(audit),
            store,
            clock,
            verifier: Box::new(PipelineV1::default()),
            hooks: None,
            config,
            nonces: Mutex::new(nonces),
        }
    }

    #[must_use]
    pub fn with_verifier(mut self, verifier: Box<dyn Verifier>) -> Self {
        self.verifier = verifier;
        self
    }

    #[must_use]
    pub fn with_hooks(mut self, hooks: Arc<dyn Hooks>) -> Self {
        self.hooks = Some(hooks);
        self
    }

    pub fn store(&self) -> &SessionStore {
        &self.store
    }

    fn audit(&self, session: &str, event: &Event) -> Result<(), HarnessError> {
        let mut writer = self.audit.lock().unwrap_or_else(PoisonError::into_inner);
        writer.append(self.clock.now(), &Actor::agent(session), event)?;
        Ok(())
    }

    fn actor_note(state: &State) -> BudgetRecord {
        BudgetRecord {
            steps: state.budget.steps,
            tool_calls: state.budget.tool_calls,
            tokens: state.budget.tokens,
            wall_ms: state.budget.wall_ms,
            tool_cost: state.budget.tool_cost,
        }
    }

    pub fn start(&self, id: &str, goal: &str) -> Result<(), HarnessError> {
        let now = self.clock.now();
        let entry = Entry::Started {
            goal: goal.to_owned(),
            role: self.config.role.clone(),
            budget: self.config.budget,
            at: now,
        };
        let state = State::replay(std::slice::from_ref(&entry));
        self.audit(
            id,
            &Event::SessionStarted {
                session: id.to_owned(),
                role: self.config.role.clone(),
                task: Digest::of(goal.as_bytes()),
                tool_catalog: self.registry.catalog_digest(),
                policy: self.engine.store().current().hash(),
                grant: self.config.grant.id.clone(),
                ceiling: self.config.grant.ceiling.to_string(),
                budget: Self::actor_note(&state),
            },
        )?;
        self.store.create(id, &entry)?;
        Ok(())
    }

    fn open(&self, id: &str, cancel: &CancelToken) -> Result<Run, HarnessError> {
        let opened = self.store.open(id)?;
        let base_ms = opened.state.spent.wall_ms;
        Ok(Run {
            id: id.to_owned(),
            log: opened.log,
            state: opened.state,
            started: Instant::now(),
            base_ms,
            cancel: cancel.clone(),
        })
    }

    pub fn state(&self, id: &str) -> Result<State, HarnessError> {
        Ok(self.store.open(id)?.state)
    }

    pub fn run(&self, id: &str, cancel: &CancelToken) -> Result<Outcome, HarnessError> {
        let mut run = self.open(id, cancel)?;
        let outcome = self.drive(&mut run, true);
        Self::close(&mut run, outcome)
    }

    pub fn resume_without_model(
        &self,
        id: &str,
        cancel: &CancelToken,
    ) -> Result<Outcome, HarnessError> {
        let mut run = self.open(id, cancel)?;
        let outcome = self.drive(&mut run, false);
        Self::close(&mut run, outcome)
    }

    fn close(
        run: &mut Run,
        outcome: Result<Outcome, HarnessError>,
    ) -> Result<Outcome, HarnessError> {
        let elapsed = run.spent().wall_ms.saturating_sub(run.base_ms);
        let segment = Entry::Segment { elapsed_ms: elapsed };
        if outcome.as_ref().err().is_none_or(|error| {
            audit_error(error).is_some() || matches!(error, HarnessError::Config(_))
        }) {
            let _ = run.record(&segment);
        }
        outcome
    }

    fn cancelled(&self, run: &Run) -> bool {
        run.cancel.is_cancelled() || self.store.cancel_requested(&run.id)
    }

    fn terminate(&self, run: &mut Run, state: &str, reason: &str) -> Result<(), HarnessError> {
        run.record(&Entry::Terminated { state: state.to_owned(), reason: clip(reason) })?;
        let spent = run.spent();
        self.audit(
            &run.id,
            &Event::SessionFinished {
                session: run.id.clone(),
                state: state.to_owned(),
                steps: spent.steps,
                tool_calls: spent.tool_calls,
                tokens: spent.tokens,
            },
        )
    }

    fn escalate(&self, run: &mut Run, reason: &str) -> Result<Outcome, HarnessError> {
        let spent = run.spent();
        self.audit(
            &run.id,
            &Event::Escalated {
                session: run.id.clone(),
                reason: clip(reason),
                steps: spent.steps,
                tool_calls: spent.tool_calls,
                tokens: spent.tokens,
            },
        )?;
        if let Some(hooks) = &self.hooks {
            hooks.on_escalation(&run.id, reason);
        }
        self.terminate(run, "escalated", reason)?;
        Ok(Outcome::Escalated(clip(reason)))
    }

    fn already_terminal(state: &State) -> Option<Outcome> {
        match state.terminal.as_ref()? {
            Terminal::Finished { answer, verdict, citations } => Some(Outcome::Finished {
                answer: answer.clone(),
                verdict: verdict.clone(),
                citations: citations.clone(),
            }),
            Terminal::Ended { state, reason } => Some(match state.as_str() {
                "cancelled" => Outcome::Cancelled,
                "escalated" | "budget_exhausted" => Outcome::Escalated(reason.clone()),
                _ => Outcome::Failed(reason.clone()),
            }),
        }
    }

    fn drive(&self, run: &mut Run, with_model: bool) -> Result<Outcome, HarnessError> {
        loop {
            if let Some(done) = Self::already_terminal(&run.state) {
                return Ok(done);
            }
            if self.cancelled(run) {
                self.terminate(run, "cancelled", "the operator cancelled the session")?;
                return Ok(Outcome::Cancelled);
            }
            if let Flow::Stop(outcome) = self.process_pending_calls(run)? {
                return Ok(outcome);
            }
            if run.state.terminal.is_some() {
                continue;
            }
            if !with_model {
                return Ok(Outcome::Failed(
                    "no language model is configured in this build".to_owned(),
                ));
            }
            if let Some(kind) = self
                .config
                .budget
                .exhausted(&run.spent())
                .or_else(|| run.state.budget.exhausted(&run.spent()))
            {
                self.terminate(run, "budget_exhausted", kind.name())?;
                return Ok(Outcome::BudgetExhausted(kind));
            }
            let response = match self.ask_model(run)? {
                Ok(response) => response,
                Err(Stopped::Cancelled) => {
                    self.terminate(run, "cancelled", "the operator cancelled the session")?;
                    return Ok(Outcome::Cancelled);
                }
                Err(Stopped::Model(error)) => return Ok(Outcome::Failed(error.to_string())),
            };
            let step = run.state.spent.steps + 1;
            let mut calls = response.calls.clone();
            calls.truncate(MAX_CALLS_PER_STEP);
            let mut used: std::collections::BTreeSet<String> =
                run.state.results.keys().cloned().collect();
            for (index, call) in calls.iter_mut().enumerate() {
                if call.id.is_empty() || call.id.len() > 96 || used.contains(&call.id) {
                    call.id = format!("step-{step}-call-{index}");
                }
                used.insert(call.id.clone());
            }
            if calls.is_empty() {
                calls.push(ModelCall {
                    id: format!("step-{step}-text"),
                    tool: "finish".to_owned(),
                    arguments: json!({ "answer": response.text }),
                });
            }
            let usage = Usage {
                input_tokens: response.usage.input_tokens,
                output_tokens: response.usage.output_tokens,
            };
            let digest = Digest::of(
                canonical_json(&json!({ "text": response.text, "calls": calls })).as_bytes(),
            );
            run.record(&Entry::ModelReplied { step, text: response.text.clone(), calls, usage })?;
            self.audit(
                &run.id,
                &Event::ModelResponded {
                    session: run.id.clone(),
                    step,
                    response: digest,
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    stop: format!("{:?}", response.stop).to_lowercase(),
                },
            )?;
        }
    }

    fn ask_model(&self, run: &mut Run) -> Result<Result<ModelResponse, Stopped>, HarnessError> {
        let now = self.clock.now();
        let specs: Vec<_> = self
            .registry
            .describe(&self.config.grant, now)
            .into_iter()
            .map(|summary| crate::model::ToolSpec {
                name: summary.name,
                description: summary.description,
                input_schema: summary.input_schema,
            })
            .collect();
        let request = context::build(
            &run.state,
            specs,
            self.config.context_bytes,
            self.config.max_output_tokens,
        );
        let step = run.state.spent.steps + 1;
        let request_digest =
            Digest::of(serde_json::to_string(&request).unwrap_or_default().as_bytes());
        self.audit(
            &run.id,
            &Event::ModelRequested {
                session: run.id.clone(),
                step,
                request: request_digest,
                tools_offered: u32::try_from(request.tools.len()).unwrap_or(u32::MAX),
                estimated_input_tokens: u64::try_from(request.messages.len()).unwrap_or(0),
            },
        )?;
        let (sender, receiver) = mpsc::channel();
        let model = Arc::clone(&self.model);
        let token = run.cancel.clone();
        thread::spawn(move || {
            let _ = sender.send(model.complete(&request, &token));
        });
        loop {
            match receiver.recv_timeout(self.config.poll) {
                Ok(Ok(response)) => return Ok(Ok(response)),
                Ok(Err(ModelError::Cancelled)) => return Ok(Err(Stopped::Cancelled)),
                Ok(Err(error)) => {
                    self.audit(
                        &run.id,
                        &Event::ModelFailed {
                            session: run.id.clone(),
                            step,
                            error: Excerpt::of(&error.to_string(), 200),
                        },
                    )?;
                    return Ok(Err(Stopped::Model(error)));
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.cancelled(run) {
                        run.cancel.cancel();
                        return Ok(Err(Stopped::Cancelled));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Ok(Err(Stopped::Model(ModelError::Unavailable(
                        "the model thread ended".to_owned(),
                    ))));
                }
            }
        }
    }

    fn process_pending_calls(&self, run: &mut Run) -> Result<Flow, HarnessError> {
        let calls = run.state.unresolved();
        let mut waiting = false;
        for call in calls {
            if self.cancelled(run) {
                return Ok(Flow::Continue);
            }
            match self.process_call(run, &call)? {
                CallFlow::Done => {}
                CallFlow::Waiting => waiting = true,
                CallFlow::Stop(outcome) => return Ok(Flow::Stop(outcome)),
            }
            if run.state.terminal.is_some() {
                return Ok(Flow::Continue);
            }
        }
        if waiting || run.state.status() == "awaiting_approval" {
            let pending = self.pending_list(&run.state);
            if !pending.is_empty() {
                return Ok(Flow::Stop(Outcome::AwaitingApproval(pending)));
            }
        }
        Ok(Flow::Continue)
    }

    pub fn pending_list(&self, state: &State) -> Vec<PendingApproval> {
        state
            .pending
            .iter()
            .filter(|(_, pending)| pending.resolution.is_none())
            .map(|(call, pending)| PendingApproval {
                call: call.clone(),
                tool: pending.tool.clone(),
                approval: pending.approval.clone(),
                action: pending.action,
                expires_at: pending.expires_at,
            })
            .collect()
    }

    pub fn resolve(
        &self,
        id: &str,
        resolutions: &[Resolution],
    ) -> Result<Vec<String>, HarnessError> {
        let mut opened = self.store.open(id)?;
        let now = self.clock.now();
        let mut notes = Vec::new();
        for resolution in resolutions {
            let Some(pending) = opened.state.pending.get(&resolution.call).cloned() else {
                return Err(HarnessError::NoPending(resolution.call.clone()));
            };
            if pending.resolution.is_some() {
                notes.push(format!("{}: already resolved", resolution.call));
                continue;
            }
            let (granted, approver, outcome) = match &resolution.decision {
                Decided::Grant(approval) => {
                    let checked = {
                        let mut ledger = self.nonces.lock().unwrap_or_else(PoisonError::into_inner);
                        let checked = ledger.consume(approval, &pending.action, now);
                        if checked.is_ok() {
                            save_nonces(&self.store.nonce_file(), &ledger)?;
                        }
                        checked
                    };
                    match checked {
                        Ok(()) => (true, Some(approval.approver.clone()), ApprovalOutcome::Granted),
                        Err(error) => {
                            notes.push(format!("{}: {error}", resolution.call));
                            let outcome = if matches!(error, sysora_tool::ApprovalError::Expired) {
                                ApprovalOutcome::Expired
                            } else {
                                ApprovalOutcome::Denied
                            };
                            (false, Some(approval.approver.clone()), outcome)
                        }
                    }
                }
                Decided::Deny { approver } => {
                    (false, Some(approver.clone()), ApprovalOutcome::Denied)
                }
            };
            self.audit(
                id,
                &Event::ApprovalResolved {
                    session: id.to_owned(),
                    call: resolution.call.clone(),
                    approval: pending.approval.clone(),
                    action: pending.action,
                    outcome,
                    approver: approver.clone(),
                },
            )?;
            let entry = Entry::ApprovalResolved {
                call: resolution.call.clone(),
                approval: pending.approval.clone(),
                granted,
                approver,
            };
            opened.log.append(&entry)?;
            opened.state.apply(&entry);
        }
        Ok(notes)
    }

    fn build_call(&self, call: &ModelCall, derived: &[String]) -> Call {
        let mut built = Call::new(
            &call.id,
            &call.tool,
            call.arguments.clone(),
            &self.config.role,
            self.config.grant.clone(),
        )
        .with_provenance(Provenance::ModelGenerated);
        for name in derived {
            built = built.with_argument_provenance(name, Provenance::Untrusted);
        }
        built
    }

    fn result_error(
        run: &mut Run,
        call: &ModelCall,
        kind: &str,
        message: &str,
        cost: u64,
    ) -> Result<(), HarnessError> {
        run.record(&Entry::ToolDone {
            call: call.id.clone(),
            tool: call.tool.clone(),
            result: ToolResult::Error { kind: kind.to_owned(), message: clip(message) },
            cost,
        })?;
        Ok(())
    }

    fn process_call(&self, run: &mut Run, call: &ModelCall) -> Result<CallFlow, HarnessError> {
        let spent = run.spent();
        if spent.tool_calls >= run.state.budget.tool_calls
            || spent.tool_cost >= run.state.budget.tool_cost
        {
            let kind = if spent.tool_calls >= run.state.budget.tool_calls {
                BudgetKind::ToolCalls
            } else {
                BudgetKind::ToolCost
            };
            self.terminate(run, "budget_exhausted", kind.name())?;
            return Ok(CallFlow::Stop(Outcome::BudgetExhausted(kind)));
        }
        match call.tool.as_str() {
            "plan" => {
                run.record(&Entry::ToolDone {
                    call: call.id.clone(),
                    tool: call.tool.clone(),
                    result: ToolResult::Ok {
                        value: json!({ "noted": true }),
                        evidence: Vec::new(),
                        tainted: Vec::new(),
                    },
                    cost: 0,
                })?;
                self.audit_reserved(run, call, ToolOutcome::Succeeded)?;
                Ok(CallFlow::Done)
            }
            "recall" => self.recall(run, call),
            "finish" => self.finish(run, call),
            _ => self.run_tool(run, call),
        }
    }

    fn audit_reserved(
        &self,
        run: &Run,
        call: &ModelCall,
        outcome: ToolOutcome,
    ) -> Result<(), HarnessError> {
        self.audit(
            &run.id,
            &Event::ToolExecuted {
                session: run.id.clone(),
                call: call.id.clone(),
                tool: call.tool.clone(),
                outcome,
                result: None,
                evidence: Vec::new(),
                duration_ms: 0,
                excerpt: None,
            },
        )
    }

    fn recall(&self, run: &mut Run, call: &ModelCall) -> Result<CallFlow, HarnessError> {
        let target = call.arguments["call"].as_str().unwrap_or("");
        if let Some((_, ToolResult::Ok { value, evidence, tainted })) =
            run.state.results.get(target).cloned()
        {
            run.record(&Entry::ToolDone {
                call: call.id.clone(),
                tool: call.tool.clone(),
                result: ToolResult::Ok { value, evidence, tainted },
                cost: 0,
            })?;
            self.audit_reserved(run, call, ToolOutcome::Succeeded)?;
        } else {
            Self::result_error(run, call, "not_found", "no earlier result has that call id", 0)?;
            self.audit_reserved(run, call, ToolOutcome::Failed)?;
        }
        Ok(CallFlow::Done)
    }

    fn finish(&self, run: &mut Run, call: &ModelCall) -> Result<CallFlow, HarnessError> {
        let answer = match parse_answer(&call.arguments) {
            Ok(answer) => answer,
            Err(message) => return self.refuse_finish(run, call, &message),
        };
        let probes = Probing { harness: self, cancel: run.cancel.clone() };
        let verification = self.verifier.verify(&answer, &run.state, &probes);
        self.audit(
            &run.id,
            &Event::Verification {
                session: run.id.clone(),
                verdict: verification.verdict.name().to_owned(),
                checks: verification.checks.clone(),
            },
        )?;
        match verification.verdict {
            Verdict::Pass => {
                run.record(&Entry::ToolDone {
                    call: call.id.clone(),
                    tool: call.tool.clone(),
                    result: ToolResult::Ok {
                        value: json!({ "accepted": true }),
                        evidence: Vec::new(),
                        tainted: Vec::new(),
                    },
                    cost: 0,
                })?;
                run.record(&Entry::Finished {
                    answer: answer.answer.clone(),
                    verdict: "pass".to_owned(),
                    citations: answer.citations.clone(),
                })?;
                let spent = run.spent();
                self.audit(
                    &run.id,
                    &Event::SessionFinished {
                        session: run.id.clone(),
                        state: "finished".to_owned(),
                        steps: spent.steps,
                        tool_calls: spent.tool_calls,
                        tokens: spent.tokens,
                    },
                )?;
                Ok(CallFlow::Stop(Outcome::Finished {
                    answer: answer.answer,
                    verdict: "pass".to_owned(),
                    citations: answer.citations,
                }))
            }
            Verdict::Fail => {
                let reasons: Vec<String> = verification
                    .checks
                    .iter()
                    .filter(|check| check.outcome == "fail")
                    .map(|check| check.detail.clone())
                    .collect();
                self.refuse_finish(run, call, &reasons.join("; "))
            }
            Verdict::Inconclusive => {
                Self::result_error(
                    run,
                    call,
                    "finish_refused",
                    "the answer could not be verified",
                    0,
                )?;
                let outcome = self.escalate(run, "the answer could not be verified")?;
                Ok(CallFlow::Stop(outcome))
            }
        }
    }

    fn refuse_finish(
        &self,
        run: &mut Run,
        call: &ModelCall,
        message: &str,
    ) -> Result<CallFlow, HarnessError> {
        Self::result_error(run, call, "finish_refused", message, 0)?;
        self.audit_reserved(run, call, ToolOutcome::Failed)?;
        if run.state.finish_failures >= FINISH_RETRIES {
            let outcome = self.escalate(run, "the answer failed verification repeatedly")?;
            return Ok(CallFlow::Stop(outcome));
        }
        Ok(CallFlow::Done)
    }

    fn run_tool(&self, run: &mut Run, call: &ModelCall) -> Result<CallFlow, HarnessError> {
        let digest = sysora_tool::action_digest("call", &call.tool, &call.arguments, None).to_hex();
        let seen = run.state.action_counts.entry(digest).or_insert(0);
        *seen += 1;
        if *seen > REPEAT_LIMIT {
            Self::result_error(run, call, "repeated", "the same call was repeated too often", 0)?;
            let outcome = self.escalate(run, "the model kept repeating the same call")?;
            return Ok(CallFlow::Stop(outcome));
        }
        let derived = match run.state.pending.get(&call.id) {
            Some(pending) => pending.derived.clone(),
            None => taint::derived_arguments(&call.arguments, &run.state.taint),
        };
        let built = self.build_call(call, &derived);
        let now = self.clock.now();
        let prepared = match self.registry.prepare(&built, now) {
            Ok(prepared) => prepared,
            Err(refusal) => {
                self.audit(
                    &run.id,
                    &Event::PolicyDecided {
                        session: run.id.clone(),
                        call: call.id.clone(),
                        tool: clip(&call.tool),
                        decision: sysora_audit::Decision::Deny,
                        rule: None,
                        reason: clip(&refusal.to_string()),
                        policy: None,
                    },
                )?;
                Self::result_error(run, call, "refused", &refusal.to_string(), 0)?;
                return Ok(CallFlow::Done);
            }
        };
        let step = run.state.spent.steps;
        self.audit(
            &run.id,
            &Event::ToolRequested {
                session: run.id.clone(),
                step,
                call: call.id.clone(),
                tool: prepared.tool.clone(),
                risk: prepared.risk.to_string(),
                arguments: Digest::of(canonical_json(&call.arguments).as_bytes()),
                argument_names: built.argument_names(),
                weakest_provenance: prepared.weakest.to_string(),
                grant: self.config.grant.id.clone(),
            },
        )?;
        let resolution = run.state.pending.get(&call.id).and_then(|pending| pending.resolution);
        let mut request = Request::from_prepared(&prepared, now);
        if resolution == Some(true) {
            let same = run
                .state
                .pending
                .get(&call.id)
                .is_some_and(|pending| pending.action == prepared.action);
            if same {
                request = request.approved();
            }
        }
        let authorization = self.engine.authorize(request);
        let (kind, rule, reason) = authorization.evaluation.decision.audit();
        self.audit(
            &run.id,
            &Event::PolicyDecided {
                session: run.id.clone(),
                call: call.id.clone(),
                tool: prepared.tool.clone(),
                decision: kind,
                rule,
                reason: clip(&reason),
                policy: authorization.policy,
            },
        )?;
        let cost = u64::from(prepared.cost.units());
        match authorization.evaluation.decision {
            Decision::Deny { .. } => {
                Self::result_error(run, call, "denied", &reason, 0)?;
                Ok(CallFlow::Done)
            }
            Decision::NeedsApproval { .. } => {
                if resolution == Some(false) {
                    Self::result_error(run, call, "denied", "the approval was refused", 0)?;
                    return Ok(CallFlow::Done);
                }
                if run.state.pending.contains_key(&call.id) {
                    return Ok(CallFlow::Waiting);
                }
                self.request_approval(run, call, &prepared, derived, now)
            }
            Decision::Allow { .. } => self.execute(run, call, &prepared, cost),
        }
    }

    fn request_approval(
        &self,
        run: &mut Run,
        call: &ModelCall,
        prepared: &Prepared,
        derived: Vec<String>,
        now: Timestamp,
    ) -> Result<CallFlow, HarnessError> {
        let approval = format!("approval-{}", call.id);
        let expires_at = now.saturating_add(APPROVAL_LIFETIME);
        run.record(&Entry::ApprovalPending {
            call: call.id.clone(),
            tool: prepared.tool.clone(),
            approval: approval.clone(),
            action: prepared.action,
            expires_at,
            arguments: call.arguments.clone(),
            derived,
        })?;
        self.audit(
            &run.id,
            &Event::ApprovalRequested {
                session: run.id.clone(),
                call: call.id.clone(),
                approval,
                action: prepared.action,
                expires_at,
            },
        )?;
        if let Some(hooks) = &self.hooks {
            hooks.on_approval_needed(&ToolEvent {
                session: &run.id,
                call: &call.id,
                tool: &call.tool,
            });
        }
        Ok(CallFlow::Waiting)
    }

    fn execute(
        &self,
        run: &mut Run,
        call: &ModelCall,
        prepared: &Prepared,
        cost: u64,
    ) -> Result<CallFlow, HarnessError> {
        if let Some(hooks) = &self.hooks
            && let HookVerdict::Block(reason) =
                hooks.before_tool(&ToolEvent { session: &run.id, call: &call.id, tool: &call.tool })
        {
            Self::result_error(run, call, "blocked", &reason, 0)?;
            return Ok(CallFlow::Done);
        }
        if let Some((_, idempotent)) = run.state.started.get(&call.id).cloned()
            && !idempotent
        {
            run.record(&Entry::ToolDone {
                call: call.id.clone(),
                tool: call.tool.clone(),
                result: ToolResult::Unknown,
                cost,
            })?;
            self.audit(
                &run.id,
                &Event::ToolExecuted {
                    session: run.id.clone(),
                    call: call.id.clone(),
                    tool: call.tool.clone(),
                    outcome: ToolOutcome::Unknown,
                    result: None,
                    evidence: Vec::new(),
                    duration_ms: 0,
                    excerpt: None,
                },
            )?;
            let outcome = self.escalate(
                run,
                "a call that changes state may or may not have run before a crash",
            )?;
            return Ok(CallFlow::Stop(outcome));
        }
        run.record(&Entry::ToolStarted {
            call: call.id.clone(),
            tool: call.tool.clone(),
            idempotent: prepared.idempotent,
        })?;
        let started = Instant::now();
        let (outcome, cancelled) = self.run_worker(run, prepared);
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (result, audit_outcome, digest, evidence, excerpt) = self.summarize(prepared, outcome);
        run.record(&Entry::ToolDone {
            call: call.id.clone(),
            tool: call.tool.clone(),
            result,
            cost,
        })?;
        self.audit(
            &run.id,
            &Event::ToolExecuted {
                session: run.id.clone(),
                call: call.id.clone(),
                tool: call.tool.clone(),
                outcome: audit_outcome,
                result: digest,
                evidence,
                duration_ms,
                excerpt,
            },
        )?;
        if cancelled {
            self.terminate(run, "cancelled", "the operator cancelled the session")?;
            return Ok(CallFlow::Stop(Outcome::Cancelled));
        }
        Ok(CallFlow::Done)
    }

    fn summarize(
        &self,
        prepared: &Prepared,
        outcome: Result<sysora_tool::ToolOutput, ToolError>,
    ) -> Summary {
        match outcome {
            Ok(output) => {
                let evidence: Vec<String> =
                    output.evidence.iter().map(ToString::to_string).collect();
                let external = prepared.origin == sysora_tool::Origin::External;
                let tainted = match self.registry.output_schema(&prepared.tool) {
                    Some(schema) => taint::tainted_leaves(&schema, &output.value, external),
                    None => Vec::new(),
                };
                let text = output.value.to_string();
                let excerpt = (prepared.output_sensitivity <= Sensitivity::Aggregate)
                    .then(|| Excerpt::of(&text, 256));
                (
                    ToolResult::Ok { value: output.value, evidence: evidence.clone(), tainted },
                    ToolOutcome::Succeeded,
                    Some(Digest::of(text.as_bytes())),
                    evidence,
                    excerpt,
                )
            }
            Err(error) => {
                let (kind, audit_outcome) = match &error {
                    ToolError::Cancelled => ("cancelled", ToolOutcome::Cancelled),
                    ToolError::Timeout => ("timeout", ToolOutcome::TimedOut),
                    ToolError::Denied(_) => ("denied", ToolOutcome::Failed),
                    _ => ("failed", ToolOutcome::Failed),
                };
                (
                    ToolResult::Error { kind: kind.to_owned(), message: clip(&error.to_string()) },
                    audit_outcome,
                    None,
                    Vec::new(),
                    None,
                )
            }
        }
    }

    fn run_worker(
        &self,
        run: &Run,
        prepared: &Prepared,
    ) -> (Result<sysora_tool::ToolOutput, ToolError>, bool) {
        let (sender, receiver) = mpsc::channel();
        let registry = Arc::clone(&self.registry);
        let clock = Arc::clone(&self.clock);
        let token = run.cancel.clone();
        let owned = prepared.clone();
        thread::spawn(move || {
            let _ = sender.send(registry.execute(&owned, &token, clock.as_ref()));
        });
        let started = Instant::now();
        loop {
            match receiver.recv_timeout(self.config.poll) {
                Ok(result) => return (result, false),
                Err(RecvTimeoutError::Timeout) => {
                    if self.cancelled(run) {
                        run.cancel.cancel();
                        return (Err(ToolError::Cancelled), true);
                    }
                    if started.elapsed() >= prepared.timeout {
                        run.cancel.cancel();
                        return (Err(ToolError::Timeout), false);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return (Err(ToolError::Failed("the tool worker ended".to_owned())), false);
                }
            }
        }
    }
}

enum Stopped {
    Cancelled,
    Model(ModelError),
}

enum CallFlow {
    Done,
    Waiting,
    Stop(Outcome),
}

struct Probing<'a> {
    harness: &'a Harness,
    cancel: CancelToken,
}

impl ProbeRunner for Probing<'_> {
    fn run(&self, tool: &str, arguments: &Value) -> Result<Value, String> {
        let harness = self.harness;
        let now = harness.clock.now();
        let call =
            Call::new("probe", tool, arguments.clone(), "verifier", harness.config.grant.clone())
                .with_provenance(Provenance::ModelGenerated);
        let prepared = harness.registry.prepare(&call, now).map_err(|error| error.to_string())?;
        if prepared.risk.changes_state() {
            return Err("a probe may only read".to_owned());
        }
        let authorization = harness.engine.authorize(Request::from_prepared(&prepared, now));
        if !authorization.evaluation.decision.is_allow() {
            return Err(format!(
                "the probe was not allowed: {}",
                authorization.evaluation.decision.reason()
            ));
        }
        let token = CancelToken::new();
        if self.cancel.is_cancelled() {
            token.cancel();
        }
        harness
            .registry
            .execute(&prepared, &token, harness.clock.as_ref())
            .map(|output| output.value)
            .map_err(|error| error.to_string())
    }
}

type Summary = (ToolResult, ToolOutcome, Option<Digest>, Vec<String>, Option<Excerpt>);
