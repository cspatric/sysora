use std::time::{Duration, Instant};

use crate::metric::{COMPONENT_CPU_PERCENT, Labeled, STAGE_DURATION_SECONDS};
use rustix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};

pub const EMA_WEIGHT: f64 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Collect,
    Store,
    Evaluate,
    Deliver,
    Status,
}

impl Stage {
    pub const ALL: [Self; 5] =
        [Self::Collect, Self::Store, Self::Evaluate, Self::Deliver, Self::Status];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Collect => "collect",
            Self::Store => "store",
            Self::Evaluate => "evaluate",
            Self::Deliver => "deliver",
            Self::Status => "status",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Collect => 0,
            Self::Store => 1,
            Self::Evaluate => 2,
            Self::Deliver => 3,
            Self::Status => 4,
        }
    }
}

pub(crate) fn thread_cpu() -> Option<Duration> {
    let time = clock_gettime(ClockId::ThreadCPUTime);
    let seconds = u64::try_from(time.tv_sec).ok()?;
    let nanos = u32::try_from(time.tv_nsec).ok()?;
    Some(Duration::new(seconds, nanos))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lap {
    pub(crate) wall: Duration,
    pub(crate) cpu: Option<Duration>,
}

impl Lap {
    pub(crate) fn plus(self, other: Self) -> Self {
        let cpu = match (self.cpu, other.cpu) {
            (Some(first), Some(second)) => Some(first.saturating_add(second)),
            _ => None,
        };
        Self { wall: self.wall.saturating_add(other.wall), cpu }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Stopwatch {
    wall: Instant,
    cpu: Option<Duration>,
}

impl Stopwatch {
    pub(crate) fn start() -> Self {
        Self { wall: Instant::now(), cpu: thread_cpu() }
    }

    pub(crate) fn lap(&self) -> Lap {
        let cpu = match (self.cpu, thread_cpu()) {
            (Some(before), Some(after)) => Some(after.saturating_sub(before)),
            _ => None,
        };
        Lap { wall: self.wall.elapsed(), cpu }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Account {
    wall: Option<Duration>,
    cpu_percent: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageReport {
    pub stage: Stage,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub last: Duration,
    pub cpu_percent: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Profile {
    accounts: [Account; 5],
}

impl Profile {
    pub(crate) fn record(&mut self, stage: Stage, lap: Lap, interval: Duration) {
        self.record_with(stage, lap, Duration::ZERO, interval);
    }

    pub(crate) fn record_with(
        &mut self,
        stage: Stage,
        lap: Lap,
        other_threads: Duration,
        interval: Duration,
    ) {
        let account = &mut self.accounts[stage.index()];
        account.wall = Some(lap.wall);
        let Some(cpu) = lap.cpu else {
            return;
        };
        let total = cpu.saturating_add(other_threads);
        let share = 100.0 * total.as_secs_f64() / interval.as_secs_f64().max(f64::MIN_POSITIVE);
        account.cpu_percent = Some(smooth(account.cpu_percent, share));
    }

    pub(crate) fn reports(&self) -> Vec<StageReport> {
        Stage::ALL
            .into_iter()
            .filter_map(|stage| {
                let account = self.accounts[stage.index()];
                account.wall.map(|last| StageReport {
                    stage,
                    last,
                    cpu_percent: account.cpu_percent,
                })
            })
            .collect()
    }

    pub(crate) fn labeled(&self) -> Vec<Labeled> {
        let mut labeled = Vec::new();
        for report in self.reports() {
            let name = report.stage.as_str();
            labeled.push(Labeled::new(
                &STAGE_DURATION_SECONDS,
                "stage",
                name,
                report.last.as_secs_f64(),
            ));
            if let Some(percent) = report.cpu_percent {
                labeled.push(Labeled::new(&COMPONENT_CPU_PERCENT, "component", name, percent));
            }
        }
        labeled
    }
}

fn smooth(previous: Option<f64>, value: f64) -> f64 {
    previous.map_or(value, |previous| EMA_WEIGHT * value + (1.0 - EMA_WEIGHT) * previous)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_telemetry::Timestamp;

    use super::{EMA_WEIGHT, Lap, Profile, Stage, Stopwatch, smooth, thread_cpu};
    use crate::metric::Vitals;

    const INTERVAL: Duration = Duration::from_secs(10);

    fn lap(wall_millis: u64, cpu_millis: Option<u64>) -> Lap {
        Lap { wall: Duration::from_millis(wall_millis), cpu: cpu_millis.map(Duration::from_millis) }
    }

    #[test]
    fn the_first_value_of_an_average_is_the_value_itself() {
        assert!((smooth(None, 4.0) - 4.0).abs() < 1e-12);
    }

    #[test]
    fn later_values_move_the_average_by_the_weight() {
        let next = smooth(Some(10.0), 20.0);
        assert!((next - (EMA_WEIGHT * 20.0 + (1.0 - EMA_WEIGHT) * 10.0)).abs() < 1e-12);
    }

    #[test]
    fn a_constant_load_converges_to_that_load() {
        let mut value = None;
        for _ in 0..200 {
            value = Some(smooth(value, 3.0));
        }
        assert!((value.unwrap() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn cpu_is_a_share_of_one_core_over_the_round_interval() {
        let mut profile = Profile::default();
        profile.record(Stage::Collect, lap(30, Some(20)), INTERVAL);
        let report = profile.reports();
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].stage, Stage::Collect);
        assert_eq!(report[0].last, Duration::from_millis(30));
        let percent = report[0].cpu_percent.unwrap();
        assert!((percent - 0.2).abs() < 1e-9, "{percent}");
    }

    #[test]
    fn a_stage_without_a_cpu_clock_reports_its_latency_and_no_cpu() {
        let mut profile = Profile::default();
        profile.record(Stage::Evaluate, lap(5, None), INTERVAL);
        let report = profile.reports();
        assert_eq!(report[0].cpu_percent, None);
        assert_eq!(profile.labeled().len(), 1);
    }

    #[test]
    fn stages_that_never_ran_are_absent_and_never_zero() {
        let mut profile = Profile::default();
        assert_eq!(profile.reports(), Vec::new());
        assert!(profile.labeled().is_empty());
        profile.record(Stage::Deliver, lap(1, Some(1)), INTERVAL);
        let stages: Vec<Stage> = profile.reports().iter().map(|report| report.stage).collect();
        assert_eq!(stages, [Stage::Deliver]);
    }

    #[test]
    fn cpu_of_other_threads_adds_to_the_round_share_of_the_stage() {
        let mut profile = Profile::default();
        profile.record_with(
            Stage::Deliver,
            lap(1, Some(100)),
            Duration::from_millis(400),
            INTERVAL,
        );
        let percent = profile.reports()[0].cpu_percent.unwrap();
        assert!((percent - 5.0).abs() < 1e-9, "{percent}");
    }

    #[test]
    fn the_labeled_values_carry_the_stage_and_the_component() {
        let mut profile = Profile::default();
        profile.record(Stage::Collect, lap(30, Some(20)), INTERVAL);
        profile.record(Stage::Evaluate, lap(7, Some(6)), INTERVAL);
        let vitals = Vitals { labeled: profile.labeled(), ..Vitals::default() };
        let samples = vitals.samples(Timestamp::from_unix_millis(5_000));
        let find = |name: &str, label: &str, value: &str| {
            samples
                .iter()
                .find(|sample| {
                    sample.metric.name() == name && sample.labels.get(label) == Some(value)
                })
                .map(|sample| sample.value)
        };
        assert_eq!(find("agent.stage_duration_seconds", "stage", "collect"), Some(0.03));
        assert_eq!(find("agent.stage_duration_seconds", "stage", "evaluate"), Some(0.007));
        assert!(find("agent.component_cpu_percent", "component", "collect").is_some());
        assert!(find("agent.component_cpu_percent", "component", "store").is_none());
    }

    #[test]
    fn two_laps_add_their_time_and_lose_the_cpu_if_either_has_none() {
        let both = lap(10, Some(4)).plus(lap(5, Some(1)));
        assert_eq!(
            (both.wall, both.cpu),
            (Duration::from_millis(15), Some(Duration::from_millis(5)))
        );
        assert_eq!(lap(10, Some(4)).plus(lap(5, None)).cpu, None);
    }

    #[test]
    fn the_thread_clock_advances_with_work_and_the_stopwatch_reports_it() {
        let first = thread_cpu().expect("the platform has a thread CPU clock");
        let watch = Stopwatch::start();
        let mut sink = 0_u64;
        for value in 0..2_000_000_u64 {
            sink = sink.wrapping_add(std::hint::black_box(value));
        }
        std::hint::black_box(sink);
        let lap = watch.lap();
        assert!(thread_cpu().unwrap() >= first);
        assert!(lap.wall > Duration::ZERO);
        assert!(lap.cpu.is_some());
    }
}
