use std::fs;
use std::io::Write;
use std::path::PathBuf;

use clap::Args;

use super::common::GuardArguments;
use crate::LabError;
use crate::engine::interrupt_flag;
use crate::overhead::{self, Options, Scenario};

#[derive(Debug, Args)]
pub struct OverheadArguments {
    #[command(flatten)]
    pub guard: GuardArguments,
    #[arg(long)]
    pub agent: PathBuf,
    #[arg(long)]
    pub out: PathBuf,
    #[arg(long)]
    pub work: PathBuf,
    #[arg(long, default_value_t = 10)]
    pub pairs: u32,
    #[arg(long, default_value_t = 30)]
    pub seconds: u64,
    #[arg(long, default_value_t = 1)]
    pub interval: u32,
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    #[arg(long = "scenario", value_name = "idle|web|memory-pressure")]
    pub scenarios: Vec<String>,
}

#[derive(Debug, Args)]
pub struct CompareArguments {
    #[arg(long)]
    pub base: PathBuf,
    #[arg(long)]
    pub head: PathBuf,
    #[arg(long, default_value_t = 10.0)]
    pub threshold: f64,
}

pub fn overhead(arguments: &OverheadArguments, out: &mut dyn Write) -> Result<(), LabError> {
    let (_report, _paths) = super::common::checked(&arguments.guard)?;
    let mut scenarios = Vec::new();
    for name in &arguments.scenarios {
        scenarios.push(
            Scenario::parse(name)
                .ok_or_else(|| LabError::invalid(format!("{name} is not a scenario")))?,
        );
    }
    if scenarios.is_empty() {
        scenarios = Scenario::ALL.to_vec();
    }
    fs::create_dir_all(&arguments.work).map_err(|error| LabError::io(&arguments.work, error))?;
    let options = Options {
        agent: arguments.agent.clone(),
        exe: std::env::current_exe().map_err(LabError::Output)?,
        work: arguments.work.clone(),
        pairs: arguments.pairs,
        seconds: arguments.seconds,
        interval_seconds: arguments.interval,
        seed: arguments.seed,
        scenarios,
    };
    let report = overhead::measure(&options, &interrupt_flag()?)?;
    overhead::write(&arguments.out, &report)?;
    writeln!(out, "wrote {}", arguments.out.display()).map_err(LabError::Output)
}

pub fn compare(arguments: &CompareArguments, out: &mut dyn Write) -> Result<(), LabError> {
    let base = overhead::read(&arguments.base)?;
    let head = overhead::read(&arguments.head)?;
    let rows = overhead::compare(&base, &head, arguments.threshold)?;
    let mut failed = false;
    for row in &rows {
        let change = row
            .change_percent
            .map_or_else(|| "not comparable".to_owned(), |value| format!("{value:+.1}%"));
        let verdict = if row.exceeds { "EXCEEDS" } else { "ok" };
        writeln!(out, "{}\t{}\t{}\t{verdict}", row.scenario, row.metric, change)
            .map_err(LabError::Output)?;
        failed |= row.exceeds;
    }
    if failed {
        return Err(LabError::invalid(format!(
            "the cost rose by more than {}%",
            arguments.threshold
        )));
    }
    Ok(())
}

#[derive(Debug, Args)]
pub struct AuditArguments {
    #[arg(long)]
    pub agent: PathBuf,
    #[arg(long)]
    pub work: PathBuf,
    #[arg(long)]
    pub out: PathBuf,
    #[arg(long, default_value_t = 30)]
    pub seconds: u64,
}

pub fn audit(arguments: &AuditArguments, out: &mut dyn Write) -> Result<(), LabError> {
    let report = crate::audit::audit(&crate::audit::Options {
        agent: arguments.agent.clone(),
        work: arguments.work.clone(),
        seconds: arguments.seconds,
    })?;
    overhead::write(&arguments.out, &report)?;
    writeln!(
        out,
        "{} calls, {} programs executed, {} writes outside the work directory, {} connections: {}",
        report.calls,
        report.executed.len(),
        report.writes_outside.len(),
        report.connects.len(),
        if report.clean { "clean" } else { "not clean" }
    )
    .map_err(LabError::Output)
}

#[derive(Debug, Args)]
pub struct CaptureArguments {
    #[arg(long)]
    pub out: PathBuf,
    #[arg(long)]
    pub name: String,
    #[arg(long, default_value = "captured on one host")]
    pub note: String,
}

pub fn capture(arguments: &CaptureArguments, out: &mut dyn Write) -> Result<(), LabError> {
    let captured = crate::snapshot::capture(
        &sysora_host::HostPaths::system(),
        &arguments.out,
        &arguments.name,
        &arguments.note,
    )?;
    writeln!(out, "captured {} files, skipped {:?}", captured.files, captured.skipped)
        .map_err(LabError::Output)
}
