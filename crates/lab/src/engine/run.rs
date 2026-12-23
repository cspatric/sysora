use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::process::getuid;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use sysora_host::HostPaths;

use super::agent::{self, AgentProcess};
use super::config;
use super::manifest::{Facts, Outcome, manifest};
use super::records::{CostRecord, FaultRecord, Manifest, RunTable, Timeline, ToleranceRecord};
use super::session::{Isolation, Session};
use super::support::{Support, unit_cgroup, unit_pattern};
use crate::LabError;
use crate::definition::FaultFile;
use crate::guard::{Acceptance, HostState, observe};
use crate::plan::{Context, Entity, Plan, Step, background, plan};
use crate::util::{sha256_hex, unix_millis};

const SCHEMA: u32 = 1;
const SETTLED_LOAD_PER_CPU: f64 = 0.25;
const POLL: Duration = Duration::from_millis(100);

pub type Interrupt = Arc<AtomicBool>;

pub fn interrupt_flag() -> Result<Interrupt, LabError> {
    let flag = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&flag)).map_err(LabError::Output)?;
    }
    Ok(flag)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    Fault,
    FaultFree,
    Mixed,
}

impl RunKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fault => "fault",
            Self::FaultFree => "fault-free",
            Self::Mixed => "mixed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScheduledFault<'a> {
    pub file: &'a FaultFile,
    pub offset_seconds: u64,
}

#[derive(Clone, Debug)]
pub struct RunSpec<'a> {
    pub name: String,
    pub campaign: String,
    pub scenario: String,
    pub kind: RunKind,
    pub faults: Vec<ScheduledFault<'a>>,
    pub background: Option<String>,
    pub split: String,
    pub environment: String,
    pub interval_seconds: u32,
    pub lead_seconds: u64,
    pub fault_seconds: u64,
    pub tail_seconds: u64,
    pub seed: u64,
    pub conditions: Vec<toml::Value>,
}

#[derive(Debug)]
pub struct Runner {
    pub agent: PathBuf,
    pub exe: PathBuf,
    pub paths: HostPaths,
    pub support: Support,
    pub accepted: Vec<Acceptance>,
    pub interrupt: Interrupt,
}

enum Event {
    Probe,
    Onset(usize),
    End(usize),
}

struct Executed {
    onsets: Vec<u64>,
    ends: Vec<u64>,
    cost: CostRecord,
    load_start: Option<f64>,
    load_end: Option<f64>,
    finished: u64,
}

struct Layout<'a> {
    run_dir: &'a Path,
    work: &'a Path,
    prefix: &'a str,
    network: bool,
}

struct WorkDir(PathBuf);

impl Drop for WorkDir {
    fn drop(&mut self) {
        if self.0.ends_with("work") {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn free_mib(path: &Path) -> u64 {
    rustix::fs::statvfs(path)
        .map_or(0, |stats| stats.f_bavail.saturating_mul(stats.f_frsize) / (1024 * 1024))
}

impl Runner {
    fn context(
        &self,
        tag: String,
        work: &Path,
        spec: &RunSpec<'_>,
        offset: u64,
        state: &HostState,
    ) -> Context {
        Context {
            tag,
            work: work.to_path_buf(),
            fault_seconds: spec.fault_seconds.saturating_sub(offset),
            run_seconds: spec.lead_seconds + spec.fault_seconds + spec.tail_seconds,
            cpus: u64::try_from(state.cpus).unwrap_or(1).max(1),
            memory_total_mib: state.memory_total_kib.unwrap_or(0) / 1024,
            memory_available_mib: state.memory_available_kib.unwrap_or(0) / 1024,
            disk_free_mib: free_mib(work),
            io_controller: self.support.has_controller("io"),
        }
    }

    pub fn settle(&self, limit: Duration) -> Result<(), LabError> {
        let end = Instant::now() + limit;
        loop {
            let state = observe(&self.paths);
            let calm = match state.load_one {
                Some(load) => {
                    load <= SETTLED_LOAD_PER_CPU
                        * f64::from(u32::try_from(state.cpus).unwrap_or(u32::MAX))
                }
                None => true,
            };
            if calm || Instant::now() >= end {
                return Ok(());
            }
            if self.interrupt.load(Ordering::Relaxed) {
                return Err(LabError::Interrupted);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    fn wait_until(&self, moment: Instant, agent: &mut AgentProcess) -> Result<(), LabError> {
        while Instant::now() < moment {
            if self.interrupt.load(Ordering::Relaxed) {
                return Err(LabError::Interrupted);
            }
            if !agent.alive() {
                return Err(LabError::Command {
                    program: "agent".to_owned(),
                    detail: "the agent exited during the run".to_owned(),
                });
            }
            std::thread::sleep(POLL.min(moment.saturating_duration_since(Instant::now())));
        }
        Ok(())
    }

    fn apply(session: &mut Session, steps: &[Step], lifetime: u64) -> Result<(), LabError> {
        for step in steps {
            match step {
                Step::Run { place, argv } => session.run(*place, argv)?,
                Step::Lab { place, args } => session.run_lab(*place, args)?,
                Step::Start(process) => session.start(process, lifetime)?,
                Step::Stop(role) => session.stop(role),
            }
        }
        Ok(())
    }

    fn execute(
        &self,
        spec: &RunSpec<'_>,
        plans: &[Plan],
        prepared: &[Step],
        layout: &Layout<'_>,
    ) -> Result<Executed, LabError> {
        let total = spec.lead_seconds + spec.fault_seconds + spec.tail_seconds;
        let trace = layout.run_dir.join("trace.jsonl");
        let mut agent = agent::start(
            &self.agent,
            &layout.run_dir.join("sysora.toml"),
            &layout.run_dir.join("agent.log"),
            &trace,
            layout.network,
            total + 90,
        )?;
        let mut session = Session::new(layout.prefix, &self.exe, layout.work);
        session.set_isolation(Isolation { holder: agent.holder, network: layout.network });
        let load_start = observe(&self.paths).load_one;
        let started = Instant::now();
        let lifetime = total + 60;
        Self::apply(&mut session, prepared, lifetime)?;
        let mut events: Vec<(u64, Event)> = Vec::new();
        for (index, scheduled) in spec.faults.iter().enumerate() {
            events.push((spec.lead_seconds + scheduled.offset_seconds, Event::Onset(index)));
            events.push((spec.lead_seconds + spec.fault_seconds, Event::End(index)));
        }
        events.push((spec.lead_seconds, Event::Probe));
        events.sort_by_key(|(at, event)| {
            (*at, !matches!(event, Event::Probe), matches!(event, Event::Onset(_)))
        });
        let mut before_fault = None;
        let mut onsets = vec![0; plans.len()];
        let mut ends = vec![0; plans.len()];
        for (at, event) in events {
            self.wait_until(started + Duration::from_secs(at), &mut agent)?;
            match event {
                Event::Probe => before_fault = Some(observe(&self.paths).load_one),
                Event::Onset(index) => {
                    onsets[index] = unix_millis();
                    Self::apply(&mut session, &plans[index].onset, lifetime)?;
                }
                Event::End(index) => {
                    Self::apply(&mut session, &plans[index].end, lifetime)?;
                    ends[index] = unix_millis();
                }
            }
        }
        self.wait_until(started + Duration::from_secs(total), &mut agent)?;
        let cost = agent.cost();
        let load_end = before_fault.flatten();
        session.stop_all();
        agent.stop();
        Ok(Executed { onsets, ends, cost, load_start, load_end, finished: unix_millis() })
    }

    fn entity_labels(&self, plans: &[Plan], index: usize, prefix: &str, uid: u32) -> Vec<String> {
        let session = Session::new(prefix, &self.exe, Path::new("."));
        let units: Vec<&str> = plans
            .iter()
            .flat_map(|planned| planned.prepare.iter().chain(&planned.onset).chain(&planned.end))
            .filter_map(|step| match step {
                Step::Start(process) if process.unit.is_some() => Some(process.role.as_str()),
                _ => None,
            })
            .collect();
        plans[index]
            .entities
            .iter()
            .map(|entity| match entity {
                Entity::Role(role) if units.contains(&role.as_str()) => format!(
                    "{{cgroup=\"{}\"}}",
                    unit_cgroup(uid, &session.unit_name(role)).display()
                ),
                Entity::Role(role) => format!("{{process=\"{role}\"}}"),
                Entity::Mount(path) => format!("{{mount=\"{path}\"}}"),
                Entity::Interface(name) => format!("{{interface=\"{name}\"}}"),
            })
            .collect()
    }

    fn plans(
        &self,
        spec: &RunSpec<'_>,
        work: &Path,
        state: &HostState,
    ) -> Result<(Vec<Plan>, Vec<Step>), LabError> {
        let mut plans = Vec::new();
        let mut prepared: Vec<Step> = Vec::new();
        for (index, scheduled) in spec.faults.iter().enumerate() {
            let context =
                self.context(format!("f{index}"), work, spec, scheduled.offset_seconds, state);
            let planned = plan(scheduled.file, &context)?;
            prepared.extend(planned.prepare.iter().cloned());
            plans.push(planned);
        }
        if let Some(name) = &spec.background {
            let context = self.context("bg".to_owned(), work, spec, 0, state);
            prepared.extend(background(&context, name)?);
        }
        Ok((plans, prepared))
    }

    pub fn run(&self, spec: &RunSpec<'_>, out: &Path) -> Result<Manifest, LabError> {
        let run_dir = out.join(&spec.name);
        if run_dir.exists() {
            return Err(LabError::invalid(format!("{} already exists", run_dir.display())));
        }
        let work = run_dir.join("work");
        fs::create_dir_all(&work).map_err(|error| LabError::io(&work, error))?;
        let _cleanup = WorkDir(work.clone());
        let uid = getuid().as_raw();
        let state = observe(&self.paths);
        let seed_text = format!("{}-{}-{}", spec.name, spec.seed, unix_millis());
        let prefix = format!("sysora-lab-{}", &sha256_hex(seed_text.as_bytes())[..8]);
        let (plans, prepared) = self.plans(spec, &work, &state)?;
        let network = plans.iter().any(|planned| planned.needs_network_namespace);
        let pattern = unit_pattern(uid);
        let recorder = run_dir.join("trace.jsonl");
        let config_text =
            config::render(&recorder.to_string_lossy(), spec.interval_seconds, &pattern);
        let config_path = run_dir.join("sysora.toml");
        fs::write(&config_path, &config_text).map_err(|error| LabError::io(&config_path, error))?;
        let started = unix_millis();
        let layout = Layout { run_dir: &run_dir, work: &work, prefix: &prefix, network };
        let digest = config::digest(spec.interval_seconds, &pattern);
        let executed = match self.execute(spec, &plans, &prepared, &layout) {
            Ok(executed) => executed,
            Err(error) => {
                let status =
                    if matches!(error, LabError::Interrupted) { "interrupted" } else { "failed" };
                let facts = self.facts(status, &state, None, (started, network), &digest);
                let _ = self.finish(spec, &run_dir, &facts);
                return Err(error);
            }
        };
        let faults: Vec<FaultRecord> = spec
            .faults
            .iter()
            .enumerate()
            .map(|(index, scheduled)| FaultRecord {
                id: scheduled.file.id.clone(),
                mechanism: scheduled.file.mechanism.clone(),
                onset: executed.onsets[index],
                end: executed.ends[index],
                before_seconds: scheduled.file.tolerance.before_seconds,
                after_seconds: scheduled.file.tolerance.after_seconds,
                domains: scheduled.file.domains.clone(),
                entities: self.entity_labels(&plans, index, &prefix, uid),
            })
            .collect();
        let timeline = Timeline {
            schema: SCHEMA,
            tolerance: ToleranceRecord {
                before_seconds: 2 * spec.interval_seconds.max(8),
                after_seconds: 12 * spec.interval_seconds.max(10),
            },
            run: RunTable { agent_namespaces: super::manifest::namespaces(network) },
            fault: faults,
            condition: spec.conditions.clone(),
        };
        let timeline_path = run_dir.join("timeline.toml");
        fs::write(&timeline_path, toml::to_string(&timeline)?)
            .map_err(|error| LabError::io(&timeline_path, error))?;
        let replayed = self.replay(&config_path, &run_dir);
        let status = if replayed.is_ok() { "complete" } else { "failed" };
        let facts = self.facts(status, &state, Some(&executed), (started, network), &digest);
        let written = self.finish(spec, &run_dir, &facts)?;
        replayed?;
        Ok(written)
    }

    fn facts<'a>(
        &'a self,
        status: &'static str,
        state: &'a HostState,
        executed: Option<&'a Executed>,
        timing: (u64, bool),
        digest: &str,
    ) -> Facts<'a> {
        Facts {
            status,
            state,
            executed: executed.map(|done| Outcome {
                cost: &done.cost,
                load_start: done.load_start,
                load_end: done.load_end,
                finished: done.finished,
            }),
            started: timing.0,
            network: timing.1,
            accepted: &self.accepted,
            digest: digest.to_owned(),
        }
    }

    fn finish(
        &self,
        spec: &RunSpec<'_>,
        run_dir: &Path,
        facts: &Facts<'_>,
    ) -> Result<Manifest, LabError> {
        let record = manifest(spec, &self.agent, facts)?;
        let path = run_dir.join("run.toml");
        fs::write(&path, toml::to_string(&record)?).map_err(|error| LabError::io(&path, error))?;
        Ok(record)
    }

    fn replay(&self, config: &Path, run_dir: &Path) -> Result<(), LabError> {
        let alerts = run_dir.join("alerts.jsonl");
        let log = run_dir.join("replay.log");
        let out = fs::File::create(&alerts).map_err(|error| LabError::io(&alerts, error))?;
        let err = fs::File::create(&log).map_err(|error| LabError::io(&log, error))?;
        let status = Command::new(&self.agent)
            .arg("--config")
            .arg(config)
            .args(["replay", "--format", "json"])
            .arg(run_dir.join("trace.jsonl"))
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .status()
            .map_err(|error| LabError::Command {
                program: "replay".to_owned(),
                detail: error.to_string(),
            })?;
        if status.success() {
            Ok(())
        } else {
            Err(LabError::Command { program: "replay".to_owned(), detail: status.to_string() })
        }
    }
}
