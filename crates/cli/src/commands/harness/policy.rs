use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use sysora_policy::{
    Decision, FsResolver, Policy, PolicyStore, StepResult, Trust, describe, load_policy,
    parse_calls, read_trusted, simulate as run_simulation,
};
use sysora_tool::{Registry, Sensitivity, ToolFacts};

use super::args::{CheckArgs, ShowPolicyArgs, SimulateArgs};
use super::{fail, now};
use crate::{CliError, Locations, Outcome};

const MAX_POLICY_BYTES: u64 = 256 * 1024;
const MAX_CALLS_BYTES: u64 = 1024 * 1024;

fn read_limited(path: &Path, limit: u64) -> Result<String, CliError> {
    let file = std::fs::File::open(path)
        .map_err(|error| fail(format!("cannot read {}: {}", path.display(), error.kind())))?;
    let mut text = String::new();
    file.take(limit + 1)
        .read_to_string(&mut text)
        .map_err(|error| fail(format!("cannot read {}: {}", path.display(), error.kind())))?;
    if text.len() as u64 > limit {
        return Err(fail(format!("{} is larger than {limit} bytes", path.display())));
    }
    Ok(text)
}

fn print_lines(lines: &[String], out: &mut dyn Write) -> Result<(), CliError> {
    for line in lines {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

pub fn check(args: &CheckArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let text = read_limited(&args.file, MAX_POLICY_BYTES)?;
    let at = now();
    let policy = match Policy::parse(&text, at, &FsResolver) {
        Ok(policy) => policy,
        Err(error) => {
            writeln!(out, "invalid: {error}")?;
            return Ok(Outcome::Failure);
        }
    };
    print_lines(&describe(&policy, at), out)?;
    for warning in policy.warnings() {
        writeln!(out, "warning: {warning:?}")?;
    }
    match read_trusted(&args.file, &Trust::root_only(), MAX_POLICY_BYTES) {
        Ok(_) => writeln!(
            out,
            "permissions: this file would be accepted as the policy of a system installation"
        )?,
        Err(error) => writeln!(
            out,
            "permissions: this file would not be accepted as the policy in force: {error}"
        )?,
    }
    Ok(Outcome::Success)
}

fn fill_roles(value: &mut Value, role: &str) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| fill_roles(item, role)),
        Value::Object(map) => {
            if let Some(calls) = map.get_mut("calls") {
                fill_roles(calls, role);
            } else {
                map.entry("role").or_insert_with(|| Value::String(role.to_owned()));
            }
        }
        _ => {}
    }
}

pub(crate) fn known_tools(locations: &Locations) -> BTreeMap<String, ToolFacts> {
    let registry = Registry::new();
    let _ = sysora_evidence::register_all(
        &registry,
        Some(locations.trace_file()),
        locations.status_file(),
    );
    let mut facts: BTreeMap<String, ToolFacts> = registry
        .names()
        .into_iter()
        .filter_map(|name| registry.facts(&name).map(|known| (name, known)))
        .collect();
    for name in sysora_executor::Catalog::builtin().names() {
        if let Some(action) = sysora_executor::Catalog::builtin().get(name) {
            let info = action.info();
            facts.insert(
                format!("action.{name}"),
                ToolFacts {
                    risk: info.risk,
                    sensitivity: Sensitivity::Aggregate,
                    reversible: info.reversible,
                },
            );
        }
    }
    facts
}

pub fn simulate(
    args: &SimulateArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let text = read_limited(&args.file, MAX_POLICY_BYTES)?;
    let at = now();
    let policy = Policy::parse(&text, at, &FsResolver).map_err(fail)?;
    let calls_text = read_limited(&args.calls, MAX_CALLS_BYTES)?;
    let mut value: Value = serde_json::from_str(&calls_text)
        .map_err(|error| fail(format!("the calls file is not JSON: {error}")))?;
    fill_roles(&mut value, &args.role);
    let calls = parse_calls(&value.to_string()).map_err(fail)?;
    let results =
        run_simulation(&policy, &calls, &known_tools(locations), &FsResolver, at).map_err(fail)?;
    for result in &results {
        let decision = &result.evaluation.decision;
        let verdict = match decision {
            Decision::Allow { .. } => "allow",
            Decision::NeedsApproval { .. } => "needs approval",
            Decision::Deny { .. } => "deny",
        };
        writeln!(
            out,
            "{} {} {} {}: {} ({})",
            result.index,
            result.id,
            result.role,
            result.tool,
            verdict,
            decision.reason()
        )?;
        for step in &result.evaluation.trail {
            if let StepResult::Missed(miss) = &step.result
                && miss.concerns_the_call()
            {
                writeln!(out, "    rule {} did not apply: {miss:?}", step.rule)?;
            }
        }
        for note in &result.notes {
            writeln!(out, "    note: {note}")?;
        }
    }
    Ok(Outcome::Success)
}

pub fn show(
    args: &ShowPolicyArgs,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let trust =
        if args.allow_user_owned { Trust::current_user_allowed() } else { Trust::root_only() };
    let path = locations.policy_file();
    let at = now();
    match load_policy(&path, &trust, &FsResolver, at) {
        Ok(policy) => {
            writeln!(out, "policy file {}", path.display())?;
            print_lines(&describe(&policy, at), out)?;
            Ok(Outcome::Success)
        }
        Err(error) => {
            writeln!(
                out,
                "no valid policy is in force at {}, every request is denied: {error}",
                path.display()
            )?;
            let _ = PolicyStore::new(path, trust, Arc::new(FsResolver));
            Ok(Outcome::Failure)
        }
    }
}
