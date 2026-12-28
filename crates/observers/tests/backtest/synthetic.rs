use std::num::NonZeroUsize;
use std::time::Duration;

use sysora_event_engine::{Point, SeriesStore, StoreLimits};
use sysora_observers::trend::Heading;
use sysora_observers::{History, HistoryMode, select_history};
use sysora_telemetry::{
    GapReason, Metric, Sample, SeriesKey, Timestamp, Unit, count_as_f64, lossy_f64,
};

pub const BASE_MILLIS: u64 = 1_700_000_000_000;
pub const HOUR: f64 = 3_600.0;
pub const DAY: f64 = 86_400.0;
pub const HORIZON: f64 = 24.0 * HOUR;
const WINDOW: f64 = 6.0 * HOUR;
const MINUTE: f64 = 60.0;
const FIVE_MINUTES: f64 = 300.0;
const SCAN_SECONDS: f64 = 30.0 * DAY;
const SCAN_STEP: f64 = 300.0;
const BISECTIONS: u32 = 24;
const AUTOCORRELATION: f64 = 0.5;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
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

    pub fn unit(&mut self) -> f64 {
        lossy_f64(self.word() >> 11) / lossy_f64(1 << 53)
    }

    pub fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }

    pub fn log_between(&mut self, low: f64, high: f64) -> f64 {
        (low.ln() + (high.ln() - low.ln()) * self.unit()).exp()
    }

    pub fn gauss(&mut self) -> f64 {
        (0..12).map(|_| self.unit()).sum::<f64>() - 6.0
    }
}

struct Noise {
    sigma: f64,
    level: f64,
}

impl Noise {
    fn next(&mut self, rng: &mut Rng) -> f64 {
        let fresh = (1.0 - AUTOCORRELATION * AUTOCORRELATION).sqrt();
        self.level = AUTOCORRELATION * self.level + fresh * self.sigma * rng.gauss();
        self.level
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Truth {
    pub seconds: Option<f64>,
    pub at_horizon: f64,
    pub headroom: f64,
}

pub struct Case {
    pub points: Vec<Point>,
    pub history: History,
    pub now: Timestamp,
    pub limit: f64,
    pub heading: Heading,
    pub truth: Truth,
}

pub fn stamp(seconds: f64) -> Timestamp {
    Timestamp::from_unix_millis(BASE_MILLIS + (seconds * 1_000.0).round() as u64)
}

pub fn toward(heading: Heading) -> f64 {
    match heading {
        Heading::Rising => 1.0,
        Heading::Falling => -1.0,
    }
}

struct Process<'a> {
    step: f64,
    span: f64,
    sigma: f64,
    limit: f64,
    heading: Heading,
    value: &'a dyn Fn(f64) -> f64,
}

impl Process<'_> {
    fn observe(&self, rng: &mut Rng) -> Vec<Point> {
        let mut noise = Noise { sigma: self.sigma, level: 0.0 };
        let count = (self.span / self.step).round() as usize;
        (0..=count)
            .map(|index| {
                let at = count_as_f64(index) * self.step;
                Point { at: stamp(at), value: (self.value)(at) + noise.next(rng) }
            })
            .collect()
    }

    fn reached(&self, at: f64) -> bool {
        let sign = toward(self.heading);
        (self.value)(at) * sign >= self.limit * sign
    }

    fn truth(&self) -> Truth {
        let mut seconds = None;
        let mut at = self.span;
        while at <= self.span + SCAN_SECONDS {
            if self.reached(at) {
                let (mut before, mut after) = ((at - SCAN_STEP).max(self.span), at);
                for _ in 0..BISECTIONS {
                    let middle = before.midpoint(after);
                    if self.reached(middle) {
                        after = middle;
                    } else {
                        before = middle;
                    }
                }
                seconds = Some(after - self.span);
                break;
            }
            at += SCAN_STEP;
        }
        Truth {
            seconds,
            at_horizon: (self.value)(self.span + HORIZON),
            headroom: (self.limit - (self.value)(self.span)).abs(),
        }
    }

    fn case(&self, rng: &mut Rng) -> Case {
        let points = self.observe(rng);
        let now = points.last().map_or_else(|| stamp(self.span), |point| point.at);
        Case {
            history: History::raw(points.clone()),
            points,
            now,
            limit: self.limit,
            heading: self.heading,
            truth: self.truth(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    LinearFill,
    Exponential,
    Saturating,
    Sawtooth,
    DailyCycle,
    DailyTrend,
    StepFlat,
    StepThenClimb,
    CounterReset,
}

impl Class {
    pub const ALL: [Self; 9] = [
        Self::LinearFill,
        Self::Exponential,
        Self::Saturating,
        Self::Sawtooth,
        Self::DailyCycle,
        Self::DailyTrend,
        Self::StepFlat,
        Self::StepThenClimb,
        Self::CounterReset,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::LinearFill => "linear fill",
            Self::Exponential => "exponential growth",
            Self::Saturating => "saturating",
            Self::Sawtooth => "sawtooth with cleanup",
            Self::DailyCycle => "daily cycle",
            Self::DailyTrend => "daily cycle with trend",
            Self::StepFlat => "step, then flat",
            Self::StepThenClimb => "step, then climb",
            Self::CounterReset => "counter reset",
        }
    }

    pub fn make(self, seed: u64) -> Case {
        let mut rng = Rng::new(seed);
        match self {
            Self::LinearFill => linear_fill(&mut rng),
            Self::Exponential => exponential(&mut rng),
            Self::Saturating => saturating(&mut rng),
            Self::Sawtooth => sawtooth(&mut rng),
            Self::DailyCycle => daily_cycle(&mut rng),
            Self::DailyTrend => daily_trend(&mut rng),
            Self::StepFlat => step_flat(&mut rng),
            Self::StepThenClimb => step_then_climb(&mut rng),
            Self::CounterReset => counter_reset(&mut rng),
        }
    }
}

fn percent_process(sigma: f64, span: f64, step: f64, value: &dyn Fn(f64) -> f64) -> Process<'_> {
    Process { step, span, sigma, limit: 100.0, heading: Heading::Rising, value }
}

fn linear_fill(rng: &mut Rng) -> Case {
    let ttl = rng.log_between(0.25 * HORIZON, 4.0 * HORIZON);
    let level = rng.between(2.0e10, 9.0e10);
    let rate = level / ttl;
    let sigma = level * rng.log_between(0.000_5, 0.01);
    let value = move |at: f64| level + rate * (WINDOW - at);
    Process {
        step: MINUTE,
        span: WINDOW,
        sigma,
        limit: 0.0,
        heading: Heading::Falling,
        value: &value,
    }
    .case(rng)
}

fn exponential(rng: &mut Rng) -> Case {
    let ttl = rng.log_between(0.25 * HORIZON, 4.0 * HORIZON);
    let level = rng.between(20.0, 70.0);
    let growth = (100.0 / level).ln() / ttl;
    let sigma = rng.log_between(0.05, 0.4);
    let value = move |at: f64| level * (growth * (at - WINDOW)).exp();
    percent_process(sigma, WINDOW, MINUTE, &value).case(rng)
}

fn saturating(rng: &mut Rng) -> Case {
    let asymptote = rng.between(55.0, 95.0);
    let tau = rng.log_between(HOUR, 8.0 * HOUR);
    let start = asymptote * rng.between(0.15, 0.5);
    let sigma = rng.log_between(0.05, 0.4);
    let value = move |at: f64| asymptote - (asymptote - start) * (-at / tau).exp();
    percent_process(sigma, WINDOW, MINUTE, &value).case(rng)
}

fn sawtooth(rng: &mut Rng) -> Case {
    let base = rng.between(15.0, 40.0);
    let rate = rng.between(3.0, 12.0) / HOUR;
    let period = rng.between(3.0 * HOUR, 9.0 * HOUR).min((96.0 - base) / rate);
    let phase = rng.between(0.0, period);
    let sigma = rng.log_between(0.05, 0.4);
    let value = move |at: f64| base + rate * ((at + phase) % period);
    percent_process(sigma, WINDOW, MINUTE, &value).case(rng)
}

fn daily_cycle(rng: &mut Rng) -> Case {
    let amplitude = rng.between(5.0, 25.0);
    let mean = rng.between(35.0, 60.0).min(90.0 - amplitude);
    let phase = rng.between(0.0, DAY);
    let sigma = rng.log_between(0.1, 0.5);
    let value =
        move |at: f64| mean + amplitude * (std::f64::consts::TAU * (at + phase) / DAY).sin();
    percent_process(sigma, 3.0 * DAY, FIVE_MINUTES, &value).case(rng)
}

fn daily_trend(rng: &mut Rng) -> Case {
    let span = 3.0 * DAY;
    let amplitude = rng.between(4.0, 12.0);
    let level = rng.between(60.0, 80.0);
    let floor_ttl = span * (100.0 - level) / (level - 5.0);
    let ttl = rng.log_between(floor_ttl.max(1.25 * DAY), 6.0 * DAY);
    let rate = (100.0 - level) / ttl;
    let phase = rng.between(0.0, DAY);
    let sigma = rng.log_between(0.1, 0.5);
    let value = move |at: f64| {
        level + rate * (at - span) + amplitude * (std::f64::consts::TAU * (at + phase) / DAY).sin()
    };
    percent_process(sigma, span, FIVE_MINUTES, &value).case(rng)
}

fn step_flat(rng: &mut Rng) -> Case {
    let base = rng.between(20.0, 60.0);
    let size = rng.between(8.0, 25.0) * if rng.unit() < 0.5 { -1.0 } else { 1.0 };
    let at_step = rng.between(0.2, 0.9) * WINDOW;
    let sigma = rng.log_between(0.05, 0.3);
    let value = move |at: f64| if at >= at_step { base + size } else { base };
    percent_process(sigma, WINDOW, MINUTE, &value).case(rng)
}

fn step_then_climb(rng: &mut Rng) -> Case {
    let ttl = rng.log_between(0.25 * HORIZON, 4.0 * HORIZON);
    let level = rng.between(50.0, 85.0);
    let rate = (100.0 - level) / ttl;
    let size = rng.between(5.0, 20.0);
    let at_step = rng.between(0.3, 0.7) * WINDOW;
    let before = (level - size - rate * (WINDOW - at_step)).max(1.0);
    let sigma = rng.log_between(0.05, 0.3);
    let value = move |at: f64| {
        if at >= at_step { before + size + rate * (at - at_step) } else { before }
    };
    percent_process(sigma, WINDOW, MINUTE, &value).case(rng)
}

fn counter_reset(rng: &mut Rng) -> Case {
    let reset_at = rng.between(0.4, 0.97) * WINDOW;
    let ttl = rng.log_between(0.25 * HORIZON, 4.0 * HORIZON);
    let restart = rng.between(1.0, 8.0);
    let after = (WINDOW - reset_at) / ttl;
    let level = (restart + 100.0 * after) / (1.0 + after);
    let rate = (100.0 - level) / ttl;
    let peak = rng.between(40.0, 95.0).max(rate * reset_at + 2.0).min(99.0);
    let sigma = rng.log_between(0.05, 0.4);
    let value = move |at: f64| {
        if at < reset_at { peak - rate * (reset_at - at) } else { restart + rate * (at - reset_at) }
    };
    let process = percent_process(sigma, WINDOW, MINUTE, &value);
    let points = process.observe(rng);
    let history = through_store(&points, stamp(reset_at));
    let now = points.last().map_or_else(|| stamp(WINDOW), |point| point.at);
    Case {
        history,
        points,
        now,
        limit: process.limit,
        heading: process.heading,
        truth: process.truth(),
    }
}

fn through_store(points: &[Point], reset: Timestamp) -> History {
    let metric = Metric::gauge("kernel.conntrack_percent", Unit::Percent);
    let key = SeriesKey::bare("kernel.conntrack_percent".to_owned());
    let capacity = NonZeroUsize::new(4_320).unwrap();
    let mut store = SeriesStore::new(StoreLimits { capacity_per_series: capacity, max_series: 4 });
    let mut interrupted = false;
    for point in points {
        if point.at >= reset && !interrupted {
            store.interrupt(&key, reset, GapReason::CounterReset);
            interrupted = true;
        }
        store.ingest(&[Sample::new(&metric, point.value, point.at)]);
    }
    let now = points.last().map_or(reset, |point| point.at);
    select_history(&store, &key, now, Duration::from_secs_f64(WINDOW), HistoryMode::Raw).unwrap()
}
