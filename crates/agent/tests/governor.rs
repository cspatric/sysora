#[cfg(test)]
mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use rustix::param::clock_ticks_per_second;
use support::{FakeHost, at};
use sysora_agent::{
    Agent, BudgetConfig, Config, Exit, Level, MemorySink, Record, Shutdown, SourceSchedule,
};
use sysora_observers::{Domain, Finding, IncidentChange, Phase, Severity};
use sysora_telemetry::SeriesKey;

const MIB: u64 = 1024 * 1024;

fn collected(rig: &Rig) -> BTreeMap<String, usize> {
    rig.agent
        .store()
        .iter()
        .filter(|(key, _)| !key.name().starts_with("agent."))
        .map(|(key, series)| (key.to_string(), series.len()))
        .collect()
}

fn budget() -> BudgetConfig {
    BudgetConfig { window: Duration::from_secs(30), ..BudgetConfig::default() }
}

struct Rig {
    host: FakeHost,
    agent: Agent,
    sink: MemorySink,
    round: u64,
    ticks: u64,
}

#[cfg(test)]
impl Rig {
    fn new(budget: BudgetConfig) -> Self {
        let host = FakeHost::new();
        host.set_memory_used(40);
        let config = Config { budget, ..host.config() };
        let sink = MemorySink::new();
        let agent = Agent::builder(config).sink(sink.clone()).build().unwrap();
        Self { host, agent, sink, round: 0, ticks: 0 }
    }

    fn run(&mut self, rounds: u64, centi_percent: u64, rss_mib: u64) {
        for _ in 0..rounds {
            self.ticks += centi_percent * clock_ticks_per_second() / 1_000;
            self.host.set_usage(self.ticks, rss_mib * MIB);
            self.agent.tick(at(self.round));
            self.round += 1;
        }
    }

    fn schedule(&self, name: &str) -> SourceSchedule {
        self.agent
            .status(at(self.round))
            .schedule
            .into_iter()
            .find(|source| source.name == name)
            .unwrap_or_else(|| panic!("no source {name}"))
    }

    fn series(&self, name: &str) -> Option<f64> {
        self.agent.store().latest_value(&SeriesKey::bare(name.to_owned()))
    }

    fn governor_findings(&self) -> Vec<Finding> {
        self.sink
            .records()
            .into_iter()
            .filter_map(|record| match record {
                Record::Finding { finding, .. } if finding.observer == "governor" => Some(finding),
                _ => None,
            })
            .collect()
    }

    fn agent_incident_changes(&self) -> Vec<IncidentChange> {
        self.sink
            .records()
            .into_iter()
            .filter_map(|record| match record {
                Record::Incident { event, .. } if event.incident.domain == Domain::Agent => {
                    Some(event.change)
                }
                _ => None,
            })
            .collect()
    }
}

#[test]
fn with_the_default_configuration_every_source_runs_in_every_round_like_v01() {
    let mut governed = Rig::new(BudgetConfig::default());
    let mut plain = Rig::new(BudgetConfig { governor: false, ..BudgetConfig::default() });
    for _ in 0..30 {
        governed.run(1, 4, 6);
        plain.run(1, 4, 6);
    }
    assert_eq!(collected(&governed), collected(&plain));
    assert!(!collected(&governed).is_empty());
    let status = governed.agent.status(at(31));
    assert_ne!(status.schedule.len(), 0);
    for source in &status.schedule {
        assert_eq!(source.every, 1, "{}", source.name);
        assert_eq!(source.period, Duration::from_secs(10));
        assert_eq!(source.pause, None, "{}", source.name);
    }
    let governor = status.governor.expect("the status carries the governor");
    assert_eq!(governor.report.level, Level::Normal);
    assert_eq!(governor.report.transitions, 0);
    assert_eq!(governor.report.windows, 5);
    assert_eq!(governed.series("agent.governor_level"), Some(0.0));
    assert_eq!(governed.series("agent.sources_paused"), Some(0.0));
    assert_eq!(governed.sink.records(), Vec::new());
}

#[test]
fn sustained_use_above_the_budget_degrades_through_conserve_to_minimal_and_says_so() {
    let mut rig = Rig::new(budget());
    rig.run(9, 90, 6);
    assert_eq!(rig.agent.level(), Level::Conserve);
    assert_eq!(rig.schedule("filesystem").every, 2);
    assert_eq!(rig.schedule("cgroup").every, 2);
    assert_eq!(rig.schedule("disk").every, 1);
    assert_eq!(rig.schedule("filesystem").pause, None);
    rig.run(9, 120, 6);
    assert_eq!(rig.agent.level(), Level::Minimal);
    let filesystem = rig.schedule("filesystem");
    let pause = filesystem.pause.expect("the filesystem source is paused");
    assert_eq!(pause.by, "governor");
    assert!(pause.reason.contains("minimal"), "{}", pause.reason);
    assert_eq!(rig.schedule("cgroup").pause.map(|pause| pause.by), Some("governor".to_owned()));
    assert_eq!(rig.schedule("disk").every, 2);
    assert_eq!(rig.schedule("memory").every, 1);
    rig.run(1, 120, 6);
    assert_eq!(rig.series("agent.governor_level"), Some(2.0));
    assert_eq!(rig.series("agent.governor_transitions_total"), Some(2.0));
    assert_eq!(rig.series("agent.sources_paused"), Some(2.0));
    let findings = rig.governor_findings();
    let phases: Vec<Phase> = findings.iter().map(|finding| finding.phase).collect();
    assert_eq!(phases, [Phase::Raised, Phase::Updated]);
    assert!(findings.iter().all(|finding| finding.domain == Domain::Agent));
    assert!(findings.iter().all(|finding| finding.severity == Severity::Warning));
    assert!(findings[0].summary.contains("cpu"), "{}", findings[0].summary);
    assert!(findings[0].summary.contains("conserve"), "{}", findings[0].summary);
    assert_eq!(rig.agent_incident_changes()[0], IncidentChange::Opened);
    let governor = rig.agent.status(at(rig.round)).governor.unwrap();
    assert_eq!(governor.recent.len(), 2);
    assert!(governor.report.reason.unwrap().contains("cpu"));
}

#[test]
fn a_paused_source_is_never_reported_as_zero() {
    let mut rig = Rig::new(budget());
    rig.run(18, 120, 6);
    assert_eq!(rig.agent.level(), Level::Minimal);
    let before = rig.agent.store().iter().filter(|(key, _)| key.name().starts_with("fs.")).count();
    rig.run(3, 120, 6);
    let after = rig.agent.store().iter().filter(|(key, _)| key.name().starts_with("fs.")).count();
    assert_eq!(before, after);
    let collector = rig
        .agent
        .status(at(rig.round))
        .collectors
        .into_iter()
        .find(|collector| collector.name == "filesystem")
        .unwrap();
    let runs_before = collector.runs;
    rig.run(3, 120, 6);
    let collector = rig
        .agent
        .status(at(rig.round))
        .collectors
        .into_iter()
        .find(|collector| collector.name == "filesystem")
        .unwrap();
    assert_eq!(collector.runs, runs_before);
}

#[test]
fn recovery_is_one_step_at_a_time_after_calm_windows_and_resolves_the_incident() {
    let mut rig = Rig::new(budget());
    rig.run(18, 120, 6);
    assert_eq!(rig.agent.level(), Level::Minimal);
    rig.run(9, 10, 6);
    assert_eq!(rig.agent.level(), Level::Conserve);
    rig.run(9, 10, 6);
    assert_eq!(rig.agent.level(), Level::Normal);
    assert_eq!(rig.schedule("filesystem").every, 1);
    assert_eq!(rig.schedule("filesystem").pause, None);
    let phases: Vec<Phase> = rig.governor_findings().iter().map(|finding| finding.phase).collect();
    assert_eq!(phases, [Phase::Raised, Phase::Updated, Phase::Updated, Phase::Cleared]);
    let governor_member_is_cleared =
        rig.sink.records().into_iter().rev().find_map(|record| match record {
            Record::Incident { event, .. } if event.incident.domain == Domain::Agent => event
                .incident
                .members
                .into_iter()
                .find(|member| member.rule == "agent.governor_level")
                .map(|member| !member.is_active()),
            _ => None,
        });
    assert_eq!(governor_member_is_cleared, Some(true));
}

#[test]
fn a_hard_overrun_goes_straight_to_safe_where_only_the_essential_sources_run() {
    let mut rig = Rig::new(budget());
    rig.run(3, 200, 6);
    assert_eq!(rig.agent.level(), Level::Safe);
    assert_eq!(rig.schedule("memory").pause, None);
    assert_eq!(rig.schedule("load").pause, None);
    for name in ["disk", "process", "filesystem", "cgroup"] {
        assert_eq!(rig.schedule(name).pause.map(|pause| pause.by), Some("governor".to_owned()));
    }
    let findings = rig.governor_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, Severity::Critical);
    assert!(findings[0].summary.contains("hard cap"), "{}", findings[0].summary);
}

#[test]
fn memory_over_the_hard_cap_in_the_safe_level_asks_the_agent_to_stop_and_the_run_ends() {
    let mut rig = Rig::new(BudgetConfig { memory_mb: 100, windows_to_exit: 1, ..budget() });
    rig.run(3, 10, 200);
    assert_eq!(rig.agent.level(), Level::Safe);
    assert!(rig.agent.governor().exit_request().is_none());
    rig.run(3, 10, 200);
    let request = rig.agent.governor().exit_request().expect("an exit was requested");
    assert!(request.reason.contains("memory"), "{}", request.reason);
    rig.host.set_usage(rig.ticks, 200 * MIB);
    let shutdown = Shutdown::new();
    let exit = rig.agent.run(&shutdown);
    assert!(matches!(exit, Exit::Governor(_)), "{exit:?}");
    let reason = rig.agent.status(at(rig.round)).stopped_reason;
    assert!(reason.is_some_and(|reason| reason.contains("memory")));
}

#[test]
fn a_governor_that_is_turned_off_never_changes_the_plan() {
    let mut rig = Rig::new(BudgetConfig { governor: false, ..budget() });
    rig.run(30, 500, 600);
    assert_eq!(rig.agent.level(), Level::Normal);
    assert_eq!(rig.schedule("filesystem").every, 1);
    assert_eq!(rig.governor_findings(), Vec::new());
    assert!(!rig.agent.status(at(rig.round)).governor.unwrap().report.enabled);
}

#[test]
fn a_host_that_hides_the_agent_usage_leaves_the_governor_blind_and_it_says_so() {
    let host = FakeHost::new();
    host.set_memory_used(40);
    let config = Config { budget: budget(), ..host.config() };
    let mut agent = Agent::new(config).unwrap();
    for round in 0..12 {
        agent.tick(at(round));
    }
    let governor = agent.status(at(12)).governor.unwrap();
    assert!(!governor.measured.cpu);
    assert!(!governor.measured.memory);
    let window = governor.report.last_window.expect("rounds are still measured");
    assert_eq!(window.cpu_percent, None);
    assert_eq!(window.rss_bytes, None);
    assert_eq!(governor.report.level, Level::Normal);
}

#[test]
fn the_status_carries_the_schedule_the_stages_and_the_caps() {
    let mut rig = Rig::new(budget());
    rig.run(4, 10, 6);
    let status = rig.agent.status(at(rig.round));
    assert!(status.schedule.iter().any(|source| source.name == "memory"));
    let stages: Vec<String> =
        status.stages.iter().map(|stage| format!("{:?}", stage.stage)).collect();
    assert_eq!(stages, ["Collect", "Store", "Evaluate", "Deliver", "Status"]);
    assert!(status.caps.iter().any(|cap| cap.cap == "store.max_series" && cap.hits == 0));
    assert!(status.stopped_reason.is_none());
}

#[test]
fn the_stage_and_budget_series_appear_in_the_store() {
    let mut rig = Rig::new(budget());
    rig.run(8, 40, 6);
    let store = rig.agent.store();
    let stage_series = store.by_name("agent.stage_duration_seconds").count();
    assert_eq!(stage_series, 5);
    assert!(store.by_name("agent.budget_ratio").count() >= 3);
    assert!(store.by_name("agent.component_cpu_percent").count() >= 1);
}
