use std::fs;
use std::io::Write;
use std::path::PathBuf;

use clap::Args;

use super::BenchArguments;
use super::common::{GuardArguments, runner};
use crate::LabError;
use crate::definition::Benchmark;
use crate::engine::{RunKind, RunSpec, ScheduledFault};

#[derive(Debug, Args)]
pub struct RunArguments {
    #[command(flatten)]
    pub bench: BenchArguments,
    #[command(flatten)]
    pub guard: GuardArguments,
    #[arg(long)]
    pub agent: PathBuf,
    #[arg(long)]
    pub out: PathBuf,
    #[arg(long)]
    pub name: String,
    #[arg(long = "fault", value_name = "ID[@OFFSET_SECONDS]")]
    pub faults: Vec<String>,
    #[arg(long)]
    pub background: Option<String>,
    #[arg(long, default_value_t = 1)]
    pub interval: u32,
    #[arg(long, default_value_t = 75)]
    pub lead: u64,
    #[arg(long = "fault-seconds", default_value_t = 40)]
    pub fault_seconds: u64,
    #[arg(long, default_value_t = 35)]
    pub tail: u64,
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    #[arg(long)]
    pub conditions: Option<PathBuf>,
    #[arg(long, default_value = "adhoc")]
    pub campaign: String,
    #[arg(long, default_value = "laptop-one-host")]
    pub environment: String,
}

pub fn read_conditions(path: Option<&PathBuf>) -> Result<Vec<toml::Value>, LabError> {
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    let text = fs::read_to_string(path).map_err(|error| LabError::io(path, error))?;
    let table: toml::Table = toml::from_str(&text)
        .map_err(|error| LabError::invalid(format!("{}: {error}", path.display())))?;
    Ok(table.get("condition").and_then(toml::Value::as_array).cloned().unwrap_or_default())
}

pub fn execute(arguments: &RunArguments, out: &mut dyn Write) -> Result<(), LabError> {
    let benchmark = Benchmark::load(&arguments.bench.bench)?;
    let mut scheduled = Vec::new();
    for text in &arguments.faults {
        let (id, offset) = match text.split_once('@') {
            Some((id, offset)) => (
                id,
                offset.parse::<u64>().map_err(|_| {
                    LabError::invalid(format!("{text}: the offset is not a number"))
                })?,
            ),
            None => (text.as_str(), 0),
        };
        let file = benchmark
            .faults
            .get(id)
            .ok_or_else(|| LabError::invalid(format!("{id} is not a fault of the benchmark")))?;
        scheduled.push(ScheduledFault { file, offset_seconds: offset });
    }
    let kind = match scheduled.len() {
        0 => RunKind::FaultFree,
        1 => RunKind::Fault,
        _ => RunKind::Mixed,
    };
    let split = scheduled.first().map_or("train", |first| benchmark.split_of(first.file).as_str());
    let spec = RunSpec {
        name: arguments.name.clone(),
        campaign: arguments.campaign.clone(),
        scenario: arguments.faults.join("+"),
        kind,
        faults: scheduled,
        background: arguments.background.clone(),
        split: split.to_owned(),
        environment: arguments.environment.clone(),
        interval_seconds: arguments.interval,
        lead_seconds: arguments.lead,
        fault_seconds: arguments.fault_seconds,
        tail_seconds: arguments.tail,
        seed: arguments.seed,
        conditions: read_conditions(arguments.conditions.as_ref())?,
    };
    let (runner, _interrupt) = runner(&arguments.agent, &arguments.guard, out)?;
    fs::create_dir_all(&arguments.out).map_err(|error| LabError::io(&arguments.out, error))?;
    let manifest = runner.run(&spec, &arguments.out)?;
    writeln!(out, "{} {}", manifest.status, arguments.out.join(&manifest.name).display())
        .map_err(LabError::Output)
}
