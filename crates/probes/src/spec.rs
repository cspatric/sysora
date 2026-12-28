use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysora_graph::Unavailable;
use sysora_telemetry::Timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostClass {
    C0,
    C1,
    C2,
    C3,
}

impl CostClass {
    pub const fn weight(self) -> f64 {
        match self {
            Self::C0 => 1.0,
            Self::C1 => 2.0,
            Self::C2 => 5.0,
            Self::C3 => 20.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskClass {
    ReadOnly,
    ReadOnlySensitive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeState {
    Observed,
    Denied,
    Absent,
    Raced,
    Truncated,
}

impl From<Unavailable> for ProbeState {
    fn from(why: Unavailable) -> Self {
        match why {
            Unavailable::Denied => Self::Denied,
            Unavailable::Absent | Unavailable::Failed => Self::Absent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ProbeSpec {
    pub name: &'static str,
    pub cost: CostClass,
    pub risk: RiskClass,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub time_budget: Duration,
    pub max_output_bytes: usize,
}

impl ProbeSpec {
    pub const fn new(name: &'static str, cost: CostClass, risk: RiskClass) -> Self {
        Self {
            name,
            cost,
            risk,
            time_budget: Duration::from_millis(crate::MAX_TIME_BUDGET_MS),
            max_output_bytes: 8_192,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub probe: String,
    pub sources: Vec<String>,
    pub at: Timestamp,
    pub entity: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProbeResult {
    pub state: ProbeState,
    pub value: Value,
    pub provenance: Provenance,
    pub notes: Vec<String>,
    pub elapsed_micros: u64,
    pub output_bytes: usize,
}

pub(crate) struct Meter {
    started: Instant,
    budget: Duration,
}

impl Meter {
    pub(crate) fn new(budget: Duration) -> Self {
        Self { started: Instant::now(), budget }
    }

    pub(crate) fn expired(&self) -> bool {
        self.started.elapsed() >= self.budget
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

pub(crate) struct Reading<T> {
    pub(crate) state: ProbeState,
    pub(crate) value: Option<T>,
    pub(crate) sources: Vec<String>,
    pub(crate) notes: Vec<String>,
}

impl<T> Reading<T> {
    pub(crate) fn observed(value: T, sources: Vec<String>) -> Self {
        Self { state: ProbeState::Observed, value: Some(value), sources, notes: Vec::new() }
    }

    pub(crate) fn partial(value: T, sources: Vec<String>, note: &str) -> Self {
        Self {
            state: ProbeState::Truncated,
            value: Some(value),
            sources,
            notes: vec![note.to_owned()],
        }
    }

    pub(crate) fn unavailable(why: Unavailable, source: &str) -> Self {
        let notes = if why == Unavailable::Failed {
            vec![format!("{source}: the read failed")]
        } else {
            Vec::new()
        };
        Self { state: why.into(), value: None, sources: vec![source.to_owned()], notes }
    }
}

pub(crate) trait Probe {
    type Input;
    type Output: Serialize;

    fn spec(&self) -> ProbeSpec;

    fn read(&self, fs: &crate::HostFs, input: &Self::Input, meter: &Meter)
    -> Reading<Self::Output>;
}

#[cfg(test)]
mod tests {
    use super::{CostClass, ProbeSpec, ProbeState, RiskClass};
    use sysora_graph::Unavailable;

    #[test]
    fn costs_are_ordered_and_every_spec_starts_within_the_time_ceiling() {
        assert!(CostClass::C0 < CostClass::C3);
        assert!(CostClass::C0.weight() < CostClass::C1.weight());
        let spec = ProbeSpec::new("x", CostClass::C0, RiskClass::ReadOnly);
        assert_eq!(spec.time_budget.as_millis(), 250);
    }

    #[test]
    fn the_kernel_refusing_a_read_is_denied_and_a_failure_is_absent() {
        assert_eq!(ProbeState::from(Unavailable::Denied), ProbeState::Denied);
        assert_eq!(ProbeState::from(Unavailable::Failed), ProbeState::Absent);
    }
}
