use std::io::Write;
use std::path::{Path, PathBuf};

use clap::Args;
use rustix::process::getuid;
use sysora_host::HostPaths;

use crate::LabError;
use crate::engine::{Interrupt, Runner, Support, interrupt_flag};
use crate::guard::{Acceptance, DEFAULT_MARKER, Guard, GuardReport};

#[derive(Debug, Args)]
pub struct GuardArguments {
    #[arg(long)]
    pub disposable: bool,
    #[arg(long)]
    pub marker: Option<PathBuf>,
    #[arg(long = "accept", value_name = "RULE=REASON")]
    pub accept: Vec<String>,
}

pub fn marker_path(explicit: Option<&Path>) -> PathBuf {
    explicit.map_or_else(|| PathBuf::from(DEFAULT_MARKER), Path::to_path_buf)
}

pub fn guard_of(arguments: &GuardArguments) -> Result<Guard, LabError> {
    let mut guard = Guard::new(arguments.disposable, marker_path(arguments.marker.as_deref()));
    for text in &arguments.accept {
        guard.accepted.push(Acceptance::parse(text)?);
    }
    Ok(guard)
}

pub fn checked(arguments: &GuardArguments) -> Result<(GuardReport, HostPaths), LabError> {
    let paths = HostPaths::system();
    let report = guard_of(arguments)?.check(&paths)?;
    Ok((report, paths))
}

pub fn runner(
    agent: &Path,
    arguments: &GuardArguments,
    out: &mut dyn Write,
) -> Result<(Runner, Interrupt), LabError> {
    let (report, paths) = checked(arguments)?;
    for acceptance in &report.accepted {
        writeln!(out, "guard: {} accepted, reason: {}", acceptance.rule.name(), acceptance.reason)
            .map_err(LabError::Output)?;
    }
    let exe = std::env::current_exe().map_err(LabError::Output)?;
    let interrupt = interrupt_flag()?;
    let support = Support::probe(&paths, getuid().as_raw());
    Ok((
        Runner {
            agent: agent.to_path_buf(),
            exe,
            paths,
            support,
            accepted: report.accepted,
            interrupt: interrupt.clone(),
        },
        interrupt,
    ))
}
