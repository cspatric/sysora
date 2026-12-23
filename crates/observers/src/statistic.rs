use std::time::Duration;

use serde::{Deserialize, Deserializer, Serializer};
use sysora_event_engine::{Ewma, Freshness, Point, Series, Window};

use crate::rule::{Skip, observe_window};

const MIN_POINTS: usize = 3;
const EWMA_WINDOW_HALF_LIVES: u32 = 4;

pub(crate) mod optional_duration {
    use super::{Deserialize, Deserializer, Duration, Serializer};

    #[allow(clippy::ref_option)]
    pub fn serialize<S: Serializer>(
        value: &Option<Duration>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(duration) => sysora_telemetry::duration::text::serialize(duration, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Duration>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        text.map(|text| sysora_telemetry::duration::parse(&text).map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Computed {
    pub value: f64,
    pub latest: f64,
    pub window: Window,
    pub window_seconds: f64,
}

pub(crate) fn default_ewma_window(half_life: Duration) -> Duration {
    half_life.saturating_mul(EWMA_WINDOW_HALF_LIVES)
}

pub(crate) fn quantile_min_points(quantile: f64) -> usize {
    let tail = quantile.min(1.0 - quantile);
    if tail <= 0.0 {
        return usize::MAX;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let needed = (1.0 / tail - 1e-9).ceil() as usize;
    needed.max(MIN_POINTS)
}

fn windowed(
    series: &Series,
    freshness: Freshness,
    window: Duration,
    min_points: usize,
) -> Result<Window, Skip> {
    let newest = observe_window(series, 1, 1, freshness)?.last().ok_or(Skip::Insufficient)?;
    let segment = series.window_last(series.segment_len());
    let from = newest.at.saturating_sub(window);
    let points: Vec<Point> =
        segment.points().iter().copied().filter(|point| point.at >= from).collect();
    let (Some(first), true) = (points.first(), points.len() >= min_points.max(2)) else {
        return Err(Skip::Insufficient);
    };
    let covered = newest.at.duration_since(first.at);
    #[allow(clippy::cast_precision_loss)]
    let step = covered.div_f64((points.len() - 1) as f64).max(series.period());
    if covered.saturating_add(step.mul_f64(1.5)) < window {
        return Err(Skip::Insufficient);
    }
    Ok(Window::new(points))
}

pub(crate) fn ewma_of(
    series: &Series,
    freshness: Freshness,
    half_life: Duration,
    window: Duration,
) -> Result<Computed, Skip> {
    let points = windowed(series, freshness, window, 2)?;
    let mut ewma = Ewma::new(half_life).map_err(|_| Skip::Unavailable)?;
    for point in points.points() {
        ewma.update(point.at, point.value);
    }
    let value = ewma.value().ok_or(Skip::Insufficient)?;
    let latest = points.last().ok_or(Skip::Insufficient)?.value;
    Ok(Computed { value, latest, window: points, window_seconds: window.as_secs_f64() })
}

pub(crate) fn quantile_of(
    series: &Series,
    freshness: Freshness,
    quantile: f64,
    window: Duration,
) -> Result<Computed, Skip> {
    let points = windowed(series, freshness, window, quantile_min_points(quantile))?;
    let mut values: Vec<f64> = points.values().collect();
    values.sort_by(f64::total_cmp);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rank = (quantile * (values.len() - 1) as f64).floor() as usize;
    let value = *values.get(rank).ok_or(Skip::Insufficient)?;
    let latest = points.last().ok_or(Skip::Insufficient)?.value;
    Ok(Computed { value, latest, window: points, window_seconds: window.as_secs_f64() })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::quantile_min_points;
    use crate::rule::{Rule, RuleProblem};
    use crate::testing::Harness;
    use crate::threshold::{Comparison, Signal, ThresholdObserver, ThresholdRule};
    use crate::{Domain, Observer, Phase, Severity};

    const MINUTE: Duration = Duration::from_secs(60);

    fn rule(signal_keys: &str) -> Result<ThresholdRule, toml::de::Error> {
        toml::from_str(&format!(
            "id = \"custom.mem\"\ndescription = \"Memory is high\"\nmetric = \"mem.used_percent\"\ndomain = \"memory\"\ncomparison = \"above\"\nwarning = 90.0\ncritical = 97.0\n{signal_keys}"
        ))
    }

    fn base() -> ThresholdRule {
        ThresholdRule::new(
            "memory.high_average",
            "Memory usage stays high",
            "mem.used_percent",
            Domain::Memory,
            Comparison::Above,
        )
        .warn(90.0)
        .crit(97.0)
        .sustain(1, 1)
    }

    fn feed(observer: &mut ThresholdObserver, values: &[f64]) -> Vec<(usize, Phase, Severity)> {
        let mut harness = Harness::new();
        let mut seen = Vec::new();
        for (index, value) in values.iter().enumerate() {
            let output = harness.round(observer, &[("mem.used_percent", *value)]);
            for finding in output.findings() {
                seen.push((index, finding.phase, finding.severity));
            }
        }
        seen
    }

    #[test]
    fn an_ewma_rule_stays_insufficient_until_the_window_is_covered() {
        let rule = base().on_ewma(MINUTE, Some(2 * MINUTE));
        let mut observer = ThresholdObserver::new(vec![rule]);
        let mut harness = Harness::new();
        let mut insufficient = 0;
        let mut first_evaluated = None;
        for index in 0..20 {
            let output = harness.round(&mut observer, &[("mem.used_percent", 99.0)]);
            let outcomes = output.outcomes();
            insufficient += outcomes.insufficient;
            if outcomes.evaluated > 0 && first_evaluated.is_none() {
                first_evaluated = Some(index);
            }
            if outcomes.insufficient > 0 {
                assert_eq!(output.findings().len(), 0);
            }
        }
        assert_eq!(insufficient, 11);
        assert_eq!(first_evaluated, Some(11));
    }

    #[test]
    fn an_ewma_finding_says_what_was_computed_over_which_window() {
        let rule = base().on_ewma(MINUTE, Some(2 * MINUTE));
        let mut observer = ThresholdObserver::new(vec![rule]);
        let mut harness = Harness::new();
        let mut findings = Vec::new();
        for _ in 0..14 {
            findings
                .extend(harness.round(&mut observer, &[("mem.used_percent", 99.0)]).into_parts().0);
        }
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.phase, Phase::Raised);
        assert_eq!(finding.severity, Severity::Critical);
        assert_eq!(
            finding.summary,
            "Memory usage stays high: mem.used_percent has a moving average of 99 over 2m (half-life 1m) (above 97)"
        );
        assert!((finding.evidence["value"] - 99.0).abs() < 1e-9);
        assert!((finding.evidence["half_life_seconds"] - 60.0).abs() < 1e-9);
        assert!((finding.evidence["window_seconds"] - 120.0).abs() < 1e-9);
        assert!(finding.evidence["points"] >= 12.0);
        assert_eq!(finding.windows.len(), 1);
    }

    #[test]
    fn an_ewma_ignores_a_single_spike_that_the_latest_signal_would_flag() {
        let ewma = base().on_ewma(MINUTE, Some(2 * MINUTE));
        let mut values = vec![50.0; 30];
        values.push(99.0);
        let mut observer = ThresholdObserver::new(vec![ewma]);
        assert_eq!(feed(&mut observer, &values), Vec::new());
        let mut latest = ThresholdObserver::new(vec![base()]);
        assert_eq!(feed(&mut latest, &values).len(), 1);
    }

    #[test]
    fn an_ewma_follows_a_sustained_rise_and_clears() {
        let rule = base().on_ewma(30 * Duration::from_secs(1), Some(MINUTE));
        let mut values = vec![50.0; 20];
        values.extend(vec![99.0; 20]);
        values.extend(vec![40.0; 30]);
        let mut observer = ThresholdObserver::new(vec![rule]);
        let phases: Vec<Phase> = feed(&mut observer, &values).iter().map(|f| f.1).collect();
        assert_eq!(phases, [Phase::Raised, Phase::Cleared]);
    }

    #[test]
    fn a_quantile_finding_names_the_quantile_and_the_window() {
        let rule = base().on_quantile(0.5, 2 * MINUTE);
        let mut observer = ThresholdObserver::new(vec![rule]);
        let mut harness = Harness::new();
        let mut findings = Vec::new();
        for _ in 0..14 {
            findings
                .extend(harness.round(&mut observer, &[("mem.used_percent", 95.0)]).into_parts().0);
        }
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].summary,
            "Memory usage stays high: mem.used_percent has a quantile of 95 over 2m (quantile 0.5) (above 90)"
        );
        assert!((findings[0].evidence["quantile"] - 0.5).abs() < 1e-12);
        assert!((findings[0].evidence["window_seconds"] - 120.0).abs() < 1e-9);
    }

    #[test]
    fn a_median_does_not_follow_a_short_burst_but_a_high_quantile_does() {
        let median = base().on_quantile(0.5, 2 * MINUTE);
        let top = base().on_quantile(0.8, 2 * MINUTE);
        let mut values = vec![50.0; 12];
        values.extend(vec![99.0; 3]);
        for rule in [median.clone(), top.clone()] {
            let mut observer = ThresholdObserver::new(vec![rule]);
            assert_eq!(feed(&mut observer, &values), Vec::new());
        }
        values.push(99.0);
        let mut observer = ThresholdObserver::new(vec![median]);
        assert_eq!(feed(&mut observer, &values), Vec::new());
        let mut observer = ThresholdObserver::new(vec![top]);
        assert_eq!(feed(&mut observer, &values).len(), 1);
    }

    #[test]
    fn a_high_quantile_needs_enough_points_to_be_more_than_the_maximum() {
        assert_eq!(quantile_min_points(0.5), 3);
        assert_eq!(quantile_min_points(0.9), 10);
        assert_eq!(quantile_min_points(0.99), 100);
        let rule = base().on_quantile(0.99, 2 * MINUTE);
        let mut observer = ThresholdObserver::new(vec![rule]);
        let mut harness = Harness::new();
        for _ in 0..60 {
            let output = harness.round(&mut observer, &[("mem.used_percent", 99.0)]);
            assert_eq!(output.findings().len(), 0);
            assert_eq!(output.outcomes().evaluated, 0);
        }
    }

    #[test]
    fn a_stale_series_is_unavailable_and_never_a_value() {
        let rule = base().on_ewma(MINUTE, Some(2 * MINUTE));
        let mut observer = ThresholdObserver::new(vec![rule]);
        let mut harness = Harness::new();
        for _ in 0..14 {
            harness.round(&mut observer, &[("mem.used_percent", 99.0)]);
        }
        harness.tick();
        harness.tick();
        let output = harness.observe(&mut observer);
        assert_eq!(output.outcomes().unavailable, 1);
        assert_eq!(output.findings().len(), 0);
    }

    #[test]
    fn the_keys_parse_from_toml() {
        let ewma = rule("signal = \"ewma\"\nhalf_life = \"5m\"\nwindow = \"30m\"\n").unwrap();
        assert_eq!(ewma.signal, Signal::Ewma);
        assert_eq!(ewma.half_life, Some(5 * MINUTE));
        assert_eq!(ewma.window, Some(30 * MINUTE));
        assert_eq!(ewma.validate(), Ok(()));
        let quantile = rule("signal = \"quantile\"\nquantile = 0.95\nwindow = \"1h\"\n").unwrap();
        assert_eq!(quantile.quantile, Some(0.95));
        assert_eq!(quantile.validate(), Ok(()));
        let defaulted = rule("signal = \"ewma\"\nhalf_life = \"5m\"\n").unwrap();
        assert_eq!(defaulted.validate(), Ok(()));
    }

    #[test]
    fn a_key_is_required_for_its_signal() {
        let cases = [
            ("signal = \"ewma\"\n", RuleProblem::MissingKey { key: "half_life", signal: "ewma" }),
            (
                "signal = \"quantile\"\nwindow = \"1h\"\n",
                RuleProblem::MissingKey { key: "quantile", signal: "quantile" },
            ),
            (
                "signal = \"quantile\"\nquantile = 0.9\n",
                RuleProblem::MissingKey { key: "window", signal: "quantile" },
            ),
        ];
        for (keys, problem) in cases {
            assert_eq!(rule(keys).unwrap().validate(), Err(problem), "{keys}");
        }
    }

    #[test]
    fn a_key_is_refused_for_the_other_signals_with_the_valid_values() {
        for keys in [
            "half_life = \"5m\"\n",
            "signal = \"delta\"\nhalf_life = \"5m\"\n",
            "signal = \"onset\"\nquantile = 0.9\n",
            "signal = \"quantile\"\nquantile = 0.9\nwindow = \"1h\"\nhalf_life = \"5m\"\n",
            "signal = \"ewma\"\nhalf_life = \"5m\"\nquantile = 0.9\n",
            "window = \"1h\"\n",
        ] {
            let problem = rule(keys).unwrap().validate().unwrap_err();
            let text = problem.to_string();
            assert!(matches!(problem, RuleProblem::ForeignKey { .. }), "{keys}: {text}");
            assert!(text.contains("latest, delta, onset, ewma, quantile"), "{text}");
        }
        let text = rule("half_life = \"5m\"\n").unwrap().validate().unwrap_err().to_string();
        assert_eq!(
            text,
            "the key `half_life` does not apply to signal = \"latest\", it belongs to signal = ewma; the valid signals are latest, delta, onset, ewma, quantile"
        );
    }

    #[test]
    fn values_out_of_range_are_refused() {
        let cases = [
            ("signal = \"quantile\"\nquantile = 1.0\nwindow = \"1h\"\n", RuleProblem::Quantile),
            ("signal = \"quantile\"\nquantile = 0.0\nwindow = \"1h\"\n", RuleProblem::Quantile),
            ("signal = \"quantile\"\nquantile = -0.5\nwindow = \"1h\"\n", RuleProblem::Quantile),
            (
                "signal = \"quantile\"\nquantile = 0.9\nwindow = \"0s\"\n",
                RuleProblem::NotPositive { field: "window" },
            ),
            (
                "signal = \"ewma\"\nhalf_life = \"5m\"\nwindow = \"1m\"\n",
                RuleProblem::Smaller { field: "window", other: "half_life" },
            ),
            ("signal = \"ewma\"\nhalf_life = \"0s\"\n", RuleProblem::HalfLife),
        ];
        for (keys, problem) in cases {
            assert_eq!(rule(keys).unwrap().validate(), Err(problem), "{keys}");
        }
    }

    #[test]
    fn an_unknown_signal_lists_the_valid_ones_and_unknown_keys_stay_refused() {
        let error = rule("signal = \"median\"\n").unwrap_err().to_string();
        assert!(error.contains("`ewma`") && error.contains("`quantile`"), "{error}");
        assert!(rule("half_lives = \"5m\"\n").is_err());
        assert!(rule("signal = \"ewma\"\nhalf_life = 300\n").is_err());
    }

    #[test]
    fn a_rule_without_the_new_keys_serializes_as_before() {
        let text = toml::to_string(&base()).unwrap();
        assert!(
            !text.contains("half_life") && !text.contains("quantile") && !text.contains("window")
        );
        assert!(text.contains("signal = \"latest\""));
        let ewma = toml::to_string(&base().on_ewma(5 * MINUTE, None)).unwrap();
        assert!(ewma.contains("half_life = \"5m\""), "{ewma}");
        let back: ThresholdRule = toml::from_str(&ewma).unwrap();
        assert_eq!(back, base().on_ewma(5 * MINUTE, None));
    }

    #[test]
    fn observers_report_their_name_unchanged() {
        let observer = ThresholdObserver::new(vec![base().on_ewma(MINUTE, None)]);
        assert_eq!(observer.name(), "threshold");
    }
}
