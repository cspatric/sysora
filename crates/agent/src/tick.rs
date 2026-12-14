use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickReport {
    pub at: Timestamp,
    pub samples: usize,
    pub findings: usize,
    pub incident_events: usize,
    pub collector_errors: usize,
    #[serde(default)]
    pub discontinuities: usize,
    pub observer_faults: usize,
    pub sink_errors: usize,
    pub duration: Duration,
}
