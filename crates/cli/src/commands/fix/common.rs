use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sysora_agent::{Config, Shutdown};
use sysora_audit::{AuditConfig, PolicyOutcome, Writer};
use sysora_coder::{Environment, JobSettings, Role, RunSettings, SandboxExecutor, default_engine};
use sysora_harness::SessionStore;
use sysora_policy::{Engine, FsResolver, PolicyStore, Trust};
use sysora_redact::Redactor;
use sysora_sandbox::{HelperCommand, Tier};
use sysora_telemetry::Timestamp;
use sysora_tool::{CancelToken, SystemClock};

use super::args::{InfraArgs, LimitArgs, PermissionArgs, TestArgs};
use super::fail;
use crate::{CliError, Locations};

const WATCH: Duration = Duration::from_millis(100);

pub(super) fn redactor(config: &Config) -> Result<Redactor, CliError> {
    let mut stricter = config.privacy.clone();
    stricter.mask_ip_addresses = true;
    stricter.mask_emails = true;
    Ok(Redactor::new(&stricter)?)
}

pub(super) fn role(
    limits: &LimitArgs,
    permissions: Option<&PermissionArgs>,
) -> Result<Role, CliError> {
    let mut role = Role::coder();
    if let Some(steps) = limits.max_steps {
        role.limits.steps = steps;
    }
    if let Some(calls) = limits.max_tool_calls {
        role.limits.tool_calls = calls;
    }
    if let Some(tokens) = limits.max_tokens {
        role.limits.tokens = tokens;
    }
    if let Some(seconds) = limits.wall_seconds {
        role.limits.wall_seconds = seconds;
    }
    if let Some(runs) = limits.max_test_runs {
        role.limits.test_runs = runs;
    }
    if let Some(permissions) = permissions {
        if !permissions.write_prefix.is_empty() {
            role.permissions.write_prefixes.clone_from(&permissions.write_prefix);
        }
        role.permissions.allow_protected = permissions.allow_protected;
        role.permissions.allow_mode_changes = permissions.allow_mode_changes;
    }
    match role.problem() {
        Some(problem) => Err(fail(problem)),
        None => Ok(role),
    }
}

pub(super) fn job(args: &TestArgs) -> Result<JobSettings, CliError> {
    let mut settings = JobSettings::default();
    settings.command_id.clone_from(&args.test_id);
    if let Some(repetitions) = args.repetitions {
        settings.repetitions = repetitions;
    }
    if let Some(seed) = args.seed {
        settings.seed = seed;
    }
    if let Some(seconds) = args.measure_seconds {
        settings.measure_budget = Duration::from_secs(seconds);
    }
    match settings.problem() {
        Some(problem) => Err(fail(problem)),
        None => Ok(settings),
    }
}

fn pair<'a>(entry: &'a str, option: &str) -> Result<(&'a str, &'a str), CliError> {
    match entry.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok((name, value)),
        _ => Err(fail(format!("{option} {entry:?} must look like NAME=VALUE"))),
    }
}

pub(super) fn run_settings(args: &TestArgs) -> Result<RunSettings, CliError> {
    let mut settings = RunSettings::default();
    for entry in &args.env {
        let (name, value) = pair(entry, "--env")?;
        settings.env.insert(name.to_owned(), value.to_owned());
    }
    for entry in &args.program_alias {
        let (name, program) = pair(entry, "--program-alias")?;
        settings.aliases.insert(name.to_owned(), program.to_owned());
    }
    settings.extra_read_only.clone_from(&args.read_only);
    if let Some(seconds) = args.test_timeout {
        settings.limits.wall_time_secs = seconds;
        settings.limits.cpu_time_secs = seconds.saturating_mul(4);
    }
    if let Some(mebibytes) = args.test_memory {
        settings.limits.memory_bytes = mebibytes.saturating_mul(1024 * 1024);
    }
    settings.tier = Tier::parse(&args.tier)
        .ok_or_else(|| fail("--tier must be process, namespace or microvm"))?;
    Ok(settings)
}

pub(super) fn executor(args: &TestArgs) -> Result<Arc<SandboxExecutor>, CliError> {
    let program = std::env::current_exe().map_err(|error| {
        fail(format!("cannot locate this executable to start the sandbox helper: {}", error.kind()))
    })?;
    let settings = run_settings(args)?;
    Ok(Arc::new(SandboxExecutor::detect(HelperCommand::new(program), settings)))
}

fn engine(args: &InfraArgs, role: &Role, at: Timestamp) -> Result<Arc<Engine>, CliError> {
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

fn audit(args: &InfraArgs, locations: &Locations) -> Result<Writer, CliError> {
    let directory = args.audit_dir.clone().unwrap_or_else(|| locations.audit_dir());
    Writer::open(&directory, &AuditConfig::default()).map_err(|error| {
        fail(format!(
            "cannot open the audit log in {}: {error}; create one with `sysora audit init --dir {}`",
            directory.display(),
            directory.display()
        ))
    })
}

pub(super) fn environment(
    args: &InfraArgs,
    role: &Role,
    locations: &Locations,
) -> Result<Environment, CliError> {
    let at = Timestamp::now();
    Ok(Environment {
        engine: engine(args, role, at)?,
        audit: audit(args, locations)?,
        store: SessionStore::new(
            args.sessions_dir.clone().unwrap_or_else(|| locations.sessions_dir()),
        ),
        clock: Arc::new(SystemClock),
    })
}

pub(super) fn watch(shutdown: &Shutdown, done: &AtomicBool, token: &CancelToken) {
    while !done.load(Ordering::Acquire) {
        if shutdown.wait(WATCH) {
            token.cancel();
            break;
        }
    }
}
