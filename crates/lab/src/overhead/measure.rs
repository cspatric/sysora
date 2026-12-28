use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysora_host::HostPaths;

use super::stats::{Interval, bootstrap_mean, paired_change};
use crate::LabError;
use crate::engine::{CostRecord, read_cost, sha256_of, version};
use crate::guard::observe;

const SCHEMA: u32 = 1;
const RESAMPLES: usize = 2000;
const LEVEL: f64 = 0.95;
const MAXIMUM_PAIRS: u32 = 100;
const MAXIMUM_SECONDS: u64 = 3600;
const MEMORY_HELD_MIB: u64 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Idle,
    Web,
    MemoryPressure,
}

impl Scenario {
    pub const ALL: [Self; 3] = [Self::Idle, Self::Web, Self::MemoryPressure];

    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Web => "web",
            Self::MemoryPressure => "memory-pressure",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scenario| scenario.name() == text)
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub agent: PathBuf,
    pub exe: PathBuf,
    pub work: PathBuf,
    pub pairs: u32,
    pub seconds: u64,
    pub interval_seconds: u32,
    pub seed: u64,
    pub scenarios: Vec<Scenario>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Application {
    pub requests: u64,
    pub errors: u64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentCost {
    pub cpu_percent: Option<f64>,
    pub rss_kib: Option<u64>,
    pub peak_rss_kib: Option<u64>,
    pub threads: Option<u64>,
    pub wakeups_per_second: Option<f64>,
    pub written_bytes_per_second: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunRecord {
    pub pair: u32,
    pub order: String,
    pub with_agent: bool,
    pub reliable: bool,
    pub reasons: Vec<String>,
    pub load_start: Option<f64>,
    pub load_end: Option<f64>,
    pub app: Application,
    pub agent: Option<AgentCost>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub pairs: u32,
    pub reliable_pairs: u32,
    pub agent_cpu_percent: Interval,
    pub agent_rss_kib: Interval,
    pub p95_latency_change_percent: Interval,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioRecord {
    pub name: String,
    pub runs: Vec<RunRecord>,
    pub summary: Summary,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentIdentity {
    pub version: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostSummary {
    pub cpus: u64,
    pub memory_mib: u64,
    pub load_start: Option<f64>,
    pub load_end: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub schema: u32,
    pub agent: AgentIdentity,
    pub interval_seconds: u32,
    pub seconds: u64,
    pub pairs: u32,
    pub seed: u64,
    pub host: HostSummary,
    pub scenarios: Vec<ScenarioRecord>,
}

struct Group(Child);

impl Drop for Group {
    fn drop(&mut self) {
        crate::engine::terminate(&mut self.0);
    }
}

fn spawn(program: &Path, args: &[String]) -> Result<Group, LabError> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(Group)
        .map_err(|error| LabError::Command {
            program: program.to_string_lossy().into_owned(),
            detail: error.to_string(),
        })
}

fn lab(exe: &Path, args: &[&str]) -> Result<Group, LabError> {
    let mut all = vec!["workload".to_owned()];
    all.extend(args.iter().map(|item| (*item).to_owned()));
    spawn(exe, &all)
}

fn agent_config(trace: &Path, interval: u32) -> String {
    format!(
        "[agent]\ninterval = \"{interval}s\"\n\n[models]\nenabled = false\n\n[status]\nenabled = false\n\n\
         [recorder]\nenabled = true\npath = \"{}\"\nmax_bytes = 67108864\nkeep = 1\n",
        trace.display()
    )
}

fn pause(length: Duration, interrupt: &crate::engine::Interrupt) -> Result<(), LabError> {
    let end = Instant::now() + length;
    while Instant::now() < end {
        if interrupt.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(LabError::Interrupted);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn rss_of(pid: u32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
}

fn per_second(value: Option<u64>, seconds: f64) -> Option<f64> {
    value.map(|count| f64::from(u32::try_from(count).unwrap_or(u32::MAX)) / seconds)
}

fn agent_cost(cost: &CostRecord, rss: Option<u64>, seconds: f64) -> AgentCost {
    AgentCost {
        cpu_percent: cost.cpu_seconds.map(|cpu| cpu / seconds * 100.0),
        rss_kib: rss,
        peak_rss_kib: cost.peak_rss_kib,
        threads: cost.threads,
        wakeups_per_second: per_second(cost.voluntary_context_switches, seconds),
        written_bytes_per_second: per_second(cost.written_bytes, seconds),
    }
}

struct Single<'a> {
    options: &'a Options,
    scenario: Scenario,
    pair: u32,
    with_agent: bool,
    order: &'static str,
}

fn one(single: &Single<'_>, interrupt: &crate::engine::Interrupt) -> Result<RunRecord, LabError> {
    let options = single.options;
    let paths = HostPaths::system();
    let tag = format!("{}-{}-{}", single.scenario.name(), single.pair, u8::from(single.with_agent));
    let dir = options.work.join(&tag);
    fs::create_dir_all(&dir).map_err(|error| LabError::io(&dir, error))?;
    let before = observe(&paths);
    let seconds = options.seconds.to_string();
    let lifetime = (options.seconds + 20).to_string();
    let port = dir.join("port");
    let report = dir.join("report.json");
    let mut guards: Vec<Group> = Vec::new();
    if single.scenario != Scenario::Idle {
        let port_text = port.to_string_lossy().into_owned();
        guards.push(lab(
            &options.exe,
            &["serve", "--port-file", &port_text, "--seconds", &lifetime],
        )?);
        for _ in 0..50 {
            if port.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        guards.push(lab(
            &options.exe,
            &[
                "request",
                "--port-file",
                &port_text,
                "--rate",
                "200",
                "--connections",
                "4",
                "--seconds",
                &seconds,
                "--report",
                &report.to_string_lossy(),
            ],
        )?);
    }
    if single.scenario == Scenario::MemoryPressure {
        let held = MEMORY_HELD_MIB.min(before.memory_available_kib.unwrap_or(0) / 1024 / 4).max(64);
        guards.push(lab(
            &options.exe,
            &["memory-hold", "--mib", &held.to_string(), "--seconds", &lifetime],
        )?);
    }
    let started = Instant::now();
    let mut agent = None;
    if single.with_agent {
        let trace = dir.join("trace.jsonl");
        let config = dir.join("sysora.toml");
        fs::write(&config, agent_config(&trace, options.interval_seconds))
            .map_err(|error| LabError::io(&config, error))?;
        agent = Some(spawn(
            &options.agent,
            &["--config".to_owned(), config.to_string_lossy().into_owned(), "run".to_owned()],
        )?);
    }
    pause(Duration::from_secs(options.seconds), interrupt)?;
    let elapsed = started.elapsed().as_secs_f64();
    let cost = agent.as_ref().map(|group| {
        let pid = group.0.id();
        let cost = read_cost(pid);
        agent_cost(&cost, rss_of(pid), elapsed)
    });
    drop(agent);
    pause(Duration::from_millis(1500), interrupt)?;
    let after = observe(&paths);
    drop(guards);
    let app = fs::read_to_string(&report)
        .ok()
        .and_then(|text| serde_json::from_str::<Application>(&text).ok())
        .unwrap_or_default();
    let mut reasons = Vec::new();
    for (state, when) in [(&before, "start"), (&after, "end")] {
        if let Some(reason) = crate::engine::load_reason(state.load_one, state.cpus, when) {
            reasons.push(reason);
        }
    }
    let _ = fs::remove_dir_all(&dir);
    Ok(RunRecord {
        pair: single.pair,
        order: single.order.to_owned(),
        with_agent: single.with_agent,
        reliable: reasons.is_empty(),
        reasons,
        load_start: before.load_one,
        load_end: after.load_one,
        app,
        agent: cost,
    })
}

fn summarize(runs: &[RunRecord], pairs: u32, seed: u64) -> Summary {
    let by_pair =
        |with: bool, pair: u32| runs.iter().find(|run| run.pair == pair && run.with_agent == with);
    let mut cpu = Vec::new();
    let mut rss = Vec::new();
    let mut without = Vec::new();
    let mut with_p95 = Vec::new();
    let mut reliable_pairs = 0;
    for pair in 1..=pairs {
        let (Some(base), Some(other)) = (by_pair(false, pair), by_pair(true, pair)) else {
            continue;
        };
        if !(base.reliable && other.reliable) {
            continue;
        }
        reliable_pairs += 1;
        if let Some(agent) = &other.agent {
            cpu.extend(agent.cpu_percent);
            rss.extend(agent.rss_kib.map(|kib| f64::from(u32::try_from(kib).unwrap_or(u32::MAX))));
        }
        if let (Some(a), Some(b)) = (base.app.p95_ms, other.app.p95_ms) {
            without.push(a);
            with_p95.push(b);
        }
    }
    Summary {
        pairs,
        reliable_pairs,
        agent_cpu_percent: bootstrap_mean(&cpu, RESAMPLES, LEVEL, seed),
        agent_rss_kib: bootstrap_mean(&rss, RESAMPLES, LEVEL, seed + 1),
        p95_latency_change_percent: paired_change(&without, &with_p95, RESAMPLES, LEVEL, seed + 2),
    }
}

pub fn measure(
    options: &Options,
    interrupt: &crate::engine::Interrupt,
) -> Result<Report, LabError> {
    if options.pairs == 0 || options.pairs > MAXIMUM_PAIRS {
        return Err(LabError::invalid(format!("pairs must be from 1 to {MAXIMUM_PAIRS}")));
    }
    if options.seconds == 0 || options.seconds > MAXIMUM_SECONDS {
        return Err(LabError::invalid(format!("seconds must be from 1 to {MAXIMUM_SECONDS}")));
    }
    let paths = HostPaths::system();
    let state = observe(&paths);
    let mut scenarios = Vec::new();
    for scenario in &options.scenarios {
        let mut runs = Vec::new();
        for pair in 1..=options.pairs {
            let without_first = (options.seed + u64::from(pair)).is_multiple_of(2);
            let order = if without_first { "without-first" } else { "with-first" };
            for with_agent in if without_first { [false, true] } else { [true, false] } {
                let single = Single { options, scenario: *scenario, pair, with_agent, order };
                runs.push(one(&single, interrupt)?);
            }
        }
        let summary = summarize(&runs, options.pairs, options.seed);
        scenarios.push(ScenarioRecord { name: scenario.name().to_owned(), runs, summary });
    }
    Ok(Report {
        schema: SCHEMA,
        agent: AgentIdentity {
            version: version(&options.agent)?,
            sha256: sha256_of(&options.agent)?,
        },
        interval_seconds: options.interval_seconds,
        seconds: options.seconds,
        pairs: options.pairs,
        seed: options.seed,
        host: HostSummary {
            cpus: u64::try_from(state.cpus).unwrap_or(0),
            memory_mib: state.memory_total_kib.unwrap_or(0) / 1024,
            load_start: state.load_one,
            load_end: observe(&paths).load_one,
        },
        scenarios,
    })
}

#[cfg(test)]
mod tests {
    use super::{Application, RunRecord, Scenario, summarize};

    fn run(pair: u32, with_agent: bool, reliable: bool, p95: f64, cpu: f64) -> RunRecord {
        RunRecord {
            pair,
            order: "with-first".to_owned(),
            with_agent,
            reliable,
            reasons: Vec::new(),
            load_start: None,
            load_end: None,
            app: Application {
                requests: 10,
                errors: 0,
                p50_ms: None,
                p95_ms: Some(p95),
                p99_ms: None,
            },
            agent: with_agent.then_some(super::AgentCost {
                cpu_percent: Some(cpu),
                rss_kib: Some(6000),
                peak_rss_kib: None,
                threads: None,
                wakeups_per_second: None,
                written_bytes_per_second: None,
            }),
        }
    }

    #[test]
    fn scenarios_have_stable_names() {
        for scenario in Scenario::ALL {
            assert_eq!(Scenario::parse(scenario.name()), Some(scenario));
        }
        assert_eq!(Scenario::parse("other"), None);
    }

    #[test]
    fn an_unreliable_run_drops_its_whole_pair_from_the_summary() {
        let runs = vec![
            run(1, false, true, 1.0, 0.0),
            run(1, true, true, 1.1, 0.4),
            run(2, false, true, 1.0, 0.0),
            run(2, true, false, 5.0, 9.0),
        ];
        let summary = summarize(&runs, 2, 1);
        assert_eq!(summary.pairs, 2);
        assert_eq!(summary.reliable_pairs, 1);
        assert_eq!(summary.agent_cpu_percent.mean, Some(0.4));
        assert!((summary.p95_latency_change_percent.mean.unwrap() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn no_reliable_pair_leaves_the_values_absent() {
        let runs = vec![run(1, false, false, 1.0, 0.0), run(1, true, true, 1.0, 1.0)];
        let summary = summarize(&runs, 1, 1);
        assert_eq!(summary.reliable_pairs, 0);
        assert_eq!(summary.agent_cpu_percent.mean, None);
    }
}
