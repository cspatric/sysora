use std::io::Write;
use std::sync::Arc;

use serde_json::Value;
use sysora_audit::Actor;
use sysora_executor::{
    ActionRequest, Catalog, Executor, ExecutorConfig, ExecutorError, Outcome as RunOutcome,
    PolicyAuthority,
};
use sysora_policy::{Engine, FsResolver, PolicyStore, Trust};
use sysora_telemetry::Timestamp;
use sysora_tool::{Approval, action_digest};

use super::args::{ActionArgs, RollbackArgs};
use super::{fail, now, operator_id, random_hex};
use crate::{CliError, Locations, Outcome};

const APPROVAL_SECONDS: u64 = 600;

pub fn list(out: &mut dyn Write) -> Result<Outcome, CliError> {
    let catalog = Catalog::builtin();
    writeln!(out, "{:<22} {:<11} {:<10} summary", "action", "risk", "reversible")?;
    for name in catalog.names() {
        if let Some(action) = catalog.get(name) {
            let info = action.info();
            writeln!(
                out,
                "{:<22} {:<11} {:<10} {}",
                info.name,
                info.risk,
                if info.reversible { "yes" } else { "no" },
                info.summary
            )?;
        }
    }
    writeln!(
        out,
        "every action needs a policy rule for `action.<name>`; with no policy file nothing is allowed"
    )?;
    Ok(Outcome::Success)
}

fn open_executor(
    dir: Option<&std::path::PathBuf>,
    allow_user_owned: bool,
    locations: &Locations,
) -> Result<Executor, CliError> {
    let directory = dir.cloned().unwrap_or_else(|| locations.executor_dir());
    let trust = if allow_user_owned { Trust::current_user_allowed() } else { Trust::root_only() };
    let store = Arc::new(PolicyStore::new(locations.policy_file(), trust, Arc::new(FsResolver)));
    let _ = store.reload(now());
    let engine = Arc::new(Engine::new(store));
    let authority =
        PolicyAuthority::with_ledger(engine, directory.join("rate.json")).map_err(fail)?;
    let config = ExecutorConfig::new(&directory);
    Executor::open(&config, Catalog::builtin(), Box::new(authority)).map_err(|error| match error {
        ExecutorError::Audit(_) => fail(format!(
            "the executor has no audit chain in {}: create one with `sysora audit init --dir {}`",
            directory.display(),
            directory.join("audit").display()
        )),
        other => fail(other),
    })
}

fn parse_params(text: &str) -> Result<Value, CliError> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| fail("--params must be a JSON object"))?;
    if value.is_object() { Ok(value) } else { Err(fail("--params must be a JSON object")) }
}

fn print_plan(plan: &sysora_executor::Plan, out: &mut dyn Write) -> Result<(), CliError> {
    if plan.changes.is_empty() {
        writeln!(out, "nothing to change: the target already has the requested state")?;
    }
    for change in &plan.changes {
        writeln!(out, "change {}: {} -> {}", change.target, change.before, change.after)?;
    }
    for note in &plan.notes {
        writeln!(out, "note: {note}")?;
    }
    Ok(())
}

pub fn run(
    args: &ActionArgs,
    approve: Option<&str>,
    dry_run: bool,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let params = parse_params(&args.params)?;
    let mut executor = open_executor(args.dir.as_ref(), args.allow_user_owned, locations)?;
    let at = now();
    let mut request =
        ActionRequest::new(&args.name, params.clone(), Actor::operator(&operator_id()), &args.role);
    if dry_run {
        request = request.dry_run();
    }
    if let Some(hash) = approve {
        let Some(action) = executor.catalog().get(&args.name) else {
            return Err(fail(format!("no action is named `{}`", args.name)));
        };
        let normalized = action.normalize(&params);
        let expected = action_digest("remediation", action.info().name, &normalized, None);
        if !hash.eq_ignore_ascii_case(&expected.to_hex())
            && !expected.to_hex().starts_with(&hash.to_ascii_lowercase())
        {
            return Err(fail(format!(
                "the hash does not match this action and its parameters, which hash to {}",
                expected.to_hex()
            )));
        }
        request = request.approved_by(Approval {
            id: format!("cli-{}", random_hex(4)?),
            action: expected,
            nonce: random_hex(16)?,
            approver: operator_id(),
            granted_at: at,
            expires_at: Timestamp::from_unix_millis(at.as_unix_millis() + APPROVAL_SECONDS * 1_000),
        });
    }
    match executor.run(&request, at) {
        Ok(RunOutcome::DryRun { hash, plan, audit }) => {
            print_plan(&plan, out)?;
            writeln!(out, "hash {}", hash.to_hex())?;
            writeln!(out, "audit {audit}")?;
            Ok(Outcome::Success)
        }
        Ok(RunOutcome::NeedsApproval { hash, reason, audit }) => {
            writeln!(out, "needs approval: {reason}")?;
            writeln!(
                out,
                "approve with: sysora action apply {} --params '<same>' --approve {}",
                args.name,
                hash.to_hex()
            )?;
            writeln!(out, "audit {audit}")?;
            Ok(Outcome::Failure)
        }
        Ok(RunOutcome::Applied(done)) => {
            print_plan(&done.plan, out)?;
            writeln!(
                out,
                "verification: {} ({})",
                if done.verification.verified { "ok" } else { "FAILED" },
                done.verification.detail
            )?;
            if let Some(restoration) = &done.rolled_back {
                writeln!(
                    out,
                    "rolled back automatically: {:?} ({})",
                    restoration.restored, restoration.detail
                )?;
            }
            if let Some(record) = &done.record {
                writeln!(out, "record {record}")?;
            }
            writeln!(out, "audit {}", done.audit)?;
            Ok(Outcome::from_success(done.verification.verified))
        }
        Err(ExecutorError::Refused(refusal)) => {
            writeln!(out, "refused: {refusal}")?;
            Ok(Outcome::Failure)
        }
        Err(error) => Err(fail(error)),
    }
}

pub fn rollback(
    args: &RollbackArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let mut executor = open_executor(args.dir.as_ref(), args.allow_user_owned, locations)?;
    match executor.rollback(&args.record, &Actor::operator(&operator_id()), &args.role, now()) {
        Ok(done) => {
            writeln!(
                out,
                "record {}: {:?} ({})",
                done.record, done.restoration.restored, done.restoration.detail
            )?;
            writeln!(out, "audit {}", done.audit)?;
            Ok(Outcome::from_success(done.restoration.restored == sysora_executor::Restored::Yes))
        }
        Err(ExecutorError::Refused(refusal)) => {
            writeln!(out, "refused: {refusal}")?;
            Ok(Outcome::Failure)
        }
        Err(error) => Err(fail(error)),
    }
}
