use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::time::Instant;

use sysora_cognition::{
    Cartographer, CaseFile, InformationGainPerCost, Investigation, Scope, Sentinel,
    Severity as Urgency, Step, ThreadCpu,
};
use sysora_graph::{Graph, ProcessKey, Scan};
use sysora_observers::{Incident, Severity};
use sysora_probes::{HostFs, Runner};
use sysora_telemetry::{Sample, Timestamp};
use tracing::{info, warn};

use crate::Config;
use crate::cases;

struct Active {
    incident: String,
    investigation: Investigation,
}

pub struct Investigations {
    graph: Graph,
    config: Config,
    runner: Runner,
    sentinel: Sentinel,
    active: Vec<Active>,
    handled: HashSet<String>,
    origin: Instant,
}

fn salt() -> u64 {
    let mut bytes = [0_u8; 8];
    let read = File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
    if read.is_err() {
        warn!("no random source for the peer hash salt, using the clock");
        return Timestamp::now().as_unix_millis() ^ u64::from(std::process::id());
    }
    u64::from_le_bytes(bytes)
}

fn urgency(severity: Severity) -> Urgency {
    match severity {
        Severity::Info => Urgency::Info,
        Severity::Warning => Urgency::Warning,
        Severity::Critical => Urgency::Critical,
    }
}

impl Investigations {
    pub fn new(config: &Config) -> Option<Self> {
        if !config.graph.enabled {
            return None;
        }
        let graph = Graph::new(config.graph.clone(), salt()).ok()?;
        let logs = config.investigation.log_files.iter().map(Into::into).collect();
        let runner = Runner::new(HostFs::new(config.paths.clone()), logs);
        let sentinel = Sentinel {
            min_severity: Urgency::Warning,
            max_concurrent: config.investigation.max_concurrent,
        };
        Some(Self {
            graph,
            config: config.clone(),
            runner,
            sentinel,
            active: Vec::new(),
            handled: HashSet::new(),
            origin: Instant::now(),
        })
    }

    #[cfg(test)]
    pub fn active(&self) -> usize {
        self.active.len()
    }

    pub fn feed(&mut self, scans: &[Scan], at: Timestamp) {
        self.graph.apply_all(scans);
        self.graph.maintain(at);
    }

    fn scope(&self, samples: &[Sample]) -> Scope {
        let top = samples
            .iter()
            .filter(|s| s.metric.name() == "process.memory_rss_bytes")
            .max_by(|a, b| a.value.total_cmp(&b.value));
        let process = top.and_then(|s| {
            let pid = s.labels.get("pid")?.parse().ok()?;
            let start = s.labels.get("start")?.parse().ok()?;
            Some(ProcessKey::new(pid, start))
        });
        let mut mounts: Vec<(&str, f64)> = samples
            .iter()
            .filter(|s| s.metric.name() == "fs.used_percent")
            .filter_map(|s| Some((s.labels.get("mount")?, s.value)))
            .collect();
        mounts.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mounts = mounts.into_iter().take(2).map(|(m, _)| m.to_owned()).collect();
        match process {
            Some(key) => Cartographer::scope(&self.graph, key, mounts),
            None => Scope { mounts, ..Scope::default() },
        }
    }

    pub fn advance<'a>(
        &mut self,
        at: Timestamp,
        incidents: impl Iterator<Item = &'a Incident>,
        samples: &[Sample],
    ) -> Vec<CaseFile> {
        if !self.config.investigation.enabled {
            return Vec::new();
        }
        for incident in incidents {
            if self.handled.contains(&incident.id)
                || !self.sentinel.admits(self.active.len(), urgency(incident.severity))
            {
                continue;
            }
            self.handled.insert(incident.id.clone());
            let scope = self.scope(samples);
            let investigation = Investigation::open(
                &incident.id,
                incident.domain.as_str(),
                at,
                &scope,
                Box::new(InformationGainPerCost),
                self.config.investigation.budgets(),
                self.config.investigation.allow_sensitive,
            );
            self.active.push(Active { incident: incident.id.clone(), investigation });
        }
        if self.handled.len() > 4_096 {
            self.handled.clear();
        }
        let wall = self.origin.elapsed();
        let mut finished = Vec::new();
        for (index, active) in self.active.iter_mut().enumerate() {
            if let Step::Done(_) = active.investigation.step(&self.runner, wall, &ThreadCpu, at) {
                finished.push(index);
            }
        }
        let mut completed = Vec::with_capacity(finished.len());
        for index in finished.into_iter().rev() {
            let done = self.active.remove(index);
            let case = done.investigation.case_file(sysora_cognition_policy(), wall);
            match cases::write(
                &self.config.investigation.cases_dir,
                &case,
                self.config.investigation.max_cases,
            ) {
                Ok(path) => {
                    info!(incident = %done.incident, case = %path.display(), "an investigation finished");
                }
                Err(error) => {
                    warn!(incident = %done.incident, %error, "a case file could not be written");
                }
            }
            completed.push(case);
        }
        completed
    }
}

const fn sysora_cognition_policy() -> &'static str {
    "information_gain_per_cost"
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_fixtures::FakeHost;
    use sysora_observers::{Domain, Incident, Severity};
    use sysora_telemetry::Timestamp;

    use super::Investigations;
    use crate::{Config, cases};

    fn config(host: &FakeHost, dir: &std::path::Path, enabled: bool) -> Config {
        let mut config = Config { paths: host.paths(), ..Config::default() };
        config.graph.enabled = true;
        config.collectors.process.scan = true;
        config.investigation.enabled = enabled;
        config.investigation.cases_dir = dir.to_path_buf();
        config
    }

    fn incident(severity: Severity) -> Incident {
        Incident {
            id: "memory-1".to_owned(),
            domain: Domain::Memory,
            severity,
            peak_severity: severity,
            opened_at: Timestamp::from_unix_millis(1),
            updated_at: Timestamp::from_unix_millis(1),
            resolved_at: None,
            members: Vec::new(),
        }
    }

    fn host() -> FakeHost {
        let mut host = FakeHost::new().unwrap();
        host.write("proc/meminfo", "MemTotal: 1000000 kB\nMemAvailable: 20000 kB\n").unwrap();
        let low = "some avg10=40.00 avg60=0 avg300=0 total=1\nfull avg10=10.00 avg60=0 avg300=0 total=1\n";
        host.write("proc/pressure/memory", low).unwrap();
        host.write("proc/pressure/cpu", "some avg10=0.00 avg60=0 avg300=0 total=1\n").unwrap();
        host.write("proc/pressure/io", "some avg10=0.00 avg60=0 avg300=0 total=1\n").unwrap();
        host
    }

    fn drive(investigations: &mut Investigations, incident: &Incident) {
        for round in 0..400 {
            let at = Timestamp::from_unix_millis(1_000 + round);
            investigations.advance(at, std::iter::once(incident), &[]);
            if investigations.active() == 0 && round > 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn an_open_incident_gets_a_bounded_investigation_and_a_case_file() {
        let host = host();
        let dir = tempfile::tempdir().unwrap();
        let mut investigations = Investigations::new(&config(&host, dir.path(), true)).unwrap();
        drive(&mut investigations, &incident(Severity::Warning));
        let found = cases::summaries(dir.path(), "memory-1");
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("memory_global_reclaim"), "{found:?}");
    }

    #[test]
    fn nothing_runs_when_investigations_are_off_or_the_incident_is_only_informational() {
        let host = host();
        let dir = tempfile::tempdir().unwrap();
        let mut off = Investigations::new(&config(&host, dir.path(), false)).unwrap();
        drive(&mut off, &incident(Severity::Critical));
        let mut quiet = Investigations::new(&config(&host, dir.path(), true)).unwrap();
        drive(&mut quiet, &incident(Severity::Info));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn without_the_graph_there_is_no_investigation_state_at_all() {
        let host = host();
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(&host, dir.path(), false);
        config.graph.enabled = false;
        assert!(Investigations::new(&config).is_none());
    }
}
