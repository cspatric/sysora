mod campaign;
mod common;
mod info;
mod measure;
mod run;

use std::io::Write;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::LabError;
use crate::workload::{self, Workload};

pub use common::GuardArguments;

#[derive(Debug, Parser)]
#[command(
    name = "sysora-lab",
    version,
    about = "Fault injection and measurement on disposable hosts"
)]
pub struct Arguments {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Args)]
pub struct BenchArguments {
    #[arg(long, default_value = "bench")]
    pub bench: PathBuf,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Validate(BenchArguments),
    Catalog(BenchArguments),
    Check(GuardArguments),
    Mark {
        #[arg(long)]
        marker: Option<PathBuf>,
        #[arg(long)]
        note: String,
    },
    Overhead(measure::OverheadArguments),
    Audit(measure::AuditArguments),
    Capture(measure::CaptureArguments),
    CompareCost(measure::CompareArguments),
    Run(run::RunArguments),
    Campaign(campaign::CampaignArguments),
    Clean {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    #[command(subcommand)]
    Workload(Workload),
}

pub fn execute(arguments: Arguments, out: &mut dyn Write) -> Result<(), LabError> {
    match arguments.command {
        Command::Validate(bench) => info::validate(&bench.bench, out),
        Command::Catalog(bench) => info::catalog(&bench.bench, out),
        Command::Check(guard) => info::check(&guard, out),
        Command::Mark { marker, note } => info::mark(marker.as_deref(), &note, out),
        Command::Capture(arguments) => measure::capture(&arguments, out),
        Command::Audit(arguments) => measure::audit(&arguments, out),
        Command::Overhead(arguments) => measure::overhead(&arguments, out),
        Command::CompareCost(arguments) => measure::compare(&arguments, out),
        Command::Run(arguments) => run::execute(&arguments, out),
        Command::Campaign(arguments) => campaign::execute(&arguments, out),
        Command::Clean { dir } => info::clean(dir.as_deref(), out),
        Command::Workload(workload) => workload::run(workload),
    }
}
