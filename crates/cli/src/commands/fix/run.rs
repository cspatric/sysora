use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;

use sysora_agent::Shutdown;
use sysora_coder::{
    Coder, DryRun, ExecutorInfo, JobSettings, ModelHandle, Report, Status, TestExecutor, ToolInfo,
    check_output_directory, descriptors, dry_run, prepare, render_json, write_artifacts,
};
use sysora_provider::Cancel;
use sysora_redact::Redactor;
use sysora_tool::CancelToken;

use super::args::FixArgs;
use super::common::{environment, executor, job, redactor, role, watch};
use super::{fail, source};
use crate::{CliError, Context, Locations, Outcome};

fn workspace_root(args: &FixArgs, locations: &Locations) -> PathBuf {
    args.target
        .workspace_root
        .clone()
        .unwrap_or_else(|| locations.state_dir().join("coder").join("workspaces"))
}

fn output_directory(args: &FixArgs, locations: &Locations) -> PathBuf {
    args.target
        .output
        .clone()
        .unwrap_or_else(|| locations.state_dir().join("coder").join("artifacts"))
}

fn print_dry_run(dry: &DryRun, json: bool, out: &mut dyn Write) -> Result<(), CliError> {
    if json {
        serde_json::to_writer_pretty(&mut *out, dry)?;
        writeln!(out)?;
        return Ok(());
    }
    writeln!(
        out,
        "dry run of the coder on incident {}: nothing is sent, no test is run, nothing is written",
        dry.incident.id
    )?;
    writeln!(
        out,
        "source    {} files, {} bytes copied to a private workspace that is removed again",
        dry.source.files, dry.source.bytes
    )?;
    writeln!(
        out,
        "location  {}",
        if dry.located {
            dry.location.summary().replace('\n', "\n          ")
        } else {
            "no candidate file was found from the incident".to_owned()
        }
    )?;
    writeln!(out, "tests     {} test commands discovered", dry.tests.discovered)?;
    for command in &dry.commands {
        let marker = match &dry.tests.command {
            Some(chosen) if chosen.id == command.id => "*",
            _ => " ",
        };
        writeln!(out, "          {marker} {}: {}", command.id, command.command)?;
    }
    writeln!(
        out,
        "executor  {} tier {} backend {}",
        dry.tests.executor.kind,
        dry.tests.executor.tier.as_deref().unwrap_or("none available"),
        dry.tests.executor.backend.as_deref().unwrap_or("none")
    )?;
    writeln!(
        out,
        "limits    {} steps, {} tool calls, {} tokens, {} s, {} test runs; {} repetitions with seed {}",
        dry.limits.steps,
        dry.limits.tool_calls,
        dry.limits.tokens,
        dry.limits.wall_seconds,
        dry.limits.test_runs,
        dry.repetitions,
        dry.seed
    )?;
    let names: Vec<&str> = dry.tools.iter().map(|tool| tool.name.as_str()).collect();
    writeln!(out, "tools     {}", names.join(", "))?;
    writeln!(
        out,
        "write     under {}; protected files {}, mode changes {}",
        dry.permissions.write_prefixes.join(", "),
        if dry.permissions.allow_protected { "allowed" } else { "refused" },
        if dry.permissions.allow_mode_changes { "allowed" } else { "refused" }
    )?;
    writeln!(out, "\n--- instructions ---\n{}", dry.instructions)?;
    writeln!(out, "\n--- goal ---\n{}", dry.goal_preview)?;
    Ok(())
}

fn outcome(report: &Report) -> Outcome {
    match report.status {
        Status::Verified => Outcome::Success,
        Status::Unverified => Outcome::Unverified,
        Status::NoPatch | Status::NotVerifiable => Outcome::NoFix,
        Status::Cancelled => Outcome::Interrupted,
    }
}

fn finish(
    report: &Report,
    json: bool,
    redactor: &Redactor,
    directory: &Path,
    kept: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if json {
        out.write_all(&render_json(report, redactor).map_err(fail)?)?;
        return Ok(outcome(report));
    }
    write!(out, "{}", redactor.redact(&report.render()).text)?;
    let names = &report.artifacts;
    for (label, name) in
        [("patch", &names.patch), ("report", &names.report), ("summary", &names.summary)]
    {
        if let Some(name) = name {
            writeln!(out, "{label} written to {}", directory.join(name).display())?;
        }
    }
    if let Some(path) = kept {
        writeln!(out, "private copies kept in {}", path.display())?;
    }
    Ok(outcome(report))
}

fn tools() -> Vec<ToolInfo> {
    descriptors().iter().map(ToolInfo::of).collect()
}

pub(super) fn execute(
    args: &FixArgs,
    config_flag: Option<&Path>,
    providers: Option<&Path>,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let context = Context::load(config_flag)?;
    let redactor = redactor(&context.config)?;
    let incident = source::load(args)?;
    let role = role(&args.limits, Some(&args.permissions))?;
    let settings: JobSettings = job(&args.tests)?;
    let executor = executor(&args.tests)?;
    let repository = args
        .target
        .repo
        .as_deref()
        .ok_or_else(|| fail("--repo names the repository to fix and is needed"))?;
    let root = workspace_root(args, locations);
    let directory = output_directory(args, locations);
    check_output_directory(&directory, repository).map_err(fail)?;
    if args.dry_run {
        let prepared = prepare(incident, repository, args.target.rev.as_deref(), &root, settings)
            .map_err(fail)?;
        let info: ExecutorInfo = executor.info();
        let dry = dry_run(&prepared, &role, tools(), info, &redactor);
        print_dry_run(&dry, args.json, out)?;
        return Ok(Outcome::Success);
    }
    let environment = environment(&args.infra, &role, locations)?;
    let gateway = Arc::new(crate::providers::gateway(providers, &role.name, None)?);
    let model = ModelHandle::connect(&gateway, &role, &Cancel::new()).map_err(fail)?;
    let coder = Coder::new(role, environment, model).map_err(fail)?;
    let prepared =
        prepare(incident, repository, args.target.rev.as_deref(), &root, settings).map_err(fail)?;
    let kept = args.target.keep_workspace.then(|| prepared.workspace.keep());
    let shutdown = Shutdown::listen()?;
    let token = CancelToken::new();
    let done = AtomicBool::new(false);
    let shared: Arc<dyn TestExecutor> = executor;
    let run = thread::scope(|scope| {
        scope.spawn(|| watch(&shutdown, &done, &token));
        let run = coder.run(prepared, shared, &token);
        done.store(true, std::sync::atomic::Ordering::Release);
        run
    })
    .map_err(fail)?;
    let mut report = run.report;
    write_artifacts(&mut report, run.patch.as_deref(), &directory, repository, &redactor)
        .map_err(fail)?;
    finish(&report, args.json, &redactor, &directory, kept.as_deref(), out)
}
