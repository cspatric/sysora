#![allow(clippy::unwrap_used)]

#[cfg(test)]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use support::FakeHost;
use sysora_agent::{Agent, Config, Observation, TraceHeader};
use sysora_collectors::Discontinuity;
use sysora_event_engine::CLOCK_STEP_TOLERANCE;
use sysora_models::{Feature, InputSpec, Model, ModelError, Thresholds};
use sysora_observers::{Domain, ModelObserver};
use sysora_telemetry::{GapReason, Labels, Metric, Sample, Timestamp, Unit};

const TOLERANCE: f32 = 1e-6;
const MIN_CASES: usize = 10;

#[derive(Debug, Deserialize)]
struct Fixture {
    schema: u32,
    limits: Limits,
    cases: Vec<Case>,
}

#[derive(Debug, Deserialize)]
struct Limits {
    capacity_per_series: usize,
    clock_step_tolerance_ms: u128,
}

#[derive(Debug, Deserialize)]
struct Case {
    name: String,
    interval_ms: u64,
    window: usize,
    features: Vec<Feature>,
    ticks: Vec<Tick>,
}

#[derive(Debug, Deserialize)]
struct Tick {
    at: u64,
    #[serde(default)]
    interruptions: Vec<usize>,
    readings: Vec<(usize, Reading)>,
    input: Option<Vec<f32>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Reading {
    Number(f64),
    Text(String),
}

impl Reading {
    fn value(&self) -> f64 {
        match self {
            Self::Number(value) => *value,
            Self::Text(text) => text.parse().unwrap(),
        }
    }
}

#[derive(Debug)]
struct Recorder {
    inputs: Arc<Mutex<Vec<Vec<f32>>>>,
    input_len: usize,
}

impl Model for Recorder {
    fn input_len(&self) -> usize {
        self.input_len
    }

    fn output_len(&self) -> usize {
        1
    }

    fn memory_bytes(&self) -> usize {
        0
    }

    fn predict(&self, input: &[f32]) -> Result<Vec<f32>, ModelError> {
        self.inputs.lock().unwrap().push(input.to_vec());
        Ok(vec![0.0])
    }
}

struct Probe {
    metrics: Vec<Metric>,
    labels: Vec<Labels>,
}

impl Probe {
    fn new(features: &[Feature]) -> Self {
        Self {
            metrics: features
                .iter()
                .map(|feature| Metric::owned_gauge(feature.series.clone(), Unit::Ratio))
                .collect(),
            labels: features
                .iter()
                .map(|feature| Labels::from_pairs(feature.labels.clone()))
                .collect(),
        }
    }

    fn sample(&self, index: usize, value: f64, at: Timestamp) -> Sample {
        Sample::new(&self.metrics[index], value, at).labeled(self.labels[index].clone())
    }

    fn interruption(&self, index: usize, at: Timestamp) -> Discontinuity {
        Discontinuity { key: self.sample(index, 0.0, at).key(), reason: GapReason::CounterReset }
    }
}

fn fixture() -> Fixture {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ml/tests/fixtures/windows/cases.json");
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn replayed_inputs(case: &Case) -> Vec<Option<Vec<f32>>> {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let spec =
        InputSpec { window: case.window, features: case.features.clone(), interval_ms: None };
    let model = Recorder { inputs: Arc::clone(&recorded), input_len: spec.input_len() };
    let observer = ModelObserver::new(
        "contract",
        Domain::Other,
        Box::new(model),
        spec,
        Thresholds { warning: 0.5, critical: 0.9 },
    )
    .unwrap();
    let header = TraceHeader::new(
        "0.0.0",
        "contract",
        Timestamp::from_unix_millis(0),
        Duration::from_millis(case.interval_ms),
        BTreeMap::new(),
    );
    let host = FakeHost::new();
    let mut agent =
        Agent::builder(host.config()).replaying(&header).observer(observer).build().unwrap();
    let probe = Probe::new(&case.features);
    case.ticks
        .iter()
        .map(|tick| {
            let at = Timestamp::from_unix_millis(tick.at);
            let samples = tick
                .readings
                .iter()
                .map(|(index, reading)| probe.sample(*index, reading.value(), at))
                .collect();
            let discontinuities =
                tick.interruptions.iter().map(|index| probe.interruption(*index, at)).collect();
            agent.replay(&Observation { at, samples, discontinuities });
            let mut inputs = recorded.lock().unwrap();
            assert!(inputs.len() <= 1, "{}: the model ran twice in one round", case.name);
            inputs.pop()
        })
        .collect()
}

fn assert_input(
    case: &str,
    position: usize,
    expected: Option<&Vec<f32>>,
    actual: Option<&Vec<f32>>,
) {
    assert_eq!(
        expected.is_some(),
        actual.is_some(),
        "{case}, tick {position}: expected {expected:?} but the model saw {actual:?}"
    );
    if let (Some(expected), Some(actual)) = (expected, actual) {
        assert_eq!(actual.len(), expected.len(), "{case}, tick {position}");
        for (want, got) in expected.iter().zip(actual) {
            assert!(
                (want - got).abs() <= TOLERANCE,
                "{case}, tick {position}: the model saw {actual:?} and not {expected:?}"
            );
        }
    }
}

#[test]
fn the_fixture_has_the_schema_this_test_reads() {
    assert_eq!(fixture().schema, 1);
}

#[test]
fn the_limits_the_fixture_records_are_the_ones_the_agent_applies() {
    let limits = fixture().limits;
    assert_eq!(Config::default().store.capacity_per_series.get(), limits.capacity_per_series);
    assert_eq!(CLOCK_STEP_TOLERANCE.as_millis(), limits.clock_step_tolerance_ms);
}

#[test]
fn the_fixture_exercises_runs_and_silences_alike() {
    let fixture = fixture();
    assert!(fixture.cases.len() >= MIN_CASES);
    let mut names: Vec<&str> = fixture.cases.iter().map(|case| case.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), fixture.cases.len());
    let outcomes: Vec<bool> = fixture
        .cases
        .iter()
        .flat_map(|case| case.ticks.iter().map(|tick| tick.input.is_none()))
        .collect();
    assert!(outcomes.iter().any(|silent| *silent));
    assert!(outcomes.iter().any(|silent| !*silent));
}

#[test]
fn the_agent_gives_the_model_the_input_the_fixture_expects() {
    for case in &fixture().cases {
        let actual = replayed_inputs(case);
        assert_eq!(actual.len(), case.ticks.len(), "{}", case.name);
        for (position, (tick, actual)) in case.ticks.iter().zip(&actual).enumerate() {
            assert_input(&case.name, position, tick.input.as_ref(), actual.as_ref());
        }
    }
}
