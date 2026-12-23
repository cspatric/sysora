use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{Freshness, SeriesStore};
use sysora_telemetry::{Sample, Timestamp};

use crate::Finding;
use crate::calibration::{CalibrationReport, LearnedEntry};

#[derive(Clone, Copy, Debug)]
pub struct Update<'a> {
    pub at: Timestamp,
    pub samples: &'a [Sample],
    pub store: &'a SeriesStore,
    pub max_age: Duration,
}

impl<'a> Update<'a> {
    pub fn new(at: Timestamp, samples: &'a [Sample], store: &'a SeriesStore) -> Self {
        Self { at, samples, store, max_age: Duration::ZERO }
    }

    #[must_use]
    pub fn max_age(mut self, max_age: Duration) -> Self {
        self.max_age = max_age;
        self
    }

    pub fn freshness(&self) -> Freshness {
        Freshness::new(self.at, self.max_age)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Evaluated,
    Insufficient,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcomes {
    pub evaluated: u64,
    pub insufficient: u64,
    pub unavailable: u64,
}

impl Outcomes {
    pub fn record(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Evaluated => self.evaluated += 1,
            Outcome::Insufficient => self.insufficient += 1,
            Outcome::Unavailable => self.unavailable += 1,
        }
    }

    pub const fn total(&self) -> u64 {
        self.evaluated + self.insufficient + self.unavailable
    }
}

pub trait Observer: Send {
    fn name(&self) -> &str;

    fn observe(&mut self, update: &Update<'_>, output: &mut Output);

    fn calibration(&self) -> Vec<CalibrationReport> {
        Vec::new()
    }

    fn learned(&self) -> Vec<LearnedEntry> {
        Vec::new()
    }
}

#[derive(Debug, Default)]
pub struct Output {
    findings: Vec<Finding>,
    samples: Vec<Sample>,
    faults: Vec<String>,
    outcomes: Outcomes,
}

impl Output {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn finding(&mut self, finding: Finding) {
        self.findings.push(finding);
    }

    pub fn sample(&mut self, sample: Sample) {
        self.samples.push(sample);
    }

    pub fn fault(&mut self, message: impl Into<String>) {
        self.faults.push(message.into());
    }

    pub fn record(&mut self, outcome: Outcome) {
        self.outcomes.record(outcome);
    }

    pub fn outcomes(&self) -> Outcomes {
        self.outcomes
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    pub fn faults(&self) -> &[String] {
        &self.faults
    }

    pub fn into_parts(self) -> (Vec<Finding>, Vec<Sample>, Vec<String>) {
        (self.findings, self.samples, self.faults)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_event_engine::{SeriesStore, StoreLimits};
    use sysora_telemetry::{Metric, Sample, Timestamp, Unit};

    use super::{Outcome, Output, Update};

    #[test]
    fn collects_samples_and_faults_in_order() {
        let metric = Metric::gauge("model.score", Unit::Ratio);
        let mut output = Output::new();
        output.sample(Sample::new(&metric, 0.5, Timestamp::EPOCH));
        output.fault("first");
        output.fault(String::from("second"));
        assert_eq!(output.samples().len(), 1);
        assert_eq!(output.faults(), ["first", "second"]);
        assert_eq!(output.findings().len(), 0);
        let (findings, samples, faults) = output.into_parts();
        assert_eq!((findings.len(), samples.len(), faults.len()), (0, 1, 2));
    }

    #[test]
    fn outcomes_are_counted_per_kind() {
        let mut output = Output::new();
        output.record(Outcome::Evaluated);
        output.record(Outcome::Evaluated);
        output.record(Outcome::Insufficient);
        output.record(Outcome::Unavailable);
        let outcomes = output.outcomes();
        assert_eq!((outcomes.evaluated, outcomes.insufficient, outcomes.unavailable), (2, 1, 1));
        assert_eq!(outcomes.total(), 4);
    }

    #[test]
    fn a_new_update_demands_points_from_the_current_round() {
        let store = SeriesStore::new(StoreLimits::default());
        let update = Update::new(Timestamp::EPOCH, &[], &store);
        assert_eq!(update.freshness().max_age, Duration::ZERO);
        let relaxed = update.max_age(Duration::from_secs(15));
        assert_eq!(relaxed.freshness().max_age, Duration::from_secs(15));
    }
}
