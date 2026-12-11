use std::num::NonZeroUsize;

use sysora_event_engine::{SeriesStore, StoreLimits};
use sysora_telemetry::{Labels, Metric, Sample, Timestamp, Unit};

use crate::{Finding, Observer, Output, Update};

pub(crate) const STEP_MILLIS: u64 = 10_000;

pub(crate) struct Harness {
    pub store: SeriesStore,
    pub at: Timestamp,
}

impl Harness {
    pub(crate) fn new() -> Self {
        let limits =
            StoreLimits { capacity_per_series: NonZeroUsize::new(512).unwrap(), max_series: 64 };
        Self { store: SeriesStore::new(limits), at: Timestamp::from_unix_millis(1_000_000) }
    }

    pub(crate) fn feed(
        &mut self,
        name: &'static str,
        labels: &[(&'static str, &'static str)],
        value: f64,
    ) {
        let metric = Metric::gauge(name, Unit::Count);
        let labels = Labels::from_pairs(labels.iter().copied());
        self.store.ingest_one(&Sample::new(&metric, value, self.at).labeled(labels));
    }

    pub(crate) fn tick(&mut self) {
        self.at = Timestamp::from_unix_millis(self.at.as_unix_millis() + STEP_MILLIS);
    }

    pub(crate) fn observe(&self, observer: &mut dyn Observer) -> Output {
        let mut output = Output::new();
        observer.observe(&Update { at: self.at, samples: &[], store: &self.store }, &mut output);
        output
    }

    pub(crate) fn round(
        &mut self,
        observer: &mut dyn Observer,
        readings: &[(&'static str, f64)],
    ) -> Output {
        for (name, value) in readings {
            self.feed(name, &[], *value);
        }
        let output = self.observe(observer);
        self.tick();
        output
    }

    pub(crate) fn series(
        &mut self,
        observer: &mut dyn Observer,
        name: &'static str,
        values: &[f64],
    ) -> Vec<Finding> {
        let mut findings = Vec::new();
        for value in values {
            let output = self.round(observer, &[(name, *value)]);
            findings.extend(output.into_parts().0);
        }
        findings
    }
}
