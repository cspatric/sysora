use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::Args;
use serde::Serialize;

use super::BenchArguments;
use super::common::{GuardArguments, runner};
use super::run::read_conditions;
use crate::LabError;
use crate::definition::{Benchmark, Campaign, FaultFile};
use crate::engine::{RunKind, RunSpec, Runner, ScheduledFault};

const SETTLE_SECONDS: u64 = 150;

#[derive(Debug, Args)]
pub struct CampaignArguments {
    #[command(flatten)]
    pub bench: BenchArguments,
    #[command(flatten)]
    pub guard: GuardArguments,
    #[arg(long)]
    pub agent: PathBuf,
    #[arg(long)]
    pub out: PathBuf,
    #[arg(long)]
    pub campaign: String,
    #[arg(long)]
    pub conditions: Option<PathBuf>,
    #[arg(long)]
    pub only: Vec<String>,
    #[arg(long)]
    pub runs: Option<u32>,
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    #[arg(long)]
    pub list: bool,
}

#[derive(Serialize)]
struct SupportHost {
    kernel: String,
    cpus: usize,
    memory_mib: u64,
}

#[derive(Serialize)]
struct SupportFault {
    id: String,
    mechanism: String,
    supported: bool,
    reason: Option<String>,
}

#[derive(Serialize)]
struct SupportFile {
    schema: u32,
    environment: String,
    host: SupportHost,
    faults: Vec<SupportFault>,
}

struct Planned<'a> {
    name: String,
    kind: RunKind,
    faults: Vec<ScheduledFault<'a>>,
    background: Option<String>,
    scenario: String,
}

fn schedule<'a>(
    benchmark: &'a Benchmark,
    campaign: &Campaign,
    arguments: &CampaignArguments,
) -> Result<Vec<Planned<'a>>, LabError> {
    let runs = arguments.runs.unwrap_or(campaign.runs_per_fault);
    let mut planned = Vec::new();
    for round in 1..=runs {
        if round == 2 {
            controls(benchmark, campaign, arguments, &mut planned)?;
        }
        for id in &campaign.faults {
            if !arguments.only.is_empty() && !arguments.only.contains(id) {
                continue;
            }
            let file = benchmark.faults.get(id).ok_or_else(|| {
                LabError::invalid(format!("{id} is not a fault of the benchmark"))
            })?;
            planned.push(Planned {
                name: format!("{id}-{round}"),
                kind: RunKind::Fault,
                faults: vec![ScheduledFault { file, offset_seconds: 0 }],
                background: None,
                scenario: id.clone(),
            });
        }
    }
    if runs < 2 {
        controls(benchmark, campaign, arguments, &mut planned)?;
    }
    Ok(planned)
}

fn controls<'a>(
    benchmark: &'a Benchmark,
    campaign: &Campaign,
    arguments: &CampaignArguments,
    planned: &mut Vec<Planned<'a>>,
) -> Result<(), LabError> {
    if arguments.only.is_empty() {
        for round in 1..=campaign.fault_free_runs {
            planned.push(Planned {
                name: format!("fault-free-{round}"),
                kind: RunKind::FaultFree,
                faults: Vec::new(),
                background: None,
                scenario: "fault-free".to_owned(),
            });
        }
        for mixed in &campaign.mixed {
            let mut faults = Vec::new();
            for item in &mixed.fault {
                let file: &FaultFile = benchmark.faults.get(&item.fault).ok_or_else(|| {
                    LabError::invalid(format!("{} is not a fault of the benchmark", item.fault))
                })?;
                faults
                    .push(ScheduledFault { file, offset_seconds: u64::from(item.offset_seconds) });
            }
            planned.push(Planned {
                name: mixed.id.clone(),
                kind: RunKind::Mixed,
                faults,
                background: mixed.background.first().cloned(),
                scenario: mixed.id.clone(),
            });
        }
    }
    Ok(())
}

fn write_support(
    runner: &Runner,
    benchmark: &Benchmark,
    campaign: &Campaign,
    out: &Path,
) -> Result<(), LabError> {
    let state = crate::guard::observe(&runner.paths);
    let faults = campaign
        .faults
        .iter()
        .filter_map(|id| benchmark.faults.get(id))
        .map(|fault| {
            let verdict = runner.support.verdict(fault);
            SupportFault {
                id: fault.id.clone(),
                mechanism: fault.mechanism.clone(),
                supported: verdict.is_ok(),
                reason: verdict.err(),
            }
        })
        .collect();
    let file = SupportFile {
        schema: 1,
        environment: campaign.environment.clone(),
        host: SupportHost {
            kernel: fs::read_to_string("/proc/sys/kernel/osrelease")
                .unwrap_or_default()
                .trim()
                .to_owned(),
            cpus: state.cpus,
            memory_mib: state.memory_total_kib.unwrap_or(0) / 1024,
        },
        faults,
    };
    let path = out.join("support.json");
    fs::write(&path, serde_json::to_string_pretty(&file)?)
        .map_err(|error| LabError::io(&path, error))
}

pub fn execute(arguments: &CampaignArguments, out: &mut dyn Write) -> Result<(), LabError> {
    let benchmark = Benchmark::load(&arguments.bench.bench)?;
    let campaign = benchmark.campaigns.get(&arguments.campaign).ok_or_else(|| {
        LabError::invalid(format!("{} is not a campaign of the benchmark", arguments.campaign))
    })?;
    let planned = schedule(&benchmark, campaign, arguments)?;
    if arguments.list {
        for item in &planned {
            writeln!(out, "{}\t{}", item.name, item.kind.name()).map_err(LabError::Output)?;
        }
        return Ok(());
    }
    let conditions = read_conditions(arguments.conditions.as_ref())?;
    let (runner, interrupt) = runner(&arguments.agent, &arguments.guard, out)?;
    fs::create_dir_all(&arguments.out).map_err(|error| LabError::io(&arguments.out, error))?;
    write_support(&runner, &benchmark, campaign, &arguments.out)?;
    let mut failures = 0;
    for (index, item) in planned.into_iter().enumerate() {
        if interrupt.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(LabError::Interrupted);
        }
        if let Some(reason) =
            item.faults.iter().find_map(|scheduled| runner.support.verdict(scheduled.file).err())
        {
            writeln!(out, "skipped {}: {reason}", item.name).map_err(LabError::Output)?;
            continue;
        }
        runner.settle(std::time::Duration::from_secs(SETTLE_SECONDS))?;
        let split = item
            .faults
            .first()
            .map_or("train", |scheduled| benchmark.split_of(scheduled.file).as_str());
        let spec = RunSpec {
            name: item.name.clone(),
            campaign: campaign.id.clone(),
            scenario: item.scenario,
            kind: item.kind,
            faults: item.faults,
            background: item.background,
            split: split.to_owned(),
            environment: campaign.environment.clone(),
            interval_seconds: campaign.interval_seconds,
            lead_seconds: u64::from(campaign.lead_seconds),
            fault_seconds: u64::from(campaign.fault_seconds),
            tail_seconds: u64::from(campaign.tail_seconds),
            seed: arguments.seed + u64::try_from(index).unwrap_or(0),
            conditions: conditions.clone(),
        };
        match runner.run(&spec, &arguments.out) {
            Ok(manifest) => {
                writeln!(out, "{} {}", manifest.status, item.name).map_err(LabError::Output)?;
            }
            Err(LabError::Interrupted) => return Err(LabError::Interrupted),
            Err(error) => {
                failures += 1;
                writeln!(out, "failed {}: {error}", item.name).map_err(LabError::Output)?;
            }
        }
    }
    if failures > 0 {
        return Err(LabError::invalid(format!("{failures} runs failed")));
    }
    Ok(())
}
