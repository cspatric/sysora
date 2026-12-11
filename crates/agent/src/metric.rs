use std::time::Duration;

use sysora_telemetry::{Metric, Sample, Timestamp, Unit, count_as_f64, lossy_f64};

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
];

pub fn catalog() -> &'static [Metric] {
    ALL
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LastTick {
    pub(crate) duration: Duration,
    pub(crate) collector_errors: usize,
}

#[derive(Clone, Copy, Debug, Default)]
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
        ];
        if let Some(last) = self.last_tick {
            samples.push(Sample::new(&TICK_DURATION_SECONDS, last.duration.as_secs_f64(), at));
            samples.push(Sample::new(&COLLECTOR_ERRORS, count_as_f64(last.collector_errors), at));
        }
        samples
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use sysora_telemetry::{Metric, Timestamp};

    use super::{LastTick, Vitals, catalog};

    fn names(vitals: &Vitals) -> BTreeSet<String> {
        vitals
            .samples(Timestamp::from_unix_millis(1_000))
            .iter()
            .map(|sample| sample.metric.name().to_owned())
            .collect()
    }

    #[test]
    fn the_first_round_reports_everything_except_the_previous_tick() {
        let reported = names(&Vitals::default());
        assert!(!reported.contains("agent.tick_duration_seconds"));
        assert!(!reported.contains("agent.collector_errors"));
        assert_eq!(reported.len(), catalog().len() - 2);
    }

    #[test]
    fn later_rounds_report_every_cataloged_metric() {
        let vitals = Vitals {
            last_tick: Some(LastTick { duration: Duration::from_millis(250), collector_errors: 1 }),
            ..Vitals::default()
        };
        let expected: BTreeSet<String> =
            catalog().iter().map(|metric| metric.name().to_owned()).collect();
        assert_eq!(names(&vitals), expected);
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
        assert!(samples.iter().all(|sample| sample.at == Timestamp::from_unix_millis(5_000)));
    }

    #[test]
    fn metric_names_are_unique_and_namespaced() {
        let names: BTreeSet<&str> = catalog().iter().map(Metric::name).collect();
        assert_eq!(names.len(), catalog().len());
        assert!(names.iter().all(|name| name.starts_with("agent.")));
    }
}
