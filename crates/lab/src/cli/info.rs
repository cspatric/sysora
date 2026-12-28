use std::fs;
use std::io::Write;
use std::path::Path;

use rustix::process::getuid;
use sysora_host::HostPaths;

use super::common::{GuardArguments, guard_of, marker_path};
use crate::LabError;
use crate::definition::Benchmark;
use crate::engine::{Support, output, stop_unit};
use crate::guard::{Marker, observe};

fn say(out: &mut dyn Write, text: &str) -> Result<(), LabError> {
    writeln!(out, "{text}").map_err(LabError::Output)
}

pub fn validate(bench: &Path, out: &mut dyn Write) -> Result<(), LabError> {
    let benchmark = Benchmark::load(bench)?;
    say(
        out,
        &format!(
            "{} {}: {} environments, {} workloads, {} faults, {} campaigns, {} baselines",
            benchmark.file.id,
            benchmark.file.version,
            benchmark.environments.len(),
            benchmark.workloads.len(),
            benchmark.faults.len(),
            benchmark.campaigns.len(),
            benchmark.file.baseline.len()
        ),
    )
}

pub fn catalog(bench: &Path, out: &mut dyn Write) -> Result<(), LabError> {
    let benchmark = Benchmark::load(bench)?;
    let paths = HostPaths::system();
    let support = Support::probe(&paths, getuid().as_raw());
    say(
        out,
        &format!(
            "host support: user units {}, user namespace {}, traffic control {}, controllers {}",
            support.user_units,
            support.user_namespace,
            support.traffic_control,
            support.controllers.join(" ")
        ),
    )?;
    for fault in benchmark.faults.values() {
        let line = match support.verdict(fault) {
            Ok(()) => format!(
                "{}\t{}\t{}\tsupported",
                fault.id,
                fault.mechanism,
                benchmark.split_of(fault).as_str()
            ),
            Err(reason) => format!(
                "{}\t{}\t{}\tunsupported: {reason}",
                fault.id,
                fault.mechanism,
                benchmark.split_of(fault).as_str()
            ),
        };
        say(out, &line)?;
    }
    Ok(())
}

pub fn check(arguments: &GuardArguments, out: &mut dyn Write) -> Result<(), LabError> {
    let paths = HostPaths::system();
    let state = observe(&paths);
    say(
        out,
        &format!(
            "host: {} cpus, load {:?}, {} container scopes, {} services, {} public listeners",
            state.cpus,
            state.load_one,
            state.running_containers,
            state.running_services,
            state.public_listeners
        ),
    )?;
    let report = guard_of(arguments)?.check(&paths)?;
    for observation in &report.observations {
        say(
            out,
            &format!(
                "{}: {} ({})",
                observation.rule.name(),
                if observation.tripped { "accepted" } else { "ok" },
                observation.detail
            ),
        )?;
    }
    say(out, "the host passes the guard")
}

pub fn mark(marker: Option<&Path>, note: &str, out: &mut dyn Write) -> Result<(), LabError> {
    let path = marker_path(marker);
    Marker::create(&path, &HostPaths::system(), note)?;
    say(out, &format!("created {}", path.display()))
}

pub fn clean(dir: Option<&Path>, out: &mut dyn Write) -> Result<(), LabError> {
    let listing = output(
        "systemctl",
        &[
            "--user".to_owned(),
            "list-units".to_owned(),
            "--all".to_owned(),
            "--plain".to_owned(),
            "--no-legend".to_owned(),
            "sysora-lab-*".to_owned(),
        ],
    )?;
    let mut stopped = 0;
    for line in listing.lines() {
        if let Some(name) =
            line.split_whitespace().next().and_then(|unit| unit.strip_suffix(".service"))
            && name.starts_with("sysora-lab-")
        {
            stop_unit(name);
            stopped += 1;
        }
    }
    say(out, &format!("stopped {stopped} units"))?;
    if let Some(dir) = dir {
        let mut removed = 0;
        for entry in fs::read_dir(dir).map_err(|error| LabError::io(dir, error))?.flatten() {
            let work = entry.path().join("work");
            if work.is_dir() && fs::remove_dir_all(&work).is_ok() {
                removed += 1;
            }
        }
        say(out, &format!("removed {removed} work directories"))?;
    }
    Ok(())
}
