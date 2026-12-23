use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};
use sysora_sandbox::{
    Backend, Choice, ExitState, HelperCommand, Request, Sandbox, Settings, State, Tier,
};

use super::{ToolingError, print_json};
use crate::args::Format;
use crate::{CliError, Outcome};

#[derive(Debug, Args)]
pub struct CheckArgs {
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    #[arg(
        long,
        value_name = "TIER",
        default_value = "namespace",
        help = "The weakest tier that is acceptable: process, namespace or microvm. The command is refused when no backend reaches it"
    )]
    pub tier: String,
    #[arg(
        long,
        value_name = "BACKEND",
        help = "Force one backend instead of choosing the strongest"
    )]
    pub backend: Option<String>,
    #[arg(
        long,
        value_name = "DIR",
        default_value = ".",
        help = "A directory that the command can read and write, shown as /work"
    )]
    pub workspace: PathBuf,
    #[arg(long = "read-only", value_name = "PATH", help = "An extra path the command can read")]
    pub read_only: Vec<PathBuf>,
    #[arg(long = "env", value_name = "NAME=VALUE", help = "An environment variable to pass")]
    pub env: Vec<String>,
    #[arg(long, value_name = "SECONDS", help = "Wall clock limit, 60 by default")]
    pub timeout: Option<u64>,
    #[arg(long, value_name = "MIB", help = "Memory limit in MiB, 2048 by default")]
    pub memory: Option<u64>,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
    #[arg(
        last = true,
        required = true,
        value_name = "COMMAND",
        help = "The command and its arguments"
    )]
    pub command: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum SandboxCommand {
    #[command(about = "Test every sandbox backend on this host and report what each one enforces")]
    Check(CheckArgs),
    #[command(about = "Run a command inside the sandbox and print a structured result")]
    Run(RunArgs),
}

pub fn helper_dispatch(arguments: &[OsString]) -> Option<ExitCode> {
    let stage = arguments.get(1)?.to_str()?;
    if stage != "stage1" && stage != "stage2" {
        return None;
    }
    let text: Vec<String> =
        arguments.iter().skip(1).map(|argument| argument.to_string_lossy().into_owned()).collect();
    Some(sysora_sandbox::helper_main(&text))
}

pub(crate) fn detect() -> Result<Sandbox, ToolingError> {
    let program = std::env::current_exe()
        .map_err(|error| ToolingError::failed("cannot locate this executable", error))?;
    Ok(Sandbox::detect(HelperCommand::new(program)))
}

pub(crate) fn execute(command: SandboxCommand, out: &mut dyn Write) -> Result<Outcome, CliError> {
    match command {
        SandboxCommand::Check(args) => check(&args, out),
        SandboxCommand::Run(args) => run(&args, out),
    }
}

fn check(args: &CheckArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let sandbox = detect()?;
    let report = sandbox.report();
    if args.format == Format::Json {
        print_json(out, report)?;
    } else {
        writeln!(out, "architecture: {}", report.architecture)?;
        for status in &report.backends {
            let (word, detail) = match &status.state {
                State::Available(detail) => ("available", detail),
                State::Unavailable(detail) => ("unavailable", detail),
            };
            writeln!(
                out,
                "{:<18} tier {:<9} {word}: {detail}",
                status.backend.label(),
                status.tier.label()
            )?;
        }
        let cgroup = match &report.cgroup {
            State::Available(detail) => format!("available: {detail}"),
            State::Unavailable(detail) => format!("unavailable: {detail}"),
        };
        writeln!(out, "cgroup accounting: {cgroup}")?;
        for note in &report.notes {
            writeln!(out, "note: {note}")?;
        }
        writeln!(out, "strongest available tier: {}", report.describe_best())?;
    }
    Ok(Outcome::from_success(report.best_tier().is_some()))
}

fn settings_of(args: &RunArgs) -> Result<Settings, ToolingError> {
    let mut settings = Settings::default();
    for entry in &args.env {
        let (name, value) = entry
            .split_once('=')
            .ok_or_else(|| ToolingError::Usage(format!("--env {entry:?} must be NAME=VALUE")))?;
        settings.env.insert(name.to_owned(), value.to_owned());
    }
    settings.extra_read_only.clone_from(&args.read_only);
    if let Some(seconds) = args.timeout {
        settings.limits.wall_time_secs = seconds;
        settings.limits.cpu_time_secs = seconds;
    }
    if let Some(mebibytes) = args.memory {
        settings.limits.memory_bytes = mebibytes.saturating_mul(1024 * 1024);
    }
    Ok(settings)
}

fn run(args: &RunArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let required_tier = Tier::parse(&args.tier).ok_or_else(|| {
        ToolingError::Usage("--tier must be process, namespace or microvm".to_owned())
    })?;
    let backend = args
        .backend
        .as_deref()
        .map(|name| {
            Backend::parse(name).ok_or_else(|| {
                ToolingError::Usage(format!("--backend {name:?} is not a known backend"))
            })
        })
        .transpose()?;
    let request = Request {
        argv: args.command.clone(),
        workspace: args.workspace.clone(),
        settings: settings_of(args)?,
    };
    let sandbox = detect()?;
    let result = sandbox
        .run(&request, &Choice { required_tier, backend, use_cgroup: true })
        .map_err(|error| ToolingError::failed("the sandbox refused the command", error))?;
    if args.format == Format::Json {
        print_json(out, &result)?;
    } else {
        writeln!(out, "backend: {} (tier {})", result.backend.label(), result.tier.label())?;
        match &result.exit {
            ExitState::Exited { code } => writeln!(out, "exit: {code}")?,
            ExitState::Signaled { signal } => writeln!(out, "killed by signal {signal}")?,
            ExitState::TimedOut => writeln!(out, "stopped: the wall clock limit was reached")?,
            ExitState::SpawnFailed { message } => writeln!(out, "could not start: {message}")?,
        }
        writeln!(out, "duration: {} ms", result.duration_ms)?;
        for item in &result.enforcement {
            writeln!(out, "enforcement {}: {:?}", item.name, item.state)?;
        }
        writeln!(out, "--- stdout{}", if result.stdout.truncated { " (truncated)" } else { "" })?;
        writeln!(out, "{}", result.stdout.text)?;
        writeln!(out, "--- stderr{}", if result.stderr.truncated { " (truncated)" } else { "" })?;
        writeln!(out, "{}", result.stderr.text)?;
    }
    Ok(Outcome::from_success(result.succeeded()))
}
