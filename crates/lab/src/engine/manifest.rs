use std::fs;
use std::path::Path;

use super::agent::{sha256_of, version};
use super::records::{AgentRecord, CostRecord, GuardRecord, HostRecord, Manifest};
use super::run::RunSpec;
use crate::LabError;
use crate::guard::{Acceptance, HostState};

const SCHEMA: u32 = 1;
const LOAD_PER_CPU_LIMIT: f64 = 0.5;

pub struct Outcome<'a> {
    pub cost: &'a CostRecord,
    pub load_start: Option<f64>,
    pub load_end: Option<f64>,
    pub finished: u64,
}

pub struct Facts<'a> {
    pub status: &'static str,
    pub state: &'a HostState,
    pub executed: Option<Outcome<'a>>,
    pub started: u64,
    pub network: bool,
    pub accepted: &'a [Acceptance],
    pub digest: String,
}

pub fn namespaces(network: bool) -> Vec<String> {
    let mut names = vec!["user".to_owned(), "mount".to_owned()];
    if network {
        names.push("net".to_owned());
    }
    names
}

pub fn load_reason(load: Option<f64>, cpus: usize, when: &str) -> Option<String> {
    let load = load?;
    let cores = f64::from(u32::try_from(cpus).ok()?);
    (cores > 0.0 && load / cores > LOAD_PER_CPU_LIMIT)
        .then(|| format!("the load average was {load:.2} on {cpus} cpus at the {when}"))
}

pub fn manifest(spec: &RunSpec<'_>, agent: &Path, facts: &Facts<'_>) -> Result<Manifest, LabError> {
    let (load_start, load_end) =
        facts.executed.as_ref().map_or((None, None), |done| (done.load_start, done.load_end));
    let reasons: Vec<String> = [
        load_reason(load_start, facts.state.cpus, "start of the run"),
        load_reason(load_end, facts.state.cpus, "end of the lead, before the fault"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    Ok(Manifest {
        schema: SCHEMA,
        name: spec.name.clone(),
        status: facts.status.to_owned(),
        campaign: spec.campaign.clone(),
        scenario: spec.scenario.clone(),
        kind: spec.kind.name().to_owned(),
        faults: spec.faults.iter().map(|scheduled| scheduled.file.id.clone()).collect(),
        mechanisms: spec.faults.iter().map(|scheduled| scheduled.file.mechanism.clone()).collect(),
        split: spec.split.clone(),
        interval_seconds: spec.interval_seconds,
        seed: spec.seed,
        started_at: facts.started,
        finished_at: facts.executed.as_ref().map_or(facts.started, |done| done.finished),
        lead_seconds: spec.lead_seconds,
        fault_seconds: spec.fault_seconds,
        tail_seconds: spec.tail_seconds,
        agent: AgentRecord {
            version: version(agent)?,
            sha256: sha256_of(agent)?,
            config_sha256: facts.digest.clone(),
            namespaces: namespaces(facts.network),
        },
        host: HostRecord {
            environment: spec.environment.clone(),
            kernel: kernel.trim().to_owned(),
            cpus: u64::try_from(facts.state.cpus).unwrap_or(0),
            memory_mib: facts.state.memory_total_kib.unwrap_or(0) / 1024,
            load_start,
            load_end,
            reliable: reasons.is_empty() && facts.executed.is_some(),
            unreliable_reasons: reasons,
        },
        guard: GuardRecord {
            accepted: facts.accepted.iter().map(|item| item.rule.name().to_owned()).collect(),
            reasons: facts
                .accepted
                .iter()
                .map(|item| format!("{}={}", item.rule.name(), item.reason))
                .collect(),
        },
        cost: facts.executed.as_ref().map_or_else(CostRecord::default, |done| done.cost.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::load_reason;

    #[test]
    fn a_loaded_host_marks_the_run_unreliable() {
        assert!(load_reason(Some(6.0), 8, "start").is_some());
        assert!(load_reason(Some(1.0), 8, "start").is_none());
        assert!(load_reason(None, 8, "start").is_none());
        assert!(load_reason(Some(6.0), 0, "start").is_none());
    }
}
