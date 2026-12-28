use std::num::NonZeroUsize;

use sysora_event_engine::{SeriesStore, StoreLimits, TierConfig, TierSpec};
use sysora_telemetry::{Labels, Metric, Sample, Timestamp, Unit, lossy_f64};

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

    pub(crate) fn tiered(metrics: &[&str]) -> Self {
        let limits =
            StoreLimits { capacity_per_series: NonZeroUsize::new(128).unwrap(), max_series: 64 };
        let config = TierConfig {
            specs: vec![
                TierSpec { width_seconds: 60, capacity: 1_440 },
                TierSpec { width_seconds: 600, capacity: 1_008 },
            ],
            metrics: metrics.iter().map(|name| (*name).to_owned()).collect(),
            max_series: 8,
        };
        let store = SeriesStore::new(limits).with_tiers(config).unwrap();
        Self { store, at: Timestamp::from_unix_millis(1_000_000) }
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
        observer.observe(&Update::new(self.at, &[], &self.store), &mut output);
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

pub(crate) struct Draws(u64);

impl Draws {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn word(&mut self) -> u64 {
        let mut state = self.0;
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        self.0 = state;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn below(&mut self, bound: u64) -> u64 {
        self.word() % bound
    }

    pub(crate) fn unit(&mut self) -> f64 {
        lossy_f64(self.word() >> 11) / lossy_f64(1 << 53)
    }

    pub(crate) fn gauss(&mut self) -> f64 {
        (0..12).map(|_| self.unit()).sum::<f64>() - 6.0
    }
}
