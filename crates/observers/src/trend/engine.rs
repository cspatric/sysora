use sysora_event_engine::Point;
use sysora_telemetry::{Timestamp, count_as_f64};

use super::assurance::{assess, relative_width};
use super::curvature;
use super::damped::{self, Damped, MAX_STEPS};
use super::outcome::{
    Answer, Curvature, Model, NoTrend, NotExhausting, Prediction, Reach, Seasonality, Shortage,
    Slope, Spread, TimeToLimit, Unfitted, Verdict, WindowUsed,
};
use super::reach::{Crossing, LineReach, line_reach, margin, toward_of};
use super::robust::{Line, Thinned, Z_EIGHTY_PERCENT, observation_scale, theil_sen, thin, whole};
use super::seasonal::{self, PERIOD_SECONDS, Profile, Skipped};
use super::segment::{self, Segment, median_step_seconds};
use super::settings::{MIN_POINTS_FLOOR, Method, SeasonalMode, Settings, Target};
use crate::history::History;

const SEASONAL_PASSES: usize = 2;

struct Context<'a> {
    history: &'a History,
    target: &'a Target,
    used: &'a [Point],
    segment: Segment,
    now: Timestamp,
    age: f64,
    horizon: f64,
}

#[derive(Clone, Copy)]
struct Approach {
    level: f64,
    limit: f64,
    toward: f64,
    allowance: f64,
}

struct Core {
    model: Model,
    level: f64,
    slope: Slope,
    residual_scale: f64,
    effective: f64,
    fitted_points: usize,
    misfit: bool,
    at_horizon: Spread,
    verdict: Verdict,
}

pub fn forecast(history: &History, target: &Target, settings: &Settings) -> Answer {
    if history.points.iter().any(|point| !point.value.is_finite()) {
        return Answer::Unfitted(Unfitted::NotFinite);
    }
    let needed_points = settings.min_points.max(MIN_POINTS_FLOOR);
    let segment = segment::last(&history.points, settings.gap_factor);
    let used = &history.points[segment.start..];
    let shortage = Shortage {
        found_points: used.len(),
        found_span_seconds: span_of(used),
        needed_points,
        needed_span_seconds: settings.min_span.as_secs_f64(),
    };
    if used.len() < needed_points || shortage.found_span_seconds < shortage.needed_span_seconds {
        return Answer::Unfitted(unfitted(&segment, history, shortage));
    }
    let Some(last) = used.last().map(|point| point.at) else {
        return Answer::Unfitted(Unfitted::InsufficientHistory { shortage });
    };
    let now = target.now.map_or(last, |now| now.max(last));
    let age = now.seconds_since(last);
    let allowed =
        settings.gap_factor.zip(median_step_seconds(used)).map(|(factor, step)| factor * step);
    if let Some(allowed_seconds) = allowed.filter(|allowed| age > *allowed) {
        return Answer::Unfitted(Unfitted::GapTooLarge {
            at: last,
            gap_seconds: age,
            allowed_seconds,
            shortage,
        });
    }
    let context =
        Context { history, target, used, segment, now, age, horizon: target.horizon.as_secs_f64() };
    match context.run(settings) {
        Some(prediction) => Answer::Fitted(Box::new(prediction)),
        None => Answer::Unfitted(Unfitted::InsufficientHistory { shortage }),
    }
}

fn unfitted(segment: &Segment, history: &History, shortage: Shortage) -> Unfitted {
    match (segment.gap, history.cut) {
        (Some(gap), _) => Unfitted::GapTooLarge {
            at: gap.at,
            gap_seconds: gap.seconds,
            allowed_seconds: gap.allowed_seconds,
            shortage,
        },
        (None, Some(cut)) => Unfitted::SeriesReset { at: cut.at, reason: cut.reason, shortage },
        (None, None) => Unfitted::InsufficientHistory { shortage },
    }
}

fn span_of(points: &[Point]) -> f64 {
    match (points.first(), points.last()) {
        (Some(first), Some(last)) => last.at.seconds_since(first.at),
        _ => 0.0,
    }
}

fn seasonality_of(
    used: &[Point],
    line: &Line,
    settings: &Settings,
) -> (Option<Profile>, Seasonality) {
    if settings.seasonal == SeasonalMode::Off {
        return (None, Seasonality::Off);
    }
    if settings.method == Method::Damped {
        return (None, Seasonality::DampedTrendRequested);
    }
    match seasonal::estimate(used, line) {
        Ok(profile) => (Some(profile), applied(&profile)),
        Err(Skipped::FewerThanTwoPeriods { span_seconds }) => {
            (None, Seasonality::FewerThanTwoPeriods { span_seconds })
        }
        Err(Skipped::SparseBins) => (None, Seasonality::SparseBins),
        Err(Skipped::NoDailyPattern { noise_ratio }) => {
            (None, Seasonality::NoDailyPattern { noise_ratio })
        }
    }
}

fn applied(profile: &Profile) -> Seasonality {
    Seasonality::Applied {
        period_seconds: PERIOD_SECONDS,
        amplitude: profile.amplitude,
        noise_ratio: profile.noise_ratio,
    }
}

struct Deseasonalized {
    profile: Profile,
    points: Vec<Point>,
    thinned: Thinned,
    line: Line,
}

fn deseasonalize(used: &[Point], first: Profile) -> Option<Deseasonalized> {
    let points = first.remove_from(used);
    let thinned = thin(&points);
    let line = theil_sen(&thinned)?;
    let mut best = Deseasonalized { profile: first, points, thinned, line };
    for _ in 1..SEASONAL_PASSES {
        let Ok(profile) = seasonal::estimate(used, &best.line) else { break };
        let points = profile.remove_from(used);
        let thinned = thin(&points);
        let Some(line) = theil_sen(&thinned) else { break };
        best = Deseasonalized { profile, points, thinned, line };
    }
    Some(best)
}

impl Context<'_> {
    fn run(&self, settings: &Settings) -> Option<Prediction> {
        let first_line = theil_sen(&thin(self.used))?;
        let (first_profile, first_note) = seasonality_of(self.used, &first_line, settings);
        let adjusted = first_profile.and_then(|profile| deseasonalize(self.used, profile));
        let plain;
        let (profile, seasonality, fit_points, thinned, line) = if let Some(found) = &adjusted {
            (
                Some(&found.profile),
                applied(&found.profile),
                found.points.as_slice(),
                &found.thinned,
                found.line,
            )
        } else {
            plain = thin(self.used);
            (None, first_note, self.used, &plain, first_line)
        };
        let curvature = curvature::of(thinned);
        let want_damped = match settings.method {
            Method::Damped => true,
            Method::Robust => false,
            Method::Auto => profile.is_none() && curvature == Curvature::Decelerating,
        };
        let damped = if want_damped {
            damped::regrid(fit_points).and_then(|grid| damped::fit(&grid, line.slope))
        } else {
            None
        };
        let core = match damped {
            Some(model) => self.damped_core(&model, thinned, line.effective_points),
            None if settings.method == Method::Damped => return None,
            None => self.line_core(&line, fit_points, profile),
        };
        Some(self.prediction(&core, curvature, seasonality))
    }

    fn prediction(
        &self,
        core: &Core,
        curvature: Curvature,
        seasonality: Seasonality,
    ) -> Prediction {
        let time = match core.verdict {
            Verdict::Exhausting { time, .. } => Some(time),
            Verdict::NotExhausting { time, .. } => time,
            _ => None,
        };
        let assurance = time.map(|time| {
            let width =
                relative_width(time.median_seconds, time.earliest_seconds, time.latest_seconds);
            let span = span_of(self.used);
            let ratio = if span > 0.0 { time.median_seconds / span } else { f64::INFINITY };
            assess(width, core.effective, curvature, core.misfit, ratio)
        });
        Prediction {
            model: core.model,
            window: WindowUsed {
                from: self.used.first().map_or(self.now, |point| point.at),
                to: self.used.last().map_or(self.now, |point| point.at),
                span_seconds: span_of(self.used),
                points: self.used.len(),
                fitted_points: core.fitted_points,
                source: self.history.source,
                resolution_seconds: self.history.resolution_seconds,
                bounded_by: self.history.cut,
                gap: self.segment.gap,
            },
            samples: self.used.len(),
            effective_samples: core.effective,
            level: core.level,
            slope: core.slope,
            residual_scale: core.residual_scale,
            limit: self.target.limit,
            at_horizon: core.at_horizon,
            verdict: core.verdict,
            curvature,
            seasonality,
            assurance,
        }
    }

    fn classify(&self, time: TimeToLimit) -> Verdict {
        if time.median_seconds <= self.horizon {
            Verdict::Exhausting { time, reach: Reach::Within }
        } else if time.earliest_seconds <= self.horizon {
            Verdict::Exhausting { time, reach: Reach::Possible }
        } else {
            Verdict::NotExhausting { why: NotExhausting::BeyondHorizon, time: Some(time) }
        }
    }

    fn line_core(&self, line: &Line, points: &[Point], profile: Option<&Profile>) -> Core {
        let level = line.level_now + line.slope * self.age;
        let observation = observation_scale(points, line);
        let allowance = margin(line, observation);
        let slope = Slope {
            per_second: line.slope,
            low: line.slope_low.min(line.slope_high).min(line.slope),
            high: line.slope_low.max(line.slope_high).max(line.slope),
        };
        let seasonal_at =
            |seconds: f64| profile.map_or(0.0, |profile| profile.offset_at(self.after(seconds)));
        let trend = if separated(&slope) { slope.per_second } else { 0.0 };
        let center = level + trend * self.horizon + seasonal_at(self.horizon);
        let at_horizon = Spread {
            median: center,
            low: (level + slope.low * self.horizon - allowance + seasonal_at(self.horizon))
                .min(center),
            high: (level + slope.high * self.horizon + allowance + seasonal_at(self.horizon))
                .max(center),
        };
        let verdict = match self.target.limit {
            None => Verdict::LimitUnknown,
            Some(limit) => {
                let toward = toward_of(limit - level, self.target.heading);
                let approach = Approach { level, limit, toward, allowance };
                self.line_verdict(line, &slope, approach, profile)
            }
        };
        Core {
            model: Model::TheilSen,
            level,
            slope,
            residual_scale: line.residual_scale,
            effective: line.effective_points,
            fitted_points: line.points,
            misfit: line.misfit(),
            at_horizon,
            verdict,
        }
    }

    fn after(&self, seconds: f64) -> Timestamp {
        let millis = u64::try_from(whole(seconds * 1_000.0)).unwrap_or(u64::MAX);
        Timestamp::from_unix_millis(self.now.as_unix_millis().saturating_add(millis))
    }

    fn line_verdict(
        &self,
        line: &Line,
        slope: &Slope,
        approach: Approach,
        profile: Option<&Profile>,
    ) -> Verdict {
        let gap = approach.limit - approach.level;
        if gap * approach.toward <= 0.0 {
            return Verdict::LimitReached { by: -gap * approach.toward };
        }
        if !separated(slope) {
            let flat = line.residual_scale <= 0.0
                && slope.low == 0.0
                && slope.high == 0.0
                && slope.per_second == 0.0;
            let reason = if flat { NoTrend::Constant } else { NoTrend::SlopeIncludesZero };
            return Verdict::NoTrend { reason };
        }
        let crossing = match line_reach(line, gap, approach.toward, approach.allowance) {
            LineReach::Away | LineReach::Unclear => {
                return Verdict::NotExhausting { why: NotExhausting::MovingAway, time: None };
            }
            LineReach::Toward(crossing) => crossing,
        };
        let refined = match profile {
            Some(profile) => self.seasonal_crossing(&crossing, slope, approach, profile),
            None => crossing,
        };
        self.classify(TimeToLimit {
            median_seconds: refined.median,
            earliest_seconds: refined.earliest,
            latest_seconds: refined.latest,
        })
    }

    fn seasonal_crossing(
        &self,
        plain: &Crossing,
        slope: &Slope,
        approach: Approach,
        profile: &Profile,
    ) -> Crossing {
        let cap = self.horizon + 2.0 * PERIOD_SECONDS;
        let (quick, slow) =
            if approach.toward > 0.0 { (slope.high, slope.low) } else { (slope.low, slope.high) };
        let scan = |pace: f64, limit: f64| {
            seasonal::first_crossing(
                |seconds| approach.level + pace * seconds + profile.offset_at(self.after(seconds)),
                limit,
                approach.toward,
                cap,
            )
        };
        let nearer = approach.limit - approach.toward * approach.allowance;
        let farther = approach.limit + approach.toward * approach.allowance;
        let median = scan(slope.per_second, approach.limit).unwrap_or(plain.median);
        let earliest = scan(quick, nearer).unwrap_or(plain.earliest).min(median);
        let latest = plain
            .latest
            .map(|plain_latest| scan(slow, farther).unwrap_or(plain_latest).max(median));
        Crossing { median, earliest, latest }
    }

    fn damped_core(&self, fitted: &Damped, thinned: &Thinned, effective: f64) -> Core {
        let step = fitted.step_seconds();
        let model = fitted.moved((0.5 * step + self.age) / step);
        let level = model.mean(0.0);
        let steps_to_horizon = self.horizon / step;
        let scan = whole(steps_to_horizon.ceil()).clamp(1, MAX_STEPS);
        let spread = model.spread(scan.max(1)) * Z_EIGHTY_PERCENT;
        let center = model.mean(steps_to_horizon.min(count_as_f64(MAX_STEPS)));
        let at_horizon = Spread { median: center, low: center - spread, high: center + spread };
        let current = model.trend_per_second();
        let later = theil_sen(&thinned.tail(thinned.len() / 2));
        let slope = Slope {
            per_second: current,
            low: later.map_or(current, |line| line.slope_low.min(line.slope_high)).min(current),
            high: later.map_or(current, |line| line.slope_low.max(line.slope_high)).max(current),
        };
        let verdict = match self.target.limit {
            None => Verdict::LimitUnknown,
            Some(limit) => self.damped_verdict(&model, level, limit, scan),
        };
        Core {
            model: Model::DampedTrend,
            level,
            slope,
            residual_scale: model.sigma(),
            effective,
            fitted_points: thinned.len(),
            misfit: false,
            at_horizon,
            verdict,
        }
    }

    fn damped_verdict(&self, model: &Damped, level: f64, limit: f64, scan: usize) -> Verdict {
        let gap = limit - level;
        let toward = toward_of(gap, self.target.heading);
        if gap * toward <= 0.0 {
            return Verdict::LimitReached { by: -gap * toward };
        }
        let step = model.step_seconds();
        let reach = model.reach(limit, toward, scan);
        let Some(median_steps) = reach.median else {
            let why = if model.trend_per_second() * toward > 0.0 {
                NotExhausting::Saturating { asymptote: model.asymptote() }
            } else {
                NotExhausting::MovingAway
            };
            return Verdict::NotExhausting { why, time: None };
        };
        let median_seconds = median_steps * step;
        let time = TimeToLimit {
            median_seconds,
            earliest_seconds: reach
                .earliest
                .map_or(count_as_f64(scan) * step, |steps| steps * step)
                .min(median_seconds),
            latest_seconds: reach.latest.map(|steps| (steps * step).max(median_seconds)),
        };
        self.classify(time)
    }
}

fn separated(slope: &Slope) -> bool {
    (slope.low > 0.0 && slope.high > 0.0) || (slope.low < 0.0 && slope.high < 0.0)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::time::Duration;

    use sysora_event_engine::{
        Interruption, Point, SeriesStore, StoreLimits, TierConfig, TierSpec, Window,
    };
    use sysora_telemetry::{GapReason, Metric, Sample, SeriesKey, Timestamp, Unit};

    use super::forecast;
    use crate::exhaustion::{Estimator, Projection, Requirements, project};
    use crate::history::{History, HistoryMode, Source, select};
    use crate::testing::Draws;
    use crate::trend::outcome::{
        Answer, Confidence, Curvature, Downgrade, Model, NoTrend, NotExhausting, Prediction, Reach,
        Seasonality, Unfitted, Verdict,
    };
    use crate::trend::settings::{Heading, MAX_HORIZON, Method, SeasonalMode, Settings, Target};

    const BASE_MILLIS: u64 = 1_700_000_040_000;
    const HOUR: u64 = 3_600;
    const DAY: u64 = 86_400;

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(BASE_MILLIS + seconds * 1_000)
    }

    fn seconds_f64(seconds: u64) -> f64 {
        f64::from(u32::try_from(seconds).unwrap())
    }

    fn series_from(
        start: u64,
        count: u64,
        step: u64,
        mut value: impl FnMut(f64) -> f64,
    ) -> Vec<Point> {
        (0..count)
            .map(|index| {
                let seconds = start + index * step;
                Point { at: at(seconds), value: value(seconds_f64(seconds)) }
            })
            .collect()
    }

    fn series(count: u64, step: u64, value: impl FnMut(f64) -> f64) -> Vec<Point> {
        series_from(0, count, step, value)
    }

    fn noisy(seed: u64, sigma: f64, base: impl Fn(f64) -> f64) -> impl FnMut(f64) -> f64 {
        let mut draws = Draws::new(seed);
        move |seconds| base(seconds) + sigma * draws.gauss()
    }

    fn falling_to_zero(horizon_hours: u64) -> Target {
        Target::new(Some(0.0), Duration::from_secs(horizon_hours * HOUR))
            .heading(Some(Heading::Falling))
    }

    fn rising_to(limit: f64, horizon_hours: u64) -> Target {
        Target::new(Some(limit), Duration::from_secs(horizon_hours * HOUR))
            .heading(Some(Heading::Rising))
    }

    fn run(points: Vec<Point>, target: &Target) -> Answer {
        forecast(&History::raw(points), target, &Settings::default())
    }

    fn fitted(answer: &Answer) -> &Prediction {
        answer.prediction().unwrap_or_else(|| panic!("expected a fitted answer, got {answer:?}"))
    }

    fn time_of(prediction: &Prediction) -> (f64, f64, Option<f64>) {
        match prediction.verdict {
            Verdict::Exhausting { time, .. } => {
                (time.median_seconds, time.earliest_seconds, time.latest_seconds)
            }
            other => panic!("expected a forecast, got {other:?}"),
        }
    }

    #[test]
    fn a_clean_fill_gives_the_time_to_the_limit_as_a_range_around_the_truth() {
        let points = series(360, 60, noisy(1, 400.0, |seconds| 1_000_000.0 - 20.0 * seconds));
        let answer = run(points, &falling_to_zero(48));
        let prediction = fitted(&answer);
        let truth = 50_000.0 - 359.0 * 60.0;
        let (median, earliest, latest) = time_of(prediction);
        assert!((median - truth).abs() / truth < 0.02, "median {median} against truth {truth}");
        assert!(earliest <= median && median <= latest.unwrap());
        assert!(earliest <= truth && truth <= latest.unwrap(), "{earliest} {truth} {latest:?}");
        assert!(matches!(prediction.verdict, Verdict::Exhausting { reach: Reach::Within, .. }));
        assert_eq!(prediction.model, Model::TheilSen);
        assert_eq!(prediction.samples, 360);
        assert_eq!(prediction.window.source, Source::Raw);
        assert!((prediction.slope.per_second + 20.0).abs() < 0.1);
        assert!(prediction.slope.low <= prediction.slope.per_second);
        assert!(prediction.slope.per_second <= prediction.slope.high);
        assert_eq!(prediction.assurance.as_ref().unwrap().confidence, Confidence::High);
        assert!(answer.exhausts_within_horizon());
    }

    #[test]
    fn a_time_more_than_three_windows_ahead_is_never_high_confidence() {
        let points = series(360, 60, noisy(1, 400.0, |seconds| 1_000_000.0 - 10.0 * seconds));
        let answer = run(points, &falling_to_zero(48));
        let assurance = fitted(&answer).assurance.as_ref().unwrap();
        assert_eq!(assurance.confidence, Confidence::Medium);
        assert_eq!(assurance.downgrades, [Downgrade::FarExtrapolation]);
    }

    #[test]
    fn the_interval_widens_and_the_confidence_drops_when_the_series_is_noisier() {
        let calm = run(
            series(360, 60, noisy(2, 200.0, |seconds| 1_000_000.0 - 20.0 * seconds)),
            &falling_to_zero(48),
        );
        let rough = run(
            series(360, 60, noisy(2, 400_000.0, |seconds| 1_000_000.0 - 20.0 * seconds)),
            &falling_to_zero(48),
        );
        let width = |answer: &Answer| {
            let (median, earliest, latest) = time_of(fitted(answer));
            (latest.unwrap() - earliest) / median
        };
        assert!(width(&rough) > 3.0 * width(&calm), "{} {}", width(&rough), width(&calm));
        let grade = |answer: &Answer| fitted(answer).assurance.as_ref().unwrap().confidence;
        assert_eq!(grade(&calm), Confidence::High);
        assert_ne!(grade(&rough), Confidence::High);
    }

    #[test]
    fn a_forecast_counts_the_time_since_the_last_sample() {
        let points = series(360, 60, |seconds| 1_000_000.0 - 10.0 * seconds);
        let last = 359 * 60;
        let now = run(points.clone(), &falling_to_zero(48));
        let later = run(points, &falling_to_zero(48).at(at(last + 300)));
        let difference = time_of(fitted(&now)).0 - time_of(fitted(&later)).0;
        assert!((difference - 300.0).abs() < 1.0, "{difference}");
    }

    #[test]
    fn a_newest_sample_that_is_too_old_for_now_is_a_gap_too_large() {
        let points = series(360, 60, |seconds| 1_000_000.0 - 10.0 * seconds);
        let last = 359 * 60;
        let answer = run(points.clone(), &falling_to_zero(48).at(at(last + 3_600)));
        let Answer::Unfitted(Unfitted::GapTooLarge {
            at: when, gap_seconds, allowed_seconds, ..
        }) = answer
        else {
            panic!("{answer:?}");
        };
        assert_eq!(when, at(last));
        assert!((gap_seconds - 3_600.0).abs() < 1e-9);
        assert!((allowed_seconds - 360.0).abs() < 1e-9);
        let unchecked = forecast(
            &History::raw(points),
            &falling_to_zero(48).at(at(last + 3_600)),
            &Settings::default().gap_factor(None),
        );
        assert!(unchecked.prediction().is_some());
    }

    #[test]
    fn a_limit_beyond_the_horizon_is_not_exhausting_within_it_but_keeps_its_time() {
        let points = series(360, 60, noisy(3, 5.0, |seconds| 1_000_000.0 - 1.0 * seconds));
        let answer = run(points, &falling_to_zero(24));
        let prediction = fitted(&answer);
        let Verdict::NotExhausting { why, time } = prediction.verdict else {
            panic!("{:?}", prediction.verdict);
        };
        assert_eq!(why, NotExhausting::BeyondHorizon);
        let time = time.unwrap();
        assert!(time.median_seconds > 24.0 * 3_600.0);
        assert_eq!(answer.state(), "not_exhausting_within_horizon");
        assert!(!answer.exhausts_within_horizon());
    }

    #[test]
    fn a_series_moving_away_from_the_limit_is_not_exhausting() {
        let points = series(360, 60, noisy(4, 50.0, |seconds| 500_000.0 + 10.0 * seconds));
        let answer = run(points, &falling_to_zero(48));
        let prediction = fitted(&answer);
        assert!(matches!(
            prediction.verdict,
            Verdict::NotExhausting { why: NotExhausting::MovingAway, time: None }
        ));
        assert_eq!(answer.state(), "not_exhausting_within_horizon");
    }

    #[test]
    fn a_saturating_series_is_forecast_with_the_damped_trend_and_names_its_ceiling() {
        let points =
            series(720, 60, noisy(5, 0.05, |seconds| 90.0 * (1.0 - (-seconds / 7_200.0).exp())));
        let answer = run(points.clone(), &rising_to(100.0, 24));
        let prediction = fitted(&answer);
        assert_eq!(prediction.model, Model::DampedTrend);
        assert_eq!(prediction.curvature, Curvature::Decelerating);
        let Verdict::NotExhausting { why: NotExhausting::Saturating { asymptote }, .. } =
            prediction.verdict
        else {
            panic!("{:?}", prediction.verdict);
        };
        assert!((asymptote - 90.0).abs() < 4.5, "asymptote {asymptote}");
        let forced = forecast(
            &History::raw(points),
            &rising_to(100.0, 24),
            &Settings::default().method(Method::Robust),
        );
        assert_eq!(fitted(&forced).model, Model::TheilSen);
    }

    #[test]
    fn a_damped_trend_can_be_asked_for_and_says_so() {
        let points = series(720, 60, noisy(6, 0.05, |seconds| 2.0 + 0.001 * seconds));
        let answer = forecast(
            &History::raw(points),
            &rising_to(100.0, 24),
            &Settings::default().method(Method::Damped),
        );
        let prediction = fitted(&answer);
        assert_eq!(prediction.model, Model::DampedTrend);
        assert_eq!(prediction.seasonality, Seasonality::DampedTrendRequested);
    }

    #[test]
    fn an_accelerating_series_loses_confidence_and_says_why() {
        let points = series(360, 60, noisy(7, 0.2, |seconds| 10.0 + (seconds / 5_000.0).exp()));
        let answer = run(points, &rising_to(150.0, 24));
        let prediction = fitted(&answer);
        assert_eq!(prediction.curvature, Curvature::Accelerating);
        let assurance = prediction.assurance.as_ref().unwrap();
        assert!(assurance.downgrades.contains(&Downgrade::Accelerating));
        assert_ne!(assurance.confidence, Confidence::High);
    }

    #[test]
    fn too_few_points_are_insufficient_history_with_the_minimum_and_what_was_found() {
        let points = series(12, 60, |seconds| 1_000_000.0 - 10.0 * seconds);
        let answer = run(points, &falling_to_zero(48));
        let Answer::Unfitted(Unfitted::InsufficientHistory { shortage }) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(shortage.found_points, 12);
        assert_eq!(shortage.needed_points, 30);
        assert_eq!(answer.state(), "insufficient_history");
    }

    #[test]
    fn enough_points_over_too_short_a_span_are_insufficient_history() {
        let points = series(60, 10, |seconds| 1_000_000.0 - 10.0 * seconds);
        let answer = run(points, &falling_to_zero(48));
        let Answer::Unfitted(Unfitted::InsufficientHistory { shortage }) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(shortage.found_points, 60);
        assert!((shortage.found_span_seconds - 590.0).abs() < 1e-9);
        assert!((shortage.needed_span_seconds - 1_800.0).abs() < 1e-9);
    }

    #[test]
    fn the_point_minimum_never_drops_below_five() {
        let points = series(4, 600, |seconds| 1_000_000.0 - 10.0 * seconds);
        let settings = Settings::default().needing(1, Duration::ZERO);
        let answer = forecast(&History::raw(points), &falling_to_zero(48), &settings);
        let Answer::Unfitted(Unfitted::InsufficientHistory { shortage }) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(shortage.needed_points, 5);
    }

    #[test]
    fn a_constant_series_has_no_trend() {
        let points = series(360, 60, |_| 4_200_000.0);
        let answer = run(points, &falling_to_zero(48));
        let prediction = fitted(&answer);
        assert_eq!(prediction.verdict, Verdict::NoTrend { reason: NoTrend::Constant });
        assert!(prediction.assurance.is_none());
        assert_eq!(answer.state(), "no_trend");
    }

    #[test]
    fn noise_around_a_level_has_no_trend_because_the_slope_range_includes_zero() {
        let points = series(360, 60, noisy(8, 3_000.0, |_| 4_200_000.0));
        let answer = run(points, &falling_to_zero(48));
        assert_eq!(
            fitted(&answer).verdict,
            Verdict::NoTrend { reason: NoTrend::SlopeIncludesZero },
            "{answer:?}"
        );
    }

    #[test]
    fn without_a_trend_the_value_at_the_horizon_is_the_level_and_not_a_slope_that_includes_zero() {
        let points = series(360, 60, noisy(8, 3_000.0, |_| 4_200_000.0));
        let answer = run(points, &falling_to_zero(48));
        let prediction = fitted(&answer);
        assert_eq!(prediction.verdict, Verdict::NoTrend { reason: NoTrend::SlopeIncludesZero });
        assert!((prediction.at_horizon.median - prediction.level).abs() < 1e-6);
        assert!(prediction.at_horizon.low < prediction.level);
        assert!(prediction.at_horizon.high > prediction.level);
        assert_ne!(prediction.slope.per_second.to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn a_reset_that_leaves_too_little_history_is_a_series_reset() {
        let points = series(20, 60, |seconds| 100.0 + seconds);
        let cut = Interruption { at: at(0), reason: GapReason::CounterReset };
        let history = History { cut: Some(cut), ..History::raw(points) };
        let answer = forecast(&history, &rising_to(1_000.0, 24), &Settings::default());
        let Answer::Unfitted(Unfitted::SeriesReset { at: when, reason, shortage }) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!((when, reason), (at(0), GapReason::CounterReset));
        assert_eq!(shortage.found_points, 20);
        assert_eq!(answer.state(), "series_reset");
    }

    #[test]
    fn a_reset_with_enough_history_after_it_forecasts_from_the_points_after_it() {
        let points = series(120, 60, noisy(9, 0.5, |seconds| 100.0 + 0.01 * seconds));
        let cut = Interruption { at: at(0), reason: GapReason::CounterReset };
        let history = History { cut: Some(cut), ..History::raw(points) };
        let answer = forecast(&history, &rising_to(1_000.0, 48), &Settings::default());
        let prediction = fitted(&answer);
        assert_eq!(prediction.window.bounded_by, Some(cut));
    }

    #[test]
    fn a_gap_that_leaves_too_little_history_after_it_is_a_gap_too_large() {
        let mut points = series(100, 60, |seconds| 100.0 + 0.01 * seconds);
        points.extend(series_from(100 * 60 + 6 * HOUR, 12, 60, |seconds| 100.0 + 0.01 * seconds));
        let answer = run(points, &rising_to(1_000.0, 48));
        let Answer::Unfitted(Unfitted::GapTooLarge {
            gap_seconds, allowed_seconds, shortage, ..
        }) = answer
        else {
            panic!("{answer:?}");
        };
        assert!(gap_seconds > allowed_seconds);
        assert_eq!(shortage.found_points, 12);
        assert_eq!(answer.state(), "gap_too_large");
    }

    #[test]
    fn a_gap_with_enough_history_after_it_forecasts_from_the_points_after_the_gap() {
        let mut points = series(100, 60, |seconds| 5_000.0 - 9.0 * seconds);
        let resume = 100 * 60 + 6 * HOUR;
        let after = noisy(10, 3.0, move |seconds| 20_000.0 - (seconds - seconds_f64(resume)));
        points.extend(series_from(resume, 120, 60, after));
        let answer = run(points, &falling_to_zero(48));
        let prediction = fitted(&answer);
        let gap = prediction.window.gap.unwrap();
        assert_eq!(gap.set_aside_points, 100);
        assert!(gap.seconds > gap.allowed_seconds);
        assert_eq!(prediction.samples, 120);
        let (median, _, _) = time_of(prediction);
        let truth = 20_000.0 - 119.0 * 60.0;
        assert!((median - truth).abs() / truth < 0.03, "{median} against {truth}");
    }

    #[test]
    fn without_a_limit_the_trend_is_reported_and_no_time_is_given() {
        let points = series(360, 60, noisy(11, 400.0, |seconds| 1_000_000.0 - 10.0 * seconds));
        let answer = run(points, &Target::new(None, Duration::from_secs(24 * HOUR)));
        let prediction = fitted(&answer);
        assert_eq!(prediction.verdict, Verdict::LimitUnknown);
        assert!(prediction.slope.per_second < -9.9);
        assert!(prediction.assurance.is_none());
        assert_eq!(answer.state(), "limit_unknown");
    }

    #[test]
    fn a_limit_that_is_already_crossed_is_reported_as_reached() {
        let points = series(360, 60, noisy(12, 0.1, |seconds| 96.0 + 0.0005 * seconds));
        let answer = run(points, &rising_to(95.0, 24));
        let Verdict::LimitReached { by } = fitted(&answer).verdict else {
            panic!("{answer:?}");
        };
        assert!((by - (96.0 + 0.0005 * 21_540.0 - 95.0)).abs() < 0.5, "{by}");
        assert_eq!(answer.state(), "limit_reached");
        assert!(!answer.exhausts_within_horizon());
    }

    #[test]
    fn a_non_finite_value_is_refused_instead_of_fitted() {
        let mut points = series(120, 60, |seconds| 100.0 + seconds);
        points[40].value = f64::NAN;
        let answer = run(points, &rising_to(1_000.0, 24));
        assert_eq!(answer, Answer::Unfitted(Unfitted::NotFinite));
        assert_eq!(answer.state(), "not_finite");
    }

    #[test]
    fn without_a_heading_the_limit_is_approached_from_the_side_the_series_is_on() {
        let falling = series(360, 60, noisy(13, 400.0, |seconds| 1_000_000.0 - 10.0 * seconds));
        let from_above = Target::new(Some(0.0), Duration::from_secs(48 * HOUR));
        assert!(run(falling, &from_above).exhausts_within_horizon());
        let rising = series(360, 60, noisy(14, 0.05, |seconds| 10.0 + 0.001 * seconds));
        let from_below = Target::new(Some(100.0), Duration::from_secs(48 * HOUR));
        assert!(run(rising, &from_below).exhausts_within_horizon());
    }

    fn swinging(count: u64) -> Vec<Point> {
        series(count, 600, |seconds| {
            100_000.0 - 0.1 * seconds + 6_000.0 * (seconds / 86_400.0 * std::f64::consts::TAU).sin()
        })
    }

    #[test]
    fn a_daily_profile_with_two_full_days_moves_the_time_to_the_limit_toward_the_truth() {
        let points = swinging(432);
        let last = 431 * 600;
        let value = |seconds: u64| {
            let t = seconds_f64(seconds);
            100_000.0 - 0.1 * t + 6_000.0 * (t / 86_400.0 * std::f64::consts::TAU).sin()
        };
        let crossing =
            (last..3_000_000).step_by(10).find(|seconds| value(*seconds) <= 0.0).unwrap();
        let truth = seconds_f64(crossing - last);
        let target = falling_to_zero(24 * 30);
        let with = run(points.clone(), &target);
        let without = forecast(
            &History::raw(points),
            &target,
            &Settings::default().seasonal(SeasonalMode::Off),
        );
        assert!(matches!(fitted(&with).seasonality, Seasonality::Applied { .. }));
        assert_eq!(fitted(&without).seasonality, Seasonality::Off);
        let error = |answer: &Answer| (time_of(fitted(answer)).0 - truth).abs();
        assert!(error(&without) > 0.02 * truth, "{} {truth}", error(&without));
        assert!(error(&with) < 0.01 * truth, "{} {truth}", error(&with));
        assert!(error(&with) * 3.0 < error(&without), "{} {}", error(&with), error(&without));
    }

    #[test]
    fn a_daily_profile_is_not_applied_with_less_than_two_full_days() {
        let answer = run(swinging(273), &falling_to_zero(24 * 30));
        let Seasonality::FewerThanTwoPeriods { span_seconds } = fitted(&answer).seasonality else {
            panic!("{:?}", fitted(&answer).seasonality);
        };
        assert!(span_seconds < 2.0 * 86_400.0);
    }

    const FILL: Metric = Metric::gauge("fs.avail_bytes", Unit::Bytes);

    fn tiered_store() -> SeriesStore {
        let limits =
            StoreLimits { capacity_per_series: NonZeroUsize::new(360).unwrap(), max_series: 4 };
        let config = TierConfig {
            specs: vec![
                TierSpec { width_seconds: 60, capacity: 1_440 },
                TierSpec { width_seconds: 600, capacity: 1_008 },
            ],
            metrics: ["fs.avail_bytes".to_owned()].into_iter().collect(),
            max_series: 4,
        };
        SeriesStore::new(limits).with_tiers(config).unwrap()
    }

    struct Case {
        step: u64,
        total: u64,
        lookback: u64,
        resolution: u32,
        capacity: usize,
        start: f64,
        horizon_hours: u64,
    }

    fn agreement(case: &Case) {
        let samples = series(
            case.total / case.step,
            case.step,
            noisy(15, 2_000_000.0, |seconds| case.start - 20_000.0 * seconds),
        );
        let mut store = tiered_store();
        for point in &samples {
            store.ingest(&[Sample::new(&FILL, point.value, point.at)]);
        }
        let last = samples.last().unwrap().at;
        let key = SeriesKey::bare("fs.avail_bytes".to_owned());
        let lookback = Duration::from_secs(case.lookback);
        let tier = select(&store, &key, last, lookback, HistoryMode::Tiered).unwrap();
        assert_eq!(tier.source, Source::Tier);
        assert_eq!(tier.resolution_seconds, case.resolution);
        assert!(tier.points.len() <= case.capacity + 1, "{} points", tier.points.len());
        let raw: Vec<Point> = samples
            .iter()
            .copied()
            .filter(|point| last.seconds_since(point.at) <= seconds_f64(case.lookback))
            .collect();
        let target = falling_to_zero(case.horizon_hours);
        let from_tier = forecast(&tier, &target, &Settings::default());
        let from_raw = run(raw, &target);
        let (tier_median, tier_earliest, tier_latest) = time_of(fitted(&from_tier));
        let (raw_median, raw_earliest, raw_latest) = time_of(fitted(&from_raw));
        let difference = (tier_median - raw_median).abs() / raw_median;
        assert!(difference < 0.005, "tier {tier_median} raw {raw_median}");
        assert!(tier_earliest <= raw_latest.unwrap() && raw_earliest <= tier_latest.unwrap());
        assert_eq!(fitted(&from_tier).window.source, Source::Tier);
        assert_eq!(fitted(&from_tier).window.resolution_seconds, case.resolution);
    }

    #[test]
    fn a_day_read_from_the_minute_tier_agrees_with_the_raw_forecast_within_half_a_percent() {
        agreement(&Case {
            step: 10,
            total: 30 * HOUR,
            lookback: DAY,
            resolution: 60,
            capacity: 1_440,
            start: 5.0e9,
            horizon_hours: 72,
        });
    }

    #[test]
    fn a_week_read_from_the_ten_minute_tier_agrees_with_the_raw_forecast_within_half_a_percent() {
        agreement(&Case {
            step: 30,
            total: 8 * DAY,
            lookback: 7 * DAY,
            resolution: 600,
            capacity: 1_008,
            start: 5.0e10,
            horizon_hours: 24 * 30,
        });
    }

    fn forecast_time(answer: &Answer) -> Option<(f64, f64, Option<f64>)> {
        match fitted(answer).verdict {
            Verdict::Exhausting { time, .. } => {
                Some((time.median_seconds, time.earliest_seconds, time.latest_seconds))
            }
            Verdict::NotExhausting { time, .. } => {
                time.map(|time| (time.median_seconds, time.earliest_seconds, time.latest_seconds))
            }
            _ => None,
        }
    }

    #[test]
    fn the_detector_projection_and_the_forecast_share_one_core() {
        let settings = Settings::default()
            .method(Method::Robust)
            .seasonal(SeasonalMode::Off)
            .gap_factor(None)
            .needing(5, Duration::ZERO);
        let requirements =
            Requirements { min_points: 5, min_span: Duration::ZERO, min_r_squared: 0.0 };
        let mut draws = Draws::new(2024);
        let mut compared = 0;
        for case in 0..300_u64 {
            let count = 40 + draws.below(260);
            let step = 10 + draws.below(110);
            let rate = 0.001 + 0.1 * draws.unit();
            let sigma = 40.0 * draws.unit();
            let (start, limit, rate) =
                if draws.below(2) == 0 { (5_000.0, 0.0, -rate) } else { (100.0, 10_000.0, rate) };
            let points =
                series(count, step, noisy(case, sigma, move |seconds| start + rate * seconds));
            let projection =
                project(&Window::new(points.clone()), limit, Estimator::Robust, &requirements);
            let target = Target::new(Some(limit), MAX_HORIZON);
            let answer = forecast(&History::raw(points), &target, &settings);
            let detector = match &projection {
                Projection::Approaching(estimate) => Some(estimate),
                _ => None,
            };
            let core = forecast_time(&answer);
            assert_eq!(detector.is_some(), core.is_some(), "case {case}: {projection:?}");
            let (Some(estimate), Some((median, earliest, latest))) = (detector, core) else {
                continue;
            };
            let close = |left: f64, right: f64| (left - right).abs() <= 1e-9 * left.abs().max(1.0);
            assert!(close(estimate.seconds, median), "case {case}");
            let interval = estimate.interval.unwrap();
            assert!(close(interval.earliest_seconds, earliest), "case {case}");
            assert_eq!(Some(true), latest.map(|latest| close(interval.latest_seconds, latest)));
            compared += 1;
        }
        assert!(compared > 100, "only {compared} of 300 series reached a limit");
    }
}
