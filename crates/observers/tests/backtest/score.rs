use std::collections::BTreeMap;
use std::time::Duration;

use sysora_event_engine::Point;
use sysora_observers::trend::{
    Answer, Curvature, Method, Reach, Settings, Target, Verdict, forecast,
};
use sysora_telemetry::{count_as_f64, lossy_f64};

use crate::synthetic::{Case, toward};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forecaster {
    Auto,
    Robust,
    Damped,
    LinearFit,
    LastValue,
}

impl Forecaster {
    pub const ALL: [Self; 5] =
        [Self::Auto, Self::Robust, Self::Damped, Self::LinearFit, Self::LastValue];
}

#[derive(Clone, Debug)]
pub struct Call {
    pub state: &'static str,
    pub alarm: bool,
    pub median: Option<f64>,
    pub interval: Option<(f64, f64)>,
    pub horizon_value: Option<f64>,
    pub horizon_interval: Option<(f64, f64)>,
    pub confidence: Option<&'static str>,
    pub curvature: Option<&'static str>,
}

const fn curvature_name(curvature: Curvature) -> &'static str {
    match curvature {
        Curvature::None => "none",
        Curvature::Decelerating => "decelerating",
        Curvature::Accelerating => "accelerating",
    }
}

impl Call {
    const fn silent(state: &'static str) -> Self {
        Self {
            state,
            alarm: false,
            median: None,
            interval: None,
            horizon_value: None,
            horizon_interval: None,
            confidence: None,
            curvature: None,
        }
    }
}

pub fn least_squares(points: &[Point]) -> Option<(f64, f64)> {
    let first = points.first()?.at.as_unix_millis();
    let last = points.last()?.at.as_unix_millis();
    let seconds = |point: &Point| lossy_f64(point.at.as_unix_millis() - first) / 1_000.0;
    let count = count_as_f64(points.len());
    let mean_x = points.iter().map(seconds).sum::<f64>() / count;
    let mean_y = points.iter().map(|point| point.value).sum::<f64>() / count;
    let (mut covariance, mut variance) = (0.0, 0.0);
    for point in points {
        let x = seconds(point) - mean_x;
        covariance += x * (point.value - mean_y);
        variance += x * x;
    }
    if variance <= 0.0 {
        return None;
    }
    let slope = covariance / variance;
    let now = lossy_f64(last - first) / 1_000.0;
    Some((mean_y + slope * (now - mean_x), slope))
}

fn engine(method: Method, case: &Case, horizon: Duration) -> Call {
    let settings = Settings::default().method(method);
    let target = Target::new(Some(case.limit), horizon).heading(Some(case.heading)).at(case.now);
    let answer = forecast(&case.history, &target, &settings);
    let Answer::Fitted(prediction) = &answer else {
        return Call::silent(answer.state());
    };
    let time = match prediction.verdict {
        Verdict::Exhausting { time, .. } | Verdict::NotExhausting { time: Some(time), .. } => {
            Some(time)
        }
        _ => None,
    };
    Call {
        state: answer.state(),
        alarm: matches!(prediction.verdict, Verdict::Exhausting { reach: Reach::Within, .. }),
        median: time.map(|time| time.median_seconds),
        interval: time
            .map(|time| (time.earliest_seconds, time.latest_seconds.unwrap_or(f64::INFINITY))),
        horizon_value: Some(prediction.at_horizon.median),
        horizon_interval: Some((prediction.at_horizon.low, prediction.at_horizon.high)),
        confidence: prediction.assurance.as_ref().map(|assurance| assurance.confidence.as_str()),
        curvature: Some(curvature_name(prediction.curvature)),
    }
}

fn linear_fit(case: &Case, horizon: Duration) -> Call {
    let Some((level, slope)) = least_squares(&case.points) else {
        return Call::silent("linear_fit");
    };
    let sign = toward(case.heading);
    let gap = (case.limit - level) * sign;
    let speed = slope * sign;
    let seconds = if gap <= 0.0 {
        Some(0.0)
    } else if speed > 0.0 {
        Some(gap / speed)
    } else {
        None
    };
    Call {
        state: "linear_fit",
        alarm: seconds.is_some_and(|seconds| seconds <= horizon.as_secs_f64()),
        median: seconds,
        horizon_value: Some(level + slope * horizon.as_secs_f64()),
        ..Call::silent("linear_fit")
    }
}

fn last_value(case: &Case) -> Call {
    let value = case.points.last().map(|point| point.value);
    Call { horizon_value: value, ..Call::silent("last_value") }
}

pub fn call(who: Forecaster, case: &Case, horizon: Duration) -> Call {
    match who {
        Forecaster::Auto => engine(Method::Auto, case, horizon),
        Forecaster::Robust => engine(Method::Robust, case, horizon),
        Forecaster::Damped => engine(Method::Damped, case, horizon),
        Forecaster::LinearFit => linear_fit(case, horizon),
        Forecaster::LastValue => last_value(case),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Confusion {
    pub hits: usize,
    pub false_alarms: usize,
    pub misses: usize,
    pub quiet: usize,
}

impl Confusion {
    pub fn false_alarm_rate(self) -> Option<f64> {
        rate(self.false_alarms, self.false_alarms + self.quiet)
    }

    pub fn miss_rate(self) -> Option<f64> {
        rate(self.misses, self.misses + self.hits)
    }
}

pub fn rate(part: usize, whole: usize) -> Option<f64> {
    (whole > 0).then(|| count_as_f64(part) / count_as_f64(whole))
}

#[derive(Clone, Debug, Default)]
pub struct Calibration {
    pub cases: usize,
    pub covered: usize,
    pub errors: Vec<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Tally {
    pub cases: usize,
    pub states: BTreeMap<&'static str, usize>,
    pub interval_cases: usize,
    pub interval_hits: usize,
    pub horizon_cases: usize,
    pub horizon_hits: usize,
    pub time_errors: Vec<f64>,
    pub value_errors: Vec<f64>,
    pub alarms: Confusion,
    pub confidence: BTreeMap<&'static str, Calibration>,
    pub curvature: BTreeMap<&'static str, usize>,
}

impl Tally {
    pub fn add(&mut self, case: &Case, call: &Call, horizon: f64) {
        self.cases += 1;
        *self.states.entry(call.state).or_default() += 1;
        let truth = case.truth;
        let should_alarm = truth.seconds.is_some_and(|seconds| seconds <= horizon);
        let slot = match (should_alarm, call.alarm) {
            (true, true) => &mut self.alarms.hits,
            (false, true) => &mut self.alarms.false_alarms,
            (true, false) => &mut self.alarms.misses,
            (false, false) => &mut self.alarms.quiet,
        };
        *slot += 1;
        if let (Some(seconds), Some((low, high))) = (truth.seconds, call.interval) {
            self.interval_cases += 1;
            self.interval_hits += usize::from(low <= seconds && seconds <= high);
        }
        if let (Some(seconds), Some(median)) = (truth.seconds, call.median)
            && seconds > 1.0
        {
            self.time_errors.push((median - seconds).abs() / seconds);
        }
        if let Some(value) = call.horizon_value
            && truth.headroom > 0.0
        {
            self.value_errors.push((value - truth.at_horizon).abs() / truth.headroom);
        }
        if let Some(label) = call.curvature {
            *self.curvature.entry(label).or_default() += 1;
        }
        if let (Some(label), Some(seconds), Some((low, high)), Some(median)) =
            (call.confidence, truth.seconds, call.interval, call.median)
            && seconds > 1.0
        {
            let entry = self.confidence.entry(label).or_default();
            entry.cases += 1;
            entry.covered += usize::from(low <= seconds && seconds <= high);
            entry.errors.push((median - seconds).abs() / seconds);
        }
        if let Some((low, high)) = call.horizon_interval {
            self.horizon_cases += 1;
            self.horizon_hits += usize::from(low <= truth.at_horizon && truth.at_horizon <= high);
        }
    }

    pub fn answered(&self) -> usize {
        self.states
            .iter()
            .filter(|(state, _)| {
                !matches!(**state, "insufficient_history" | "series_reset" | "gap_too_large")
            })
            .map(|(_, count)| count)
            .sum()
    }

    pub fn state(&self, name: &str) -> usize {
        self.states.get(name).copied().unwrap_or(0)
    }
}

pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        sorted[middle - 1].midpoint(sorted[middle])
    })
}

pub fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| format!("{:.0}%", 100.0 * value))
}

pub fn fraction(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| format!("{value:.3}"))
}

pub fn count(value: u64) -> f64 {
    lossy_f64(value)
}
