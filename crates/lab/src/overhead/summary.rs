use std::fs;
use std::path::Path;

use serde::Serialize;

use super::measure::Report;
use crate::LabError;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Comparison {
    pub scenario: String,
    pub metric: String,
    pub base: Option<f64>,
    pub head: Option<f64>,
    pub change_percent: Option<f64>,
    pub exceeds: bool,
    pub comparable: bool,
}

pub fn read(path: &Path) -> Result<Report, LabError> {
    let text = fs::read_to_string(path).map_err(|error| LabError::io(path, error))?;
    serde_json::from_str(&text).map_err(LabError::Encode)
}

fn verdict(
    scenario: &str,
    metric: &str,
    base: &super::stats::Interval,
    head: &super::stats::Interval,
    threshold_percent: f64,
) -> Comparison {
    let (Some(base_mean), Some(head_mean)) = (base.mean, head.mean) else {
        return Comparison {
            scenario: scenario.to_owned(),
            metric: metric.to_owned(),
            base: base.mean,
            head: head.mean,
            change_percent: None,
            exceeds: false,
            comparable: false,
        };
    };
    let change =
        if base_mean > 0.0 { Some((head_mean - base_mean) / base_mean * 100.0) } else { None };
    let beyond = change.is_some_and(|value| value > threshold_percent);
    let separated = match (base.high, head.low) {
        (Some(base_high), Some(head_low)) => head_low > base_high,
        _ => true,
    };
    Comparison {
        scenario: scenario.to_owned(),
        metric: metric.to_owned(),
        base: Some(base_mean),
        head: Some(head_mean),
        change_percent: change,
        exceeds: beyond && separated,
        comparable: true,
    }
}

pub fn compare(
    base: &Report,
    head: &Report,
    threshold_percent: f64,
) -> Result<Vec<Comparison>, LabError> {
    if base.agent.sha256 == head.agent.sha256 {
        return Err(LabError::invalid("both reports were measured with the same agent binary"));
    }
    if base.interval_seconds != head.interval_seconds || base.seconds != head.seconds {
        return Err(LabError::invalid(
            "the reports were measured with different intervals or durations",
        ));
    }
    let mut out = Vec::new();
    for scenario in &head.scenarios {
        let Some(other) = base.scenarios.iter().find(|item| item.name == scenario.name) else {
            continue;
        };
        out.push(verdict(
            &scenario.name,
            "agent_cpu_percent",
            &other.summary.agent_cpu_percent,
            &scenario.summary.agent_cpu_percent,
            threshold_percent,
        ));
        out.push(verdict(
            &scenario.name,
            "agent_rss_kib",
            &other.summary.agent_rss_kib,
            &scenario.summary.agent_rss_kib,
            threshold_percent,
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::stats::Interval;
    use super::verdict;

    fn interval(mean: f64, low: f64, high: f64) -> Interval {
        Interval { mean: Some(mean), low: Some(low), high: Some(high) }
    }

    #[test]
    fn a_rise_beyond_the_threshold_and_the_interval_fails() {
        let verdict =
            verdict("idle", "cpu", &interval(1.0, 0.9, 1.1), &interval(1.5, 1.4, 1.6), 10.0);
        assert!(verdict.exceeds);
    }

    #[test]
    fn a_rise_inside_the_noise_does_not_fail() {
        let verdict =
            verdict("idle", "cpu", &interval(1.0, 0.5, 1.6), &interval(1.5, 1.2, 1.9), 10.0);
        assert!(!verdict.exceeds);
    }

    #[test]
    fn a_small_rise_does_not_fail() {
        let verdict =
            verdict("idle", "cpu", &interval(1.0, 0.99, 1.01), &interval(1.05, 1.04, 1.06), 10.0);
        assert!(!verdict.exceeds);
    }

    #[test]
    fn a_missing_value_is_not_comparable_and_never_fails() {
        let missing = Interval { mean: None, low: None, high: None };
        let verdict = verdict("idle", "cpu", &missing, &interval(9.0, 8.0, 10.0), 10.0);
        assert!(!verdict.comparable);
        assert!(!verdict.exceeds);
    }
}
