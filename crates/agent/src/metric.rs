use std::time::Duration;

use sysora_telemetry::{Labels, Metric, Sample, Timestamp, Unit, count_as_f64, lossy_f64};

pub const TICK_DURATION_SECONDS: Metric =
    Metric::gauge("agent.tick_duration_seconds", Unit::Seconds);
pub const COLLECTOR_ERRORS: Metric = Metric::gauge("agent.collector_errors", Unit::Count);
pub const SERIES: Metric = Metric::gauge("agent.series", Unit::Count);
pub const SAMPLES_REJECTED_TOTAL: Metric =
    Metric::counter("agent.samples_rejected_total", Unit::Count);
pub const SINK_ERRORS_TOTAL: Metric = Metric::counter("agent.sink_errors_total", Unit::Count);
pub const OBSERVER_FAULTS_TOTAL: Metric =
    Metric::counter("agent.observer_faults_total", Unit::Count);
pub const OBSERVERS_DISABLED: Metric = Metric::gauge("agent.observers_disabled", Unit::Count);
pub const OPEN_INCIDENTS: Metric = Metric::gauge("agent.open_incidents", Unit::Count);
pub const MODELS_LOADED: Metric = Metric::gauge("agent.models_loaded", Unit::Count);
pub const MODELS_REJECTED: Metric = Metric::gauge("agent.models_rejected", Unit::Count);
pub const GOVERNOR_LEVEL: Metric = Metric::gauge("agent.governor_level", Unit::Count);
pub const GOVERNOR_TRANSITIONS_TOTAL: Metric =
    Metric::counter("agent.governor_transitions_total", Unit::Count);
pub const BUDGET_RATIO: Metric = Metric::gauge("agent.budget_ratio", Unit::Ratio);
pub const SOURCES_PAUSED: Metric = Metric::gauge("agent.sources_paused", Unit::Count);
pub const STAGE_DURATION_SECONDS: Metric =
    Metric::gauge("agent.stage_duration_seconds", Unit::Seconds);
pub const COMPONENT_CPU_PERCENT: Metric =
    Metric::gauge("agent.component_cpu_percent", Unit::Percent);
pub const SINK_QUEUE_DEPTH: Metric = Metric::gauge("agent.sink_queue_depth", Unit::Count);
pub const SINK_DROPPED_TOTAL: Metric = Metric::counter("agent.sink_dropped_total", Unit::Count);
pub const SINK_LATENCY_SECONDS: Metric = Metric::gauge("agent.sink_latency_seconds", Unit::Seconds);
pub const MODEL_INFERENCES_TOTAL: Metric =
    Metric::counter("agent.model_inferences_total", Unit::Count);
pub const MODEL_LATENCY_SECONDS: Metric =
    Metric::gauge("agent.model_latency_seconds", Unit::Seconds);
pub const CAPS_HIT_TOTAL: Metric = Metric::counter("agent.caps_hit_total", Unit::Count);
pub const RELOADS_TOTAL: Metric = Metric::counter("agent.reloads_total", Unit::Count);
pub const RELOAD_FAILURES_TOTAL: Metric =
    Metric::counter("agent.reload_failures_total", Unit::Count);
pub const TIER_SERIES: Metric = Metric::gauge("agent.tier_series", Unit::Count);
pub const TIER_BYTES: Metric = Metric::gauge("agent.tier_bytes", Unit::Bytes);
pub const BASELINE_SAVES_TOTAL: Metric = Metric::counter("agent.baseline_saves_total", Unit::Count);

static ALL: &[Metric] = &[
    TICK_DURATION_SECONDS,
    COLLECTOR_ERRORS,
    SERIES,
    SAMPLES_REJECTED_TOTAL,
    SINK_ERRORS_TOTAL,
    OBSERVER_FAULTS_TOTAL,
    OBSERVERS_DISABLED,
    OPEN_INCIDENTS,
    MODELS_LOADED,
    MODELS_REJECTED,
    GOVERNOR_LEVEL,
    GOVERNOR_TRANSITIONS_TOTAL,
    BUDGET_RATIO,
    SOURCES_PAUSED,
    STAGE_DURATION_SECONDS,
    COMPONENT_CPU_PERCENT,
    SINK_QUEUE_DEPTH,
    SINK_DROPPED_TOTAL,
    SINK_LATENCY_SECONDS,
    MODEL_INFERENCES_TOTAL,
    MODEL_LATENCY_SECONDS,
    CAPS_HIT_TOTAL,
    RELOADS_TOTAL,
    RELOAD_FAILURES_TOTAL,
    TIER_SERIES,
    TIER_BYTES,
    BASELINE_SAVES_TOTAL,
];

pub fn catalog() -> &'static [Metric] {
    ALL
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LastTick {
    pub(crate) duration: Duration,
    pub(crate) collector_errors: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct Labeled {
    metric: Metric,
    key: &'static str,
    value: String,
    reading: f64,
}

impl Labeled {
    pub(crate) fn new(
        metric: &Metric,
        key: &'static str,
        value: impl Into<String>,
        reading: f64,
    ) -> Self {
        Self { metric: metric.clone(), key, value: value.into(), reading }
    }

    fn sample(&self, at: Timestamp) -> Sample {
        Sample::new(&self.metric, self.reading, at)
            .labeled(Labels::single(self.key, self.value.clone()))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GovernorVitals {
    pub(crate) level: u8,
    pub(crate) transitions: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TierVitals {
    pub(crate) series: usize,
    pub(crate) bytes: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Vitals {
    pub(crate) last_tick: Option<LastTick>,
    pub(crate) series: usize,
    pub(crate) samples_rejected: u64,
    pub(crate) sink_errors: u64,
    pub(crate) observer_faults: u64,
    pub(crate) observers_disabled: usize,
    pub(crate) open_incidents: usize,
    pub(crate) models_loaded: usize,
    pub(crate) models_rejected: usize,
    pub(crate) governor: Option<GovernorVitals>,
    pub(crate) sources_paused: usize,
    pub(crate) reloads: u64,
    pub(crate) reload_failures: u64,
    pub(crate) tiers: Option<TierVitals>,
    pub(crate) baseline_saves: Option<u64>,
    pub(crate) labeled: Vec<Labeled>,
}

impl Vitals {
    pub(crate) fn samples(&self, at: Timestamp) -> Vec<Sample> {
        let mut samples = vec![
            Sample::new(&SERIES, count_as_f64(self.series), at),
            Sample::new(&SAMPLES_REJECTED_TOTAL, lossy_f64(self.samples_rejected), at),
            Sample::new(&SINK_ERRORS_TOTAL, lossy_f64(self.sink_errors), at),
            Sample::new(&OBSERVER_FAULTS_TOTAL, lossy_f64(self.observer_faults), at),
            Sample::new(&OBSERVERS_DISABLED, count_as_f64(self.observers_disabled), at),
            Sample::new(&OPEN_INCIDENTS, count_as_f64(self.open_incidents), at),
            Sample::new(&MODELS_LOADED, count_as_f64(self.models_loaded), at),
            Sample::new(&MODELS_REJECTED, count_as_f64(self.models_rejected), at),
            Sample::new(&SOURCES_PAUSED, count_as_f64(self.sources_paused), at),
            Sample::new(&RELOADS_TOTAL, lossy_f64(self.reloads), at),
            Sample::new(&RELOAD_FAILURES_TOTAL, lossy_f64(self.reload_failures), at),
        ];
        if let Some(last) = self.last_tick {
            samples.push(Sample::new(&TICK_DURATION_SECONDS, last.duration.as_secs_f64(), at));
            samples.push(Sample::new(&COLLECTOR_ERRORS, count_as_f64(last.collector_errors), at));
        }
        if let Some(tiers) = self.tiers {
            samples.push(Sample::new(&TIER_SERIES, count_as_f64(tiers.series), at));
            samples.push(Sample::new(&TIER_BYTES, count_as_f64(tiers.bytes), at));
        }
        if let Some(saves) = self.baseline_saves {
            samples.push(Sample::new(&BASELINE_SAVES_TOTAL, lossy_f64(saves), at));
        }
        if let Some(governor) = self.governor {
            samples.push(Sample::new(&GOVERNOR_LEVEL, f64::from(governor.level), at));
            samples.push(Sample::new(
                &GOVERNOR_TRANSITIONS_TOTAL,
                lossy_f64(governor.transitions),
                at,
            ));
        }
        samples.extend(self.labeled.iter().map(|labeled| labeled.sample(at)));
        samples
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use sysora_telemetry::{Metric, Timestamp};

    use super::{
        BUDGET_RATIO, CAPS_HIT_TOTAL, COMPONENT_CPU_PERCENT, GovernorVitals, Labeled, LastTick,
        MODEL_INFERENCES_TOTAL, MODEL_LATENCY_SECONDS, SINK_DROPPED_TOTAL, SINK_LATENCY_SECONDS,
        SINK_QUEUE_DEPTH, STAGE_DURATION_SECONDS, TierVitals, Vitals, catalog,
    };

    fn names(vitals: &Vitals) -> BTreeSet<String> {
        vitals
            .samples(Timestamp::from_unix_millis(1_000))
            .iter()
            .map(|sample| sample.metric.name().to_owned())
            .collect()
    }

    fn complete() -> Vitals {
        let labeled = [
            (&BUDGET_RATIO, "resource"),
            (&STAGE_DURATION_SECONDS, "stage"),
            (&COMPONENT_CPU_PERCENT, "component"),
            (&SINK_QUEUE_DEPTH, "sink"),
            (&SINK_DROPPED_TOTAL, "sink"),
            (&SINK_LATENCY_SECONDS, "sink"),
            (&MODEL_INFERENCES_TOTAL, "model"),
            (&MODEL_LATENCY_SECONDS, "model"),
            (&CAPS_HIT_TOTAL, "cap"),
        ];
        let labeled: Vec<Labeled> =
            labeled.into_iter().map(|(metric, key)| Labeled::new(metric, key, "x", 1.0)).collect();
        Vitals {
            last_tick: Some(LastTick { duration: Duration::from_millis(250), collector_errors: 1 }),
            governor: Some(GovernorVitals { level: 1, transitions: 2 }),
            tiers: Some(TierVitals { series: 3, bytes: 4_096 }),
            baseline_saves: Some(2),
            labeled,
            ..Vitals::default()
        }
    }

    #[test]
    fn the_first_round_reports_only_what_needs_no_earlier_round() {
        let reported = names(&Vitals::default());
        for name in [
            "agent.tick_duration_seconds",
            "agent.collector_errors",
            "agent.governor_level",
            "agent.governor_transitions_total",
            "agent.stage_duration_seconds",
        ] {
            assert!(!reported.contains(name), "{name}");
        }
        assert!(reported.contains("agent.series"));
        assert!(reported.contains("agent.sources_paused"));
    }

    #[test]
    fn a_complete_set_of_vitals_reports_every_cataloged_metric() {
        let expected: BTreeSet<String> =
            catalog().iter().map(|metric| metric.name().to_owned()).collect();
        assert_eq!(names(&complete()), expected);
    }

    #[test]
    fn values_are_carried_over_exactly() {
        let vitals = Vitals {
            last_tick: Some(LastTick {
                duration: Duration::from_millis(1_500),
                collector_errors: 2,
            }),
            series: 120,
            samples_rejected: 7,
            sink_errors: 3,
            observer_faults: 4,
            observers_disabled: 1,
            open_incidents: 2,
            models_loaded: 5,
            models_rejected: 1,
            governor: Some(GovernorVitals { level: 2, transitions: 9 }),
            sources_paused: 3,
            reloads: 4,
            reload_failures: 1,
            tiers: Some(TierVitals { series: 6, bytes: 2_048 }),
            baseline_saves: Some(8),
            labeled: Vec::new(),
        };
        let samples = vitals.samples(Timestamp::from_unix_millis(5_000));
        let value = |name: &str| {
            samples.iter().find(|sample| sample.metric.name() == name).map(|sample| sample.value)
        };
        assert_eq!(value("agent.tick_duration_seconds"), Some(1.5));
        assert_eq!(value("agent.collector_errors"), Some(2.0));
        assert_eq!(value("agent.series"), Some(120.0));
        assert_eq!(value("agent.samples_rejected_total"), Some(7.0));
        assert_eq!(value("agent.sink_errors_total"), Some(3.0));
        assert_eq!(value("agent.observer_faults_total"), Some(4.0));
        assert_eq!(value("agent.observers_disabled"), Some(1.0));
        assert_eq!(value("agent.open_incidents"), Some(2.0));
        assert_eq!(value("agent.models_loaded"), Some(5.0));
        assert_eq!(value("agent.models_rejected"), Some(1.0));
        assert_eq!(value("agent.governor_level"), Some(2.0));
        assert_eq!(value("agent.governor_transitions_total"), Some(9.0));
        assert_eq!(value("agent.sources_paused"), Some(3.0));
        assert_eq!(value("agent.reloads_total"), Some(4.0));
        assert_eq!(value("agent.reload_failures_total"), Some(1.0));
        assert_eq!(value("agent.tier_series"), Some(6.0));
        assert_eq!(value("agent.tier_bytes"), Some(2_048.0));
        assert_eq!(value("agent.baseline_saves_total"), Some(8.0));
        assert!(samples.iter().all(|sample| sample.at == Timestamp::from_unix_millis(5_000)));
    }

    #[test]
    fn labeled_values_carry_their_label() {
        let vitals = Vitals {
            labeled: vec![Labeled::new(&SINK_QUEUE_DEPTH, "sink", "file", 12.0)],
            ..Vitals::default()
        };
        let samples = vitals.samples(Timestamp::from_unix_millis(1_000));
        let sample = samples
            .iter()
            .find(|sample| sample.metric.name() == "agent.sink_queue_depth")
            .expect("the labeled sample is reported");
        assert_eq!(sample.labels.get("sink"), Some("file"));
        assert!((sample.value - 12.0).abs() < 1e-12);
    }

    #[test]
    fn metric_names_are_unique_and_namespaced() {
        let names: BTreeSet<&str> = catalog().iter().map(Metric::name).collect();
        assert_eq!(names.len(), catalog().len());
        assert!(names.iter().all(|name| name.starts_with("agent.")));
    }
}
