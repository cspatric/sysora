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
use super::segment::{self, Segment};
use super::settings::{MIN_POINTS_FLOOR, Method, SeasonalMode, Settings, Target};
use crate::history::History;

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
    let context = Context {
        history,
        target,
        used,
        segment,
        now,
        age: now.seconds_since(last),
        horizon: target.horizon.as_secs_f64(),
    };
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
        Ok(profile) => {
            let note = Seasonality::Applied {
                period_seconds: PERIOD_SECONDS,
                amplitude: profile.amplitude,
                noise_ratio: profile.noise_ratio,
            };
            (Some(profile), note)
        }
        Err(Skipped::FewerThanTwoPeriods { span_seconds }) => {
            (None, Seasonality::FewerThanTwoPeriods { span_seconds })
        }
        Err(Skipped::SparseBins) => (None, Seasonality::SparseBins),
        Err(Skipped::NoDailyPattern { noise_ratio }) => {
            (None, Seasonality::NoDailyPattern { noise_ratio })
        }
    }
}

impl Context<'_> {
    fn run(&self, settings: &Settings) -> Option<Prediction> {
        let first_line = theil_sen(&thin(self.used))?;
        let (profile, seasonality) = seasonality_of(self.used, &first_line, settings);
        let adjusted: Vec<Point>;
        let (fit_points, thinned, line): (&[Point], Thinned, Line) = match &profile {
            Some(profile) => {
                adjusted = profile.remove_from(self.used);
                let thinned = thin(&adjusted);
                let line = theil_sen(&thinned)?;
                (&adjusted, thinned, line)
            }
            None => (self.used, thin(self.used), first_line),
        };
        let curvature = curvature::of(&thinned);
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
            Some(model) => self.damped_core(&model, &thinned, line.effective_points),
            None if settings.method == Method::Damped => return None,
            None => self.line_core(&line, fit_points, profile.as_ref()),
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
            assess(width, core.effective, curvature, core.misfit)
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
        let center = level + slope.per_second * self.horizon + seasonal_at(self.horizon);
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
        let separated =
            (slope.low > 0.0 && slope.high > 0.0) || (slope.low < 0.0 && slope.high < 0.0);
        if !separated {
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
