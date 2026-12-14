use std::io::BufRead;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use crate::{Agent, AgentError, Config, Sink, TraceReader};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayReport {
    pub rounds: u64,
    pub findings: u64,
    pub incident_events: u64,
    pub interruptions: u64,
    pub first_at: Option<Timestamp>,
    pub last_at: Option<Timestamp>,
    pub truncated: bool,
}

pub fn replay<R: BufRead>(
    config: Config,
    mut trace: TraceReader<R>,
    sink: impl Sink + 'static,
) -> Result<ReplayReport, AgentError> {
    let mut agent = Agent::builder(config).replaying(trace.header()).sink(sink).build()?;
    let mut report = ReplayReport::default();
    while let Some(observation) = trace.next_observation()? {
        let tick = agent.replay(&observation);
        report.rounds += 1;
        report.findings += u64::try_from(tick.findings).unwrap_or(u64::MAX);
        report.incident_events += u64::try_from(tick.incident_events).unwrap_or(u64::MAX);
        report.interruptions += u64::try_from(tick.discontinuities).unwrap_or(u64::MAX);
        report.first_at.get_or_insert(observation.at);
        report.last_at = Some(observation.at);
    }
    agent.stop();
    report.truncated = trace.truncated();
    Ok(report)
}
