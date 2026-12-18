#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::collections::BTreeMap;
use std::fmt::Write;
use std::time::Duration;

use sysora_event_engine::{Point, Window};
use sysora_observers::{
    Calibration, Episodes, Estimate, Estimator, Hysteresis, Interval, Phase, Projection,
    Requirements, Severity, Shortfall, project,
};
use sysora_telemetry::{SeriesKey, Timestamp, count_as_f64, lossy_f64};

const BASE_MILLIS: u64 = 1_700_000_000_000;
const STEP_SECONDS: usize = 10;
const SAMPLES_PER_MINUTE: usize = 6;
const SAMPLES_PER_HOUR: usize = 360;
const HOUR: f64 = 3_600.0;
const LEADS_HOURS: [usize; 3] = [1, 6, 24];
const NOISE: f64 = 0.002;
const WARNING_SECONDS: f64 = 24.0 * HOUR;
const CRITICAL_SECONDS: f64 = 4.0 * HOUR;
const COVERAGE_LOW: f64 = 0.75;
const COVERAGE_HIGH: f64 = 0.85;
const ERROR_GAIN: f64 = 0.75;
const EQUAL_ERROR_SLACK: f64 = 1.05;
const ALARM_CUT: f64 = 0.5;
const SUSTAIN: u32 = 2;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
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

    fn unit(&mut self) -> f64 {
        lossy_f64(self.word() >> 11) / lossy_f64(1 << 53)
    }

    fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }

    fn gauss(&mut self) -> f64 {
        (0..12).map(|_| self.unit()).sum::<f64>() - 6.0
    }
}

struct Noise {
    sigma: f64,
    level: f64,
}

impl Noise {
    fn new(sigma: f64) -> Self {
        Self { sigma, level: 0.0 }
    }

    fn advance(&mut self, rng: &mut Rng) -> f64 {
        self.level = 0.9 * self.level + self.sigma * 0.436 * rng.gauss();
        self.level
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Family {
    Linear,
    Bursty,
    Sawtooth,
    Steps,
}

impl Family {
    const ALL: [Self; 4] = [Self::Linear, Self::Bursty, Self::Sawtooth, Self::Steps];

    const fn name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Bursty => "bursty",
            Self::Sawtooth => "sawtooth",
            Self::Steps => "steps",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Calm {
    Flat,
    Diurnal,
    Rotation,
    Plateau,
    Walk,
}

impl Calm {
    const ALL: [Self; 5] = [Self::Flat, Self::Diurnal, Self::Rotation, Self::Plateau, Self::Walk];

    const fn name(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Diurnal => "diurnal",
            Self::Rotation => "rotation",
            Self::Plateau => "plateau",
            Self::Walk => "walk",
        }
    }
}

struct History {
    raw: Vec<f64>,
    tier: Vec<f64>,
}

impl History {
    fn new(raw: Vec<f64>) -> Self {
        let tier = raw
            .as_chunks::<SAMPLES_PER_MINUTE>()
            .0
            .iter()
            .map(|chunk| chunk.iter().sum::<f64>() / count_as_f64(SAMPLES_PER_MINUTE))
            .collect();
        Self { raw, tier }
    }
}

struct Exhausting {
    family: Family,
    history: History,
    exhausted_at: usize,
}

fn stamp(millis: usize) -> Timestamp {
    Timestamp::from_unix_millis(BASE_MILLIS + u64::try_from(millis).unwrap())
}

fn at(sample: usize) -> Timestamp {
    stamp(sample * STEP_SECONDS * 1_000)
}

fn seconds_of(sample: usize) -> f64 {
    count_as_f64(sample * STEP_SECONDS)
}

fn exhausting(family: Family, seed: u64, sigma: f64) -> Exhausting {
    let mut rng = Rng::new(seed.wrapping_add(family as u64 * 7_919));
    let start = rng.between(0.1, 0.5);
    let nominal = rng.between(40.0, 60.0) * HOUR;
    let period = rng.between(3.0, 8.0) * HOUR;
    let amplitude = rng.between(0.03, 0.08);
    let step_period = rng.between(1.5, 3.0) * HOUR;
    let used = |seconds: f64| match family {
        Family::Linear | Family::Bursty => start + (1.0 - start) * seconds / nominal,
        Family::Sawtooth => {
            start
                + (1.0 - start - amplitude) * seconds / nominal
                + amplitude * (seconds / period).fract()
        }
        Family::Steps => {
            start + (1.0 - start) * step_period / nominal * (seconds / step_period).floor()
        }
    };
    let mut exhausted_at = 0;
    while used(seconds_of(exhausted_at)) < 1.0 && exhausted_at < 200 * SAMPLES_PER_HOUR {
        exhausted_at += 1;
    }
    let mut noise = Noise::new(sigma);
    let mut burst_left = 0_usize;
    let mut burst_size = 0.0;
    let raw = (0..=exhausted_at)
        .map(|sample| {
            let mut extra = 0.0;
            if family == Family::Bursty {
                if burst_left == 0 && rng.unit() < 1.0 / count_as_f64(SAMPLES_PER_HOUR) {
                    burst_left = rng.between(12.0, 90.0) as usize;
                    burst_size = rng.between(0.02, 0.08);
                }
                if burst_left > 0 {
                    burst_left -= 1;
                    extra = burst_size;
                }
            }
            (1.0 - used(seconds_of(sample)) - extra - noise.advance(&mut rng)).clamp(0.0, 1.0)
        })
        .collect();
    Exhausting { family, history: History::new(raw), exhausted_at }
}

fn calm(kind: Calm, seed: u64, days: usize, sigma: f64) -> History {
    let mut rng = Rng::new(seed.wrapping_add(kind as u64 * 104_729));
    let samples = days * 24 * SAMPLES_PER_HOUR;
    let level = rng.between(0.3, 0.6);
    let phase = rng.between(0.0, std::f64::consts::TAU);
    let floor = rng.between(0.5, 0.65);
    let height = rng.between(0.15, 0.3);
    let period = rng.between(4.0, 12.0) * HOUR;
    let mut noise = Noise::new(sigma);
    let mut walk = level;
    let mut burst_left = 0_usize;
    let mut burst_size = 0.0;
    let raw = (0..samples)
        .map(|sample| {
            let seconds = seconds_of(sample);
            let used = match kind {
                Calm::Flat => level,
                Calm::Diurnal => {
                    level + 0.08 * (std::f64::consts::TAU * seconds / (24.0 * HOUR) + phase).sin()
                }
                Calm::Rotation => floor + height * (seconds / period).fract(),
                Calm::Plateau => {
                    if burst_left == 0 && rng.unit() < 1.0 / (6.0 * count_as_f64(SAMPLES_PER_HOUR))
                    {
                        burst_left = rng.between(30.0, 360.0) as usize;
                        burst_size = rng.between(0.15, 0.35);
                    }
                    if burst_left > 0 {
                        burst_left -= 1;
                        level + burst_size
                    } else {
                        level
                    }
                }
                Calm::Walk => {
                    walk = (walk + 0.0003 * rng.gauss()).clamp(0.2, 0.8);
                    walk
                }
            };
            (1.0 - used - noise.advance(&mut rng)).clamp(0.0, 1.0)
        })
        .collect();
    History::new(raw)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Candidate {
    FirstForecast,
    RobustOnTheStore,
    RobustOnATier,
}

impl Candidate {
    const ALL: [Self; 3] = [Self::FirstForecast, Self::RobustOnTheStore, Self::RobustOnATier];

    const fn name(self) -> &'static str {
        match self {
            Self::FirstForecast => "v0.1 least squares on 30 min at 10 s",
            Self::RobustOnTheStore => "robust trend on 1 h at 10 s (the store today)",
            Self::RobustOnATier => "robust trend on 6 h at 1 min (a tier that does not exist yet)",
        }
    }

    const fn estimator(self) -> Estimator {
        match self {
            Self::FirstForecast => Estimator::LeastSquares,
            Self::RobustOnTheStore | Self::RobustOnATier => Estimator::Robust,
        }
    }

    fn requirements(self) -> Requirements {
        match self {
            Self::FirstForecast => {
                Requirements { min_points: 60, min_span: Duration::ZERO, min_r_squared: 0.9 }
            }
            Self::RobustOnTheStore => Requirements {
                min_points: 60,
                min_span: Duration::from_secs(30 * 60),
                min_r_squared: 0.9,
            },
            Self::RobustOnATier => Requirements {
                min_points: 60,
                min_span: Duration::from_secs(3 * 3_600),
                min_r_squared: 0.9,
            },
        }
    }

    fn window(self, history: &History, sample: usize) -> Window {
        match self {
            Self::FirstForecast => raw_window(&history.raw, sample, 180),
            Self::RobustOnTheStore => raw_window(&history.raw, sample, 360),
            Self::RobustOnATier => {
                let minute = (sample + 1) / SAMPLES_PER_MINUTE - 1;
                let from = (minute + 1).saturating_sub(360);
                Window::new(
                    (from..=minute)
                        .map(|tier| Point {
                            at: stamp(tier * 60_000 + 25_000),
                            value: history.tier[tier],
                        })
                        .collect(),
                )
            }
        }
    }

    fn forecast(self, history: &History, sample: usize) -> Projection {
        project(&self.window(history, sample), 0.0, self.estimator(), &self.requirements())
    }
}

fn raw_window(raw: &[f64], sample: usize, count: usize) -> Window {
    let from = (sample + 1).saturating_sub(count);
    Window::new((from..=sample).map(|index| Point { at: at(index), value: raw[index] }).collect())
}

struct Case {
    family: Family,
    lead_hours: usize,
    truth_seconds: f64,
    projection: Projection,
}

impl Case {
    fn error(&self) -> f64 {
        match self.projection {
            Projection::Approaching(estimate) => {
                ((estimate.seconds - self.truth_seconds).abs() / self.truth_seconds).min(1.0)
            }
            _ => 1.0,
        }
    }

    fn interval_covers(&self) -> Option<bool> {
        let Projection::Approaching(estimate) = self.projection else { return None };
        let interval = estimate.interval?;
        assert_eq!(interval.calibration, Calibration::Uncalibrated);
        Some(
            self.truth_seconds >= interval.earliest_seconds
                && self.truth_seconds <= interval.latest_seconds,
        )
    }
}

fn cases(candidate: Candidate, traces: &[Exhausting]) -> Vec<Case> {
    let mut cases = Vec::new();
    for trace in traces {
        for lead_hours in LEADS_HOURS {
            let wanted = trace.exhausted_at - lead_hours * SAMPLES_PER_HOUR;
            let sample = (wanted + 1) / SAMPLES_PER_MINUTE * SAMPLES_PER_MINUTE - 1;
            cases.push(Case {
                family: trace.family,
                lead_hours,
                truth_seconds: seconds_of(trace.exhausted_at - sample),
                projection: candidate.forecast(&trace.history, sample),
            });
        }
    }
    cases
}

#[derive(Clone, Debug, PartialEq)]
struct LeadSummary {
    lead_hours: usize,
    cases: usize,
    answered: usize,
    median_error: f64,
    intervals: usize,
    covered: usize,
}

impl LeadSummary {
    fn coverage(&self) -> Option<f64> {
        (self.intervals > 0).then(|| count_as_f64(self.covered) / count_as_f64(self.intervals))
    }
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        f64::midpoint(values[middle - 1], values[middle])
    }
}

fn summarize(cases: &[&Case], lead_hours: usize) -> LeadSummary {
    let chosen: Vec<&Case> =
        cases.iter().copied().filter(|case| case.lead_hours == lead_hours).collect();
    let judged: Vec<Option<bool>> = chosen.iter().map(|case| case.interval_covers()).collect();
    LeadSummary {
        lead_hours,
        cases: chosen.len(),
        answered: chosen
            .iter()
            .filter(|case| matches!(case.projection, Projection::Approaching(_)))
            .count(),
        median_error: median(chosen.iter().map(|case| case.error()).collect()),
        intervals: judged.iter().flatten().count(),
        covered: judged.iter().flatten().filter(|covered| **covered).count(),
    }
}

fn severity_of(seconds: f64) -> Option<Severity> {
    if seconds <= CRITICAL_SECONDS {
        Some(Severity::Critical)
    } else if seconds <= WARNING_SECONDS {
        Some(Severity::Warning)
    } else {
        None
    }
}

fn alarm_episodes(candidate: Candidate, history: &History, every: usize) -> usize {
    let key = SeriesKey::bare("fs.avail_bytes");
    let mut episodes = Episodes::new(Hysteresis::new(SUSTAIN, SUSTAIN));
    let mut raised = 0;
    let mut sample = SAMPLES_PER_MINUTE - 1;
    while sample < history.raw.len() {
        episodes.begin_round();
        match candidate.forecast(history, sample) {
            Projection::Insufficient(_) | Projection::Unavailable => episodes.hold(&key),
            projection => {
                let severity = projection.seconds().and_then(severity_of);
                if episodes
                    .observe(&key, severity)
                    .is_some_and(|change| change.phase == Phase::Raised)
                {
                    raised += 1;
                }
            }
        }
        sample += every;
    }
    raised
}

#[derive(Clone, Debug, PartialEq)]
struct Scorecard {
    candidate: Candidate,
    leads: Vec<LeadSummary>,
    families: BTreeMap<&'static str, Vec<LeadSummary>>,
    alarms_per_month: f64,
    calm: BTreeMap<&'static str, f64>,
}

struct Scale {
    seeds: u64,
    calm_seeds: u64,
    calm_days: usize,
    evaluate_every: usize,
}

impl Scale {
    const QUICK: Self = Self { seeds: 3, calm_seeds: 1, calm_days: 1, evaluate_every: 180 };
    const FULL: Self = Self { seeds: 40, calm_seeds: 2, calm_days: 30, evaluate_every: 12 };
}

fn run(scale: &Scale, sigma: f64) -> Vec<Scorecard> {
    let traces: Vec<Exhausting> = Family::ALL
        .iter()
        .flat_map(|family| (1..=scale.seeds).map(move |seed| (*family, seed)))
        .map(|(family, seed)| exhausting(family, seed, sigma))
        .collect();
    let quiet: Vec<(Calm, History)> = Calm::ALL
        .iter()
        .flat_map(|kind| (1..=scale.calm_seeds).map(move |seed| (*kind, seed)))
        .map(|(kind, seed)| (kind, calm(kind, seed, scale.calm_days, sigma)))
        .collect();
    let months_per_kind = count_as_f64(scale.calm_days) / 30.0 * lossy_f64(scale.calm_seeds);
    Candidate::ALL
        .iter()
        .map(|candidate| {
            let all = cases(*candidate, &traces);
            let everything: Vec<&Case> = all.iter().collect();
            let leads = LEADS_HOURS.iter().map(|lead| summarize(&everything, *lead)).collect();
            let families = Family::ALL
                .iter()
                .map(|family| {
                    let of_family: Vec<&Case> =
                        all.iter().filter(|case| case.family == *family).collect();
                    (
                        family.name(),
                        LEADS_HOURS.iter().map(|lead| summarize(&of_family, *lead)).collect(),
                    )
                })
                .collect();
            let mut by_kind: BTreeMap<&'static str, usize> = BTreeMap::new();
            for (kind, history) in &quiet {
                *by_kind.entry(kind.name()).or_default() +=
                    alarm_episodes(*candidate, history, scale.evaluate_every);
            }
            let calm_alarms: BTreeMap<&'static str, f64> = by_kind
                .into_iter()
                .map(|(name, alarms)| (name, count_as_f64(alarms) / months_per_kind))
                .collect();
            let kinds = count_as_f64(calm_alarms.len());
            Scorecard {
                candidate: *candidate,
                leads,
                families,
                alarms_per_month: calm_alarms.values().sum::<f64>() / kinds,
                calm: calm_alarms,
            }
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
struct Verdict {
    lower_error_at_every_lead: bool,
    equal_error_at_every_lead: bool,
    fewer_false_alarms: bool,
    coverage_in_range: Option<bool>,
}

impl Verdict {
    fn accepted(&self) -> bool {
        self.lower_error_at_every_lead
            || (self.equal_error_at_every_lead && self.fewer_false_alarms)
    }
}

fn judge(candidate: &Scorecard, baseline: &Scorecard) -> Verdict {
    let pairs = || candidate.leads.iter().zip(&baseline.leads);
    let lower = pairs().all(|(mine, theirs)| mine.median_error <= ERROR_GAIN * theirs.median_error);
    let equal =
        pairs().all(|(mine, theirs)| mine.median_error <= EQUAL_ERROR_SLACK * theirs.median_error);
    let fewer = baseline.alarms_per_month > 0.0
        && candidate.alarms_per_month <= ALARM_CUT * baseline.alarms_per_month;
    let coverages: Vec<Option<f64>> = candidate.leads.iter().map(LeadSummary::coverage).collect();
    let coverage_in_range = coverages.iter().all(Option::is_some).then(|| {
        coverages.iter().flatten().all(|coverage| (COVERAGE_LOW..=COVERAGE_HIGH).contains(coverage))
    });
    Verdict {
        lower_error_at_every_lead: lower,
        equal_error_at_every_lead: equal,
        fewer_false_alarms: fewer,
        coverage_in_range,
    }
}

fn render(scale: &Scale, scorecards: &[Scorecard]) -> String {
    let mut text = String::new();
    writeln!(
        text,
        "synthetic fixtures: {} traces per family, {} calm traces of {} days, evaluation every {} s",
        scale.seeds,
        scale.calm_seeds * u64::try_from(Calm::ALL.len()).unwrap(),
        scale.calm_days,
        scale.evaluate_every * STEP_SECONDS
    )
    .unwrap();
    let baseline = &scorecards[0];
    for card in scorecards {
        writeln!(text, "\n{}", card.candidate.name()).unwrap();
        for lead in &card.leads {
            let coverage = lead.coverage().map_or_else(
                || "no interval".to_owned(),
                |value| format!("coverage {:.0}% of {}", value * 100.0, lead.intervals),
            );
            writeln!(
                text,
                "  lead {:>2} h: answered {:>3}/{:<3} median error {:>5.1}%  {}",
                lead.lead_hours,
                lead.answered,
                lead.cases,
                lead.median_error * 100.0,
                coverage
            )
            .unwrap();
        }
        for (family, leads) in &card.families {
            let errors: Vec<String> = leads
                .iter()
                .map(|lead| {
                    format!(
                        "{}h {:>5.1}% ({}/{})",
                        lead.lead_hours,
                        lead.median_error * 100.0,
                        lead.answered,
                        lead.cases
                    )
                })
                .collect();
            writeln!(text, "    {family:<9} {}", errors.join("  ")).unwrap();
        }
        let kinds: Vec<String> =
            card.calm.iter().map(|(kind, alarms)| format!("{kind} {alarms:.1}")).collect();
        writeln!(
            text,
            "  false alarm episodes per host-month: {:.1} ({})",
            card.alarms_per_month,
            kinds.join(", ")
        )
        .unwrap();
        if card.candidate != baseline.candidate {
            let verdict = judge(card, baseline);
            writeln!(text, "  against v0.1: accepted {} {verdict:?}", verdict.accepted()).unwrap();
        }
    }
    text
}

fn scorecard(
    candidate: Candidate,
    errors: [f64; 3],
    alarms: f64,
    coverage: Option<f64>,
) -> Scorecard {
    Scorecard {
        candidate,
        leads: LEADS_HOURS
            .iter()
            .zip(errors)
            .map(|(lead, median_error)| LeadSummary {
                lead_hours: *lead,
                cases: 100,
                answered: 100,
                median_error,
                intervals: coverage.map_or(0, |_| 100),
                covered: coverage.map_or(0, |value| (value * 100.0).round() as usize),
            })
            .collect(),
        families: BTreeMap::new(),
        alarms_per_month: alarms,
        calm: BTreeMap::new(),
    }
}

#[test]
fn the_generators_are_deterministic_and_exhaust_where_they_say() {
    for family in Family::ALL {
        let first = exhausting(family, 3, NOISE);
        let again = exhausting(family, 3, NOISE);
        assert_eq!(first.history.raw, again.history.raw, "{}", family.name());
        assert_ne!(first.history.raw, exhausting(family, 4, NOISE).history.raw);
        let hours = count_as_f64(first.exhausted_at) / count_as_f64(SAMPLES_PER_HOUR);
        assert!((30.0..90.0).contains(&hours), "{} {hours}", family.name());
        assert_eq!(first.history.raw.len(), first.exhausted_at + 1);
        assert!(first.history.raw.iter().all(|value| (0.0..=1.0).contains(value)));
        assert!(first.history.raw[first.exhausted_at] < 0.02, "{}", family.name());
        assert!(first.history.raw[0] > 0.4, "{}", family.name());
        assert_eq!(first.history.tier.len(), first.history.raw.len() / SAMPLES_PER_MINUTE);
    }
    for kind in Calm::ALL {
        let history = calm(kind, 1, 2, NOISE);
        assert_eq!(history.raw.len(), 2 * 24 * SAMPLES_PER_HOUR);
        assert!(history.raw.iter().all(|value| (0.0..=1.0).contains(value)));
        assert!(
            history.raw.iter().all(|value| *value > 0.0),
            "a calm trace never reaches the limit"
        );
    }
}

#[test]
fn without_noise_every_candidate_finds_the_time_of_a_linear_fill_at_every_lead() {
    let traces: Vec<Exhausting> =
        (1..=5).map(|seed| exhausting(Family::Linear, seed, 0.0)).collect();
    for candidate in Candidate::ALL {
        for case in cases(candidate, &traces) {
            assert!(
                case.error() < 0.03,
                "{} at {} h: {:?} against {}",
                candidate.name(),
                case.lead_hours,
                case.projection,
                case.truth_seconds
            );
        }
    }
}

#[test]
fn the_first_forecast_candidate_is_the_rule_the_agent_ships() {
    let rules = sysora_observers::default_forecast_rules();
    let rule = rules.iter().find(|rule| rule.id == "storage.filesystem_forecast").unwrap();
    let requirements = Candidate::FirstForecast.requirements();
    assert_eq!(rule.estimator, Candidate::FirstForecast.estimator());
    assert_eq!(rule.window, 180);
    assert_eq!(rule.min_points, requirements.min_points);
    assert!((rule.min_r_squared - requirements.min_r_squared).abs() < f64::EPSILON);
    assert_eq!(rule.min_span, requirements.min_span);
    assert!((rule.warning_within.as_secs_f64() - WARNING_SECONDS).abs() < f64::EPSILON);
    assert!((rule.critical_within.as_secs_f64() - CRITICAL_SECONDS).abs() < f64::EPSILON);
}

fn answer(seconds: f64, range: Option<(f64, f64)>) -> Projection {
    Projection::Approaching(Estimate {
        seconds,
        slope_per_second: -1.0,
        value_now: 1.0,
        points: 100,
        span_seconds: 3_600.0,
        r_squared: None,
        interval: range.map(|(earliest_seconds, latest_seconds)| Interval {
            earliest_seconds,
            latest_seconds,
            calibration: Calibration::Uncalibrated,
        }),
    })
}

fn case(lead_hours: usize, projection: Projection) -> Case {
    Case { family: Family::Linear, lead_hours, truth_seconds: 1_000.0, projection }
}

#[test]
fn a_forecast_that_gives_no_time_or_a_wild_one_counts_as_a_full_error() {
    assert!(case(1, answer(1_000.0, None)).error().abs() < 1e-12);
    assert!((case(1, answer(1_100.0, None)).error() - 0.1).abs() < 1e-12);
    assert!((case(1, answer(900.0, None)).error() - 0.1).abs() < 1e-12);
    assert!((case(1, answer(5_000.0, None)).error() - 1.0).abs() < 1e-12);
    let missing = [
        Projection::Insufficient(Shortfall {
            points: 1,
            needed_points: 30,
            span_seconds: 0.0,
            needed_span_seconds: 0.0,
        }),
        Projection::Unavailable,
        Projection::Unclear,
        Projection::Receding,
    ];
    for projection in missing {
        assert!((case(1, projection).error() - 1.0).abs() < 1e-12, "{projection:?}");
    }
}

#[test]
fn a_summary_counts_answers_and_the_cases_the_range_covered() {
    let cases = [
        case(1, answer(1_000.0, Some((900.0, 1_200.0)))),
        case(1, answer(1_100.0, Some((1_050.0, 1_200.0)))),
        case(1, answer(2_000.0, Some((1_500.0, 2_500.0)))),
        case(1, Projection::Receding),
        case(1, answer(1_000.0, None)),
        case(6, answer(1_000.0, Some((900.0, 1_200.0)))),
    ];
    let references: Vec<&Case> = cases.iter().collect();
    let summary = summarize(&references, 1);
    assert_eq!(summary.cases, 5);
    assert_eq!(summary.answered, 4);
    assert_eq!(summary.intervals, 3);
    assert_eq!(summary.covered, 1);
    assert!((summary.median_error - 0.1).abs() < 1e-12, "{}", summary.median_error);
    assert!((summary.coverage().unwrap() - 1.0 / 3.0).abs() < 1e-12);
    let edge = case(1, answer(1_000.0, Some((1_000.0, 1_000.0))));
    assert_eq!(edge.interval_covers(), Some(true));
    let outside = case(1, answer(1_000.0, Some((1_000.1, 1_200.0))));
    assert_eq!(outside.interval_covers(), Some(false));
    let empty = summarize(&references, 24);
    assert_eq!((empty.cases, empty.answered, empty.coverage()), (0, 0, None));
    assert!(empty.median_error.is_nan());
}

#[test]
fn the_acceptance_criterion_is_applied_as_the_research_plan_states_it() {
    let baseline = scorecard(Candidate::FirstForecast, [0.4, 0.8, 1.0], 10.0, None);

    let better = scorecard(Candidate::RobustOnATier, [0.3, 0.6, 0.75], 10.0, Some(0.8));
    let verdict = judge(&better, &baseline);
    assert!(verdict.lower_error_at_every_lead && verdict.accepted());
    assert_eq!(verdict.coverage_in_range, Some(true));

    let one_lead_short = scorecard(Candidate::RobustOnATier, [0.31, 0.6, 0.75], 10.0, Some(0.8));
    assert!(!judge(&one_lead_short, &baseline).lower_error_at_every_lead);
    assert!(!judge(&one_lead_short, &baseline).accepted());

    let fewer_alarms = scorecard(Candidate::RobustOnATier, [0.41, 0.8, 1.0], 5.0, Some(0.8));
    let verdict = judge(&fewer_alarms, &baseline);
    assert!(verdict.equal_error_at_every_lead && verdict.fewer_false_alarms && verdict.accepted());

    let too_many_alarms = scorecard(Candidate::RobustOnATier, [0.41, 0.8, 1.0], 5.1, Some(0.8));
    assert!(!judge(&too_many_alarms, &baseline).accepted());

    let worse_and_quieter = scorecard(Candidate::RobustOnATier, [0.5, 0.8, 1.0], 0.0, Some(0.8));
    assert!(!judge(&worse_and_quieter, &baseline).accepted());

    let silent_baseline = scorecard(Candidate::FirstForecast, [0.4, 0.8, 1.0], 0.0, None);
    let equal = scorecard(Candidate::RobustOnATier, [0.4, 0.8, 1.0], 0.0, Some(0.8));
    assert!(!judge(&equal, &silent_baseline).fewer_false_alarms);
}

#[test]
fn the_interval_coverage_must_be_between_75_and_85_percent_at_every_lead() {
    let baseline = scorecard(Candidate::FirstForecast, [0.4, 0.8, 1.0], 10.0, None);
    for (coverage, expected) in [(0.75, true), (0.85, true), (0.74, false), (0.86, false)] {
        let card = scorecard(Candidate::RobustOnATier, [0.3, 0.6, 0.75], 10.0, Some(coverage));
        assert_eq!(judge(&card, &baseline).coverage_in_range, Some(expected), "{coverage}");
    }
    let mut uneven = scorecard(Candidate::RobustOnATier, [0.3, 0.6, 0.75], 10.0, Some(0.8));
    uneven.leads[2].covered = 40;
    assert_eq!(judge(&uneven, &baseline).coverage_in_range, Some(false));
    assert_eq!(judge(&baseline, &baseline).coverage_in_range, None);
}

#[test]
fn the_experiment_is_reproducible_and_complete_at_the_quick_scale() {
    let first = run(&Scale::QUICK, NOISE);
    assert_eq!(first, run(&Scale::QUICK, NOISE));
    assert_eq!(first.len(), Candidate::ALL.len());
    for card in &first {
        assert_eq!(card.leads.len(), LEADS_HOURS.len());
        assert!(card.leads.iter().all(|lead| lead.cases == 4 * 3));
        assert!(card.leads.iter().all(|lead| (0.0..=1.0).contains(&lead.median_error)));
        assert_eq!(card.families.len(), Family::ALL.len());
        assert!(card.alarms_per_month >= 0.0);
    }
    assert!(first[0].leads.iter().all(|lead| lead.intervals == 0));
    assert!(
        first[1..].iter().all(|card| card.leads.iter().all(|lead| lead.intervals == lead.answered))
    );
}

#[test]
#[ignore = "full scale, run with: cargo test --release -p sysora-observers --test exhaustion_e5 -- --ignored --nocapture"]
fn the_full_experiment_reports_what_the_candidates_do_on_the_synthetic_fixtures() {
    for sigma in [0.0005, NOISE] {
        let scores = run(&Scale::FULL, sigma);
        println!(
            "\nnoise sigma {sigma} of the capacity, autocorrelation 0.9\n{}",
            render(&Scale::FULL, &scores)
        );
    }
}
