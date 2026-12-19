use std::io::Write;
use std::sync::Arc;

use sysora_audit::{AuditConfig, Writer};
use sysora_harness::{
    Decided, Harness, HarnessConfig, LanguageModel, ModelError, ModelRequest, ModelResponse,
    Outcome as RunOutcome, Resolution, SessionStore, Terminal,
};
use sysora_policy::{Engine, FsResolver, PolicyStore, Trust};
use sysora_telemetry::Timestamp;
use sysora_tool::{Approval, CancelToken, Capability, Grant, Registry, RiskClass, SystemClock};

use super::args::{ResumeArgs, SessionIdArgs, SessionListArgs};
use super::{fail, now, operator_id, random_hex};
use crate::{CliError, Locations, Outcome};

const APPROVAL_SECONDS: u64 = 600;

struct NoProvider;

impl LanguageModel for NoProvider {
    fn complete(
        &self,
        _request: &ModelRequest,
        _cancel: &CancelToken,
    ) -> Result<ModelResponse, ModelError> {
        Err(ModelError::Unavailable("no provider is configured in this build".to_owned()))
    }
}

fn store(dir: Option<&std::path::PathBuf>, locations: &Locations) -> SessionStore {
    SessionStore::new(dir.cloned().unwrap_or_else(|| locations.sessions_dir()))
}

pub fn list(
    args: &SessionListArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let store = store(args.dir.as_ref(), locations);
    let ids = store.list().map_err(fail)?;
    if ids.is_empty() {
        writeln!(out, "no sessions in {}", store.dir().display())?;
    }
    for id in ids {
        match store.open(&id) {
            Ok(opened) => writeln!(
                out,
                "{id}  {}  steps {}  tool calls {}",
                opened.state.status(),
                opened.state.spent.steps,
                opened.state.spent.tool_calls
            )?,
            Err(error) => writeln!(out, "{id}  unreadable: {error}")?,
        }
    }
    Ok(Outcome::Success)
}

pub fn show(
    args: &SessionIdArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let opened = store(args.dir.as_ref(), locations).open(&args.id).map_err(fail)?;
    let state = &opened.state;
    writeln!(out, "session {}", args.id)?;
    writeln!(out, "status {}", state.status())?;
    writeln!(out, "role {}", state.role)?;
    writeln!(out, "goal {}", state.goal.chars().take(200).collect::<String>())?;
    writeln!(
        out,
        "spent: steps {}/{}, tool calls {}/{}, tokens {}/{}, tool cost {}/{}",
        state.spent.steps,
        state.budget.steps,
        state.spent.tool_calls,
        state.budget.tool_calls,
        state.spent.tokens,
        state.budget.tokens,
        state.spent.tool_cost,
        state.budget.tool_cost
    )?;
    for (call, pending) in &state.pending {
        let status = match pending.resolution {
            None => "waiting",
            Some(true) => "approved",
            Some(false) => "denied",
        };
        writeln!(
            out,
            "approval {} for call {call} ({}): {status}",
            pending.approval, pending.tool
        )?;
    }
    match &state.terminal {
        Some(Terminal::Finished { answer, verdict, citations }) => writeln!(
            out,
            "finished, verdict {verdict}, citations {}: {}",
            citations.len(),
            answer.chars().take(300).collect::<String>()
        )?,
        Some(Terminal::Ended { state, reason }) => writeln!(out, "ended {state}: {reason}")?,
        None => {}
    }
    if opened.discarded_bytes > 0 {
        writeln!(
            out,
            "note: {} bytes of an incomplete last entry were dropped",
            opened.discarded_bytes
        )?;
    }
    Ok(Outcome::Success)
}

pub fn cancel(
    args: &SessionIdArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    store(args.dir.as_ref(), locations).request_cancel(&args.id).map_err(fail)?;
    writeln!(out, "cancel requested for {}: a running harness stops within a second", args.id)?;
    Ok(Outcome::Success)
}

fn harness(args: &ResumeArgs, locations: &Locations) -> Result<Harness, CliError> {
    let registry = Registry::new();
    sysora_evidence::register_all(&registry, Some(locations.trace_file()), locations.status_file())
        .map_err(fail)?;
    let trust =
        if args.allow_user_owned { Trust::current_user_allowed() } else { Trust::root_only() };
    let policy_store =
        Arc::new(PolicyStore::new(locations.policy_file(), trust, Arc::new(FsResolver)));
    let _ = policy_store.reload(now());
    let engine = Arc::new(Engine::new(policy_store));
    let audit_dir = args.audit_dir.clone().unwrap_or_else(|| locations.audit_dir());
    let writer = Writer::open(&audit_dir, &AuditConfig::default()).map_err(|error| {
        fail(format!("cannot open the audit log in {}: {error}", audit_dir.display()))
    })?;
    let grant = Grant::new(
        "cli-resume",
        &operator_id(),
        vec![Capability::any("status.read"), Capability::any("series.read")],
        RiskClass::Privileged,
    )
    .map_err(fail)?;
    let config = HarnessConfig::new(&args.role, grant);
    Ok(Harness::new(
        Arc::new(registry),
        engine,
        Arc::new(NoProvider),
        writer,
        store(args.session.dir.as_ref(), locations),
        Arc::new(SystemClock),
        config,
    ))
}

pub fn resume(
    args: &ResumeArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let harness = harness(args, locations)?;
    let id = &args.session.id;
    let state = harness.state(id).map_err(fail)?;
    let at = now();
    let mut resolutions = Vec::new();
    for approval_id in args.approve.iter().chain(&args.deny) {
        let Some((call, pending)) =
            state.pending.iter().find(|(_, pending)| &pending.approval == approval_id)
        else {
            return Err(fail(format!("the session has no approval `{approval_id}`")));
        };
        let decision = if args.approve.contains(approval_id) {
            Decided::Grant(Box::new(Approval {
                id: approval_id.clone(),
                action: pending.action,
                nonce: random_hex(16)?,
                approver: operator_id(),
                granted_at: at,
                expires_at: Timestamp::from_unix_millis(
                    at.as_unix_millis() + APPROVAL_SECONDS * 1_000,
                ),
            }))
        } else {
            Decided::Deny { approver: operator_id() }
        };
        resolutions.push(Resolution { call: call.clone(), decision });
    }
    for note in harness.resolve(id, &resolutions).map_err(fail)? {
        writeln!(out, "approval not accepted: {note}")?;
    }
    let outcome = harness.resume_without_model(id, &CancelToken::new()).map_err(fail)?;
    match &outcome {
        RunOutcome::AwaitingApproval(list) => {
            for pending in list {
                writeln!(
                    out,
                    "waiting for approval {} of call {} ({})",
                    pending.approval, pending.call, pending.tool
                )?;
            }
        }
        RunOutcome::Failed(reason) => {
            writeln!(out, "the approved calls were run; the session cannot go on: {reason}")?;
        }
        other => writeln!(out, "{other:?}")?,
    }
    Ok(Outcome::Success)
}
