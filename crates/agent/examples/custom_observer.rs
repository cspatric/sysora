use std::collections::BTreeMap;
use std::io::{self, Write};
use std::thread;
use std::time::Duration;

use sysora_agent::{
    Agent, AgentError, Config, ModelsConfig, Record, Sink, SinkError, StatusConfig,
};
use sysora_observers::{Domain, Finding, Observer, Output, Phase, Severity, Subject, Update};
use sysora_telemetry::{Labels, SeriesKey, Timestamp};

const METRIC: &str = "mem.used_percent";
const ROUNDS: u32 = 3;

struct MemoryCeiling {
    ceiling: f64,
    exceeded: bool,
}

impl MemoryCeiling {
    fn new(ceiling: f64) -> Self {
        Self { ceiling, exceeded: false }
    }

    fn finding(&self, update: &Update<'_>, value: f64, phase: Phase) -> Finding {
        Finding {
            at: update.at,
            observer: "memory-ceiling".to_owned(),
            rule: "example.memory_ceiling".to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            phase,
            subject: Subject::of(&SeriesKey::new(METRIC, Labels::new())),
            summary: format!(
                "memory usage is {value:.1}% against a ceiling of {:.1}%",
                self.ceiling
            ),
            evidence: BTreeMap::from([
                ("value".to_owned(), value),
                ("ceiling".to_owned(), self.ceiling),
            ]),
            windows: Vec::new(),
        }
    }
}

impl Observer for MemoryCeiling {
    fn name(&self) -> &'static str {
        "memory-ceiling"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        let Some(sample) = update.samples.iter().find(|sample| sample.metric.name() == METRIC)
        else {
            return;
        };
        let above = sample.value > self.ceiling;
        match (above, self.exceeded) {
            (true, false) => output.finding(self.finding(update, sample.value, Phase::Raised)),
            (false, true) => output.finding(self.finding(update, sample.value, Phase::Cleared)),
            _ => {}
        }
        self.exceeded = above;
    }
}

struct Console;

impl Sink for Console {
    fn name(&self) -> &'static str {
        "console"
    }

    fn publish(&mut self, records: &[Record]) -> Result<(), SinkError> {
        let mut stdout = io::stdout().lock();
        for record in records {
            let line = match record {
                Record::Finding { finding, .. } => {
                    format!("finding  {:?} {}: {}", finding.phase, finding.rule, finding.summary)
                }
                Record::Incident { event, .. } => {
                    format!("incident {:?} in {}", event.change, event.incident.domain.as_str())
                }
                Record::Shadow { finding, .. } => {
                    format!("shadow   {:?} {}: {}", finding.phase, finding.rule, finding.summary)
                }
            };
            writeln!(stdout, "{line}")
                .map_err(|source| SinkError::Write { target: "console".to_owned(), source })?;
        }
        Ok(())
    }
}

fn main() -> Result<(), AgentError> {
    let ceiling = std::env::args().nth(1).and_then(|value| value.parse().ok()).unwrap_or(1.0);
    let config = Config {
        models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
        status: StatusConfig { enabled: false, ..StatusConfig::default() },
        sinks: Vec::new(),
        ..Config::default()
    };
    let mut agent =
        Agent::builder(config).sink(Console).observer(MemoryCeiling::new(ceiling)).build()?;
    for round in 0..ROUNDS {
        let report = agent.tick(Timestamp::now());
        let mut stdout = io::stdout().lock();
        let _ = writeln!(
            stdout,
            "round {round}: {} samples, {} findings, {} incident events",
            report.samples, report.findings, report.incident_events
        );
        drop(stdout);
        thread::sleep(Duration::from_secs(1));
    }
    agent.stop();
    Ok(())
}
