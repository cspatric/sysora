use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use sysora_agent::{Config, Shutdown};
use sysora_audit::{AuditConfig, PolicyOutcome, Writer};
use sysora_harness::SessionStore;
use sysora_policy::{Engine, FsResolver, PolicyStore, Trust};
use sysora_provider::Cancel;
use sysora_reasoner::{
    DryRun, Environment, Export, ModelHandle, Reasoner, Report, Role, Status, TOOL_PROBE_RUN,
    append_trajectory, default_engine, dry_run, redactor, trajectory_line,
};
use sysora_telemetry::Timestamp;
use sysora_tool::{CancelToken, SystemClock};

use super::args::ReasonArgs;
use super::{fail, source};
use crate::args::Format;
use crate::{CliError, Context, Locations, Outcome};

const WATCH: Duration = Duration::from_millis(100);

fn role(args: &ReasonArgs) -> Result<Role, CliError> {
    let mut role = Role::reasoner();
    if let Some(steps) = args.max_steps {
        role.limits.steps = steps;
    }
    if let Some(calls) = args.max_tool_calls {
        role.limits.tool_calls = calls;
    }
    if let Some(tokens) = args.max_tokens {
        role.limits.tokens = tokens;
    }
    if let Some(seconds) = args.wall_seconds {
        role.limits.wall_seconds = seconds;
    }
    if let Some(tokens) = args.context_tokens {
        role.context.max_tokens = tokens;
    }
    if let Some(probes) = args.max_probes {
        role.allowance.max_probes = probes;
    }
    if let Some(cost) = args.max_probe_cost {
        role.allowance.max_cost = cost;
    }
    role.allowance.allow_sensitive = args.allow_sensitive_probes;
    if args.no_probes {
        role.tools.retain(|tool| tool != TOOL_PROBE_RUN);
    }
    match role.problem() {
        Some(problem) => Err(fail(problem)),
        None => Ok(role),
    }
}

fn engine(args: &ReasonArgs, role: &Role, at: Timestamp) -> Result<Arc<Engine>, CliError> {
    let Some(path) = &args.policy else {
        return default_engine(role, at).map_err(fail);
    };
    let trust = if args.allow_user_owned_policy {
        Trust::current_user_allowed()
    } else {
        Trust::root_only()
    };
    let store = Arc::new(PolicyStore::new(path.clone(), trust, Arc::new(FsResolver)));
    let report = store.reload(at);
    if !matches!(report.outcome, PolicyOutcome::Loaded | PolicyOutcome::Reloaded) {
        return Err(fail(format!(
            "the policy file {} cannot be used: {}",
            path.display(),
            report.reason.unwrap_or_else(|| "it was not loaded".to_owned())
        )));
    }
    Ok(Arc::new(Engine::new(store)))
}

fn audit(args: &ReasonArgs, locations: &Locations) -> Result<Writer, CliError> {
    let directory = args.audit_dir.clone().unwrap_or_else(|| locations.audit_dir());
    Writer::open(&directory, &AuditConfig::default()).map_err(|error| {
        fail(format!(
            "cannot open the audit log in {}: {error}; create one with `sysora audit init --dir {}`",
            directory.display(),
            directory.display()
        ))
    })
}

fn watch(shutdown: &Shutdown, done: &AtomicBool, token: &CancelToken) {
    while !done.load(Ordering::Acquire) {
        if shutdown.wait(WATCH) {
            token.cancel();
            break;
        }
    }
}

fn print_dry_run(dry: &DryRun, format: Format, out: &mut dyn Write) -> Result<(), CliError> {
    if format == Format::Json {
        serde_json::to_writer_pretty(&mut *out, dry)?;
        writeln!(out)?;
        return Ok(());
    }
    writeln!(
        out,
        "dry run of the reasoner on case {}: nothing is sent and nothing is written",
        dry.case_id
    )?;
    writeln!(
        out,
        "context   about {} of {} tokens, {} evidence ids, {} redactions, {}",
        dry.context.estimated_tokens,
        dry.context.budget_tokens,
        dry.context.evidence_ids,
        dry.context.redactions,
        if dry.fits { "it fits" } else { "it does not fit, the session would not start" }
    )?;
    writeln!(
        out,
        "limits    {} steps, {} tool calls, {} tokens, {} s, {} output tokens per reply",
        dry.steps, dry.tool_calls, dry.session_tokens, dry.wall_seconds, dry.max_output_tokens
    )?;
    let names: Vec<&str> = dry.tools.iter().map(|tool| tool.name.as_str()).collect();
    writeln!(
        out,
        "tools     {}",
        if names.is_empty() { "none".to_owned() } else { names.join(", ") }
    )?;
    writeln!(
        out,
        "probes    at most {} with a total cost of {} and {} ms of CPU: {}",
        dry.max_probes,
        dry.probe_cost,
        dry.probe_cpu_millis,
        if dry.permitted_probes.is_empty() {
            "none".to_owned()
        } else {
            dry.permitted_probes.join(", ")
        }
    )?;
    writeln!(out, "\n--- instructions ---\n{}", dry.instructions)?;
    writeln!(out, "\n--- goal ---\n{}", dry.goal)?;
    Ok(())
}

fn finish(report: &Report, format: Format, out: &mut dyn Write) -> Result<Outcome, CliError> {
    match format {
        Format::Json => writeln!(out, "{}", report.to_json())?,
        Format::Text => write!(out, "{}", report.to_text())?,
    }
    Ok(match report.status {
        Status::Verified => Outcome::Success,
        Status::Escalated => Outcome::Escalated,
        Status::Cancelled => Outcome::Interrupted,
    })
}

fn export(
    args: &ReasonArgs,
    config: &Config,
    role: &Role,
    report: &Report,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let (Some(path), Some(source)) = (&args.export_trajectory, args.trajectory_source) else {
        return Ok(());
    };
    let store =
        SessionStore::new(args.sessions_dir.clone().unwrap_or_else(|| locations.sessions_dir()));
    let opened = store
        .open(&report.session)
        .map_err(|error| fail(format!("cannot read the session back: {error}")))?;
    let export = Export {
        report,
        state: &opened.state,
        role,
        source: source.source(),
        terms: args.trajectory_terms.terms(),
        created_at: Timestamp::now(),
    };
    let line = trajectory_line(&export, &redactor(&config.privacy).map_err(fail)?).map_err(fail)?;
    append_trajectory(path, &line).map_err(fail)?;
    if args.format == Format::Text {
        writeln!(out, "trajectory appended to {}", path.display())?;
    }
    Ok(())
}

fn logs(config: &Config) -> Vec<PathBuf> {
    config.investigation.log_files.iter().map(Into::into).collect()
}

pub(super) fn execute(
    args: &ReasonArgs,
    config_flag: Option<&Path>,
    providers: Option<&Path>,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let context = Context::load(config_flag)?;
    let config = &context.config;
    let case = source::load(args, config)?;
    let role = role(args)?;
    let exported = role.clone();
    let redactor = redactor(&config.privacy).map_err(fail)?;
    if args.dry_run {
        let dry = dry_run(&role, &redactor, &case).map_err(fail)?;
        print_dry_run(&dry, args.format, out)?;
        return Ok(Outcome::Success);
    }
    let at = Timestamp::now();
    let gateway = Arc::new(crate::providers::gateway(providers, &role.name, None)?);
    let model = ModelHandle::connect(&gateway, &role, &Cancel::new()).map_err(fail)?;
    let environment = Environment {
        engine: engine(args, &role, at)?,
        audit: audit(args, locations)?,
        store: SessionStore::new(
            args.sessions_dir.clone().unwrap_or_else(|| locations.sessions_dir()),
        ),
        clock: Arc::new(SystemClock),
        redactor,
    };
    let reasoner = Reasoner::new(role, environment, model).map_err(fail)?;
    let shutdown = Shutdown::listen()?;
    let token = CancelToken::new();
    let done = AtomicBool::new(false);
    let report = thread::scope(|scope| {
        scope.spawn(|| watch(&shutdown, &done, &token));
        let report = reasoner.run_on_host(&case, &config.paths, logs(config), &token);
        done.store(true, Ordering::Release);
        report
    })
    .map_err(fail)?;
    let outcome = finish(&report, args.format, out)?;
    export(args, config, &exported, &report, locations, out)?;
    Ok(outcome)
}
