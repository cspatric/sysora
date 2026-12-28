use std::time::Duration;

use sysora_collectors::{CollectorSet, CostClass, Pause, SourcePlan};
use sysora_event_engine::SeriesStore;

use crate::{Cadence, Level, ScheduleConfig, Stretch};

pub(crate) const GOVERNOR: &str = "governor";

pub(crate) fn plan_for(
    cadence: Cadence,
    class: CostClass,
    adaptive: u32,
    level: Level,
) -> SourcePlan {
    let base = cadence.every.saturating_mul(adaptive.max(1));
    match level.stretch(class) {
        Stretch::Pause => SourcePlan::paused(Pause::new(
            GOVERNOR,
            format!("the {level} level pauses {class} sources"),
        )),
        Stretch::Keep => SourcePlan::every(cadence.clamp(base)),
        Stretch::Multiply(factor) => SourcePlan::every(cadence.clamp(base.saturating_mul(factor))),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    pub(crate) changed: usize,
    pub(crate) paused: usize,
}

#[derive(Debug)]
struct Planned {
    name: &'static str,
    class: CostClass,
    cadence: Cadence,
    adaptive: u32,
    applied: Option<SourcePlan>,
}

#[derive(Debug)]
pub(crate) struct Planner {
    interval: Duration,
    sources: Vec<Planned>,
}

impl Planner {
    pub(crate) fn new(
        sources: impl Iterator<Item = (&'static str, CostClass)>,
        schedule: &ScheduleConfig,
        interval: Duration,
    ) -> Self {
        let sources = sources
            .map(|(name, class)| Planned {
                name,
                class,
                cadence: schedule.cadence_of(name, class),
                adaptive: 1,
                applied: None,
            })
            .collect();
        Self { interval, sources }
    }

    pub(crate) fn apply(
        &mut self,
        level: Level,
        set: &mut CollectorSet,
        store: &mut SeriesStore,
    ) -> Applied {
        let mut applied = Applied::default();
        for source in &mut self.sources {
            let plan = plan_for(source.cadence, source.class, source.adaptive, level);
            if plan.is_paused() {
                applied.paused += 1;
            }
            if source.applied.as_ref() == Some(&plan) {
                continue;
            }
            set.schedule(source.name, plan.clone());
            if !plan.is_paused() {
                store.set_owner_period(source.name, period_of(&plan, self.interval));
            }
            source.applied = Some(plan);
            applied.changed += 1;
        }
        applied
    }
}

fn period_of(plan: &SourcePlan, interval: Duration) -> Duration {
    match plan.rounds() {
        0 | 1 => Duration::ZERO,
        rounds => interval.saturating_mul(rounds),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_collectors::{
        CollectContext, CollectError, Collector, CollectorSet, CostClass, SourcePlan,
    };
    use sysora_event_engine::{SeriesStore, StoreLimits};
    use sysora_host::HostPaths;
    use sysora_telemetry::{Metric, Sample, Timestamp, Unit};

    use super::{Planner, plan_for};
    use crate::{Cadence, Level, ScheduleConfig};

    const INTERVAL: Duration = Duration::from_secs(10);

    struct Fixed(&'static str);

    impl Collector for Fixed {
        fn name(&self) -> &'static str {
            self.0
        }

        fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
            let metric = Metric::owned_gauge(format!("{}.value", self.0), Unit::Count);
            Ok(vec![Sample::new(&metric, 1.0, context.at)])
        }
    }

    fn set() -> CollectorSet {
        CollectorSet::new()
            .with(Fixed("memory"))
            .with(Fixed("disk"))
            .with(Fixed("filesystem"))
            .with(Fixed("cgroup"))
    }

    fn planner(set: &CollectorSet) -> Planner {
        Planner::new(set.sources(), &ScheduleConfig::default(), INTERVAL)
    }

    fn at(round: u64) -> Timestamp {
        Timestamp::from_unix_millis(1_000_000 + round * 10_000)
    }

    fn ran(set: &mut CollectorSet, round: u64) -> Vec<&'static str> {
        let report = set.collect(&HostPaths::system(), at(round));
        report.runs.iter().map(|run| run.collector).collect()
    }

    #[test]
    fn the_default_schedule_in_the_normal_level_runs_every_source_in_every_round() {
        let mut set = set();
        let mut planner = planner(&set);
        let mut store = SeriesStore::new(StoreLimits::default());
        planner.apply(Level::Normal, &mut set, &mut store);
        for round in 0..50 {
            assert_eq!(ran(&mut set, round), ["memory", "disk", "filesystem", "cgroup"]);
        }
    }

    #[test]
    fn conserve_widens_the_optional_classes_and_keeps_the_rest() {
        let cadence = ScheduleConfig::default_cadence;
        assert_eq!(plan_for(cadence(CostClass::C0), CostClass::C0, 1, Level::Conserve).rounds(), 1);
        assert_eq!(plan_for(cadence(CostClass::C1), CostClass::C1, 1, Level::Conserve).rounds(), 1);
        assert_eq!(plan_for(cadence(CostClass::C2), CostClass::C2, 1, Level::Conserve).rounds(), 2);
        assert_eq!(plan_for(cadence(CostClass::C3), CostClass::C3, 1, Level::Conserve).rounds(), 4);
    }

    #[test]
    fn minimal_pauses_the_optional_sources_and_slows_the_cheap_ones() {
        let cadence = ScheduleConfig::default_cadence;
        assert_eq!(plan_for(cadence(CostClass::C0), CostClass::C0, 1, Level::Minimal).rounds(), 1);
        assert_eq!(plan_for(cadence(CostClass::C1), CostClass::C1, 1, Level::Minimal).rounds(), 2);
        for class in [CostClass::C2, CostClass::C3] {
            let plan = plan_for(cadence(class), class, 1, Level::Minimal);
            assert!(plan.is_paused(), "{class}");
            assert_eq!(plan.pause().map(|pause| pause.by.as_str()), Some("governor"));
        }
    }

    #[test]
    fn safe_keeps_only_the_essential_class() {
        let cadence = ScheduleConfig::default_cadence;
        let kept: Vec<CostClass> = CostClass::ALL
            .into_iter()
            .filter(|class| !plan_for(cadence(*class), *class, 1, Level::Safe).is_paused())
            .collect();
        assert_eq!(kept, [CostClass::C0]);
    }

    #[test]
    fn the_ceiling_bounds_what_the_governor_may_widen() {
        let cadence = Cadence { every: 3, floor: 2, ceiling: 4 };
        assert_eq!(plan_for(cadence, CostClass::C2, 1, Level::Conserve).rounds(), 4);
        assert_eq!(plan_for(cadence, CostClass::C2, 1, Level::Normal).rounds(), 3);
    }

    #[test]
    fn the_floor_bounds_what_a_multiple_may_shrink() {
        let cadence = Cadence { every: 2, floor: 2, ceiling: 8 };
        assert_eq!(plan_for(cadence, CostClass::C1, 1, Level::Normal).rounds(), 2);
    }

    #[test]
    fn an_adaptive_multiple_widens_a_source_up_to_its_ceiling() {
        let cadence = Cadence { every: 1, floor: 1, ceiling: 6 };
        assert_eq!(plan_for(cadence, CostClass::C2, 4, Level::Normal).rounds(), 4);
        assert_eq!(plan_for(cadence, CostClass::C2, 100, Level::Normal).rounds(), 6);
        assert_eq!(plan_for(cadence, CostClass::C2, 0, Level::Normal).rounds(), 1);
    }

    #[test]
    fn minimal_in_a_running_set_reports_the_paused_sources_and_runs_the_others() {
        let mut set = set();
        let mut planner = planner(&set);
        let mut store = SeriesStore::new(StoreLimits::default());
        planner.apply(Level::Minimal, &mut set, &mut store);
        let report = set.collect(&HostPaths::system(), at(0));
        let paused: Vec<&str> = report.paused.iter().map(|source| source.collector).collect();
        assert_eq!(paused, ["filesystem", "cgroup"]);
        assert!(report.paused.iter().all(|source| source.pause.by == "governor"));
        assert_eq!(ran(&mut set, 1), ["memory"]);
        assert_eq!(ran(&mut set, 2), ["memory", "disk"]);
    }

    #[test]
    fn leaving_a_pause_runs_the_source_in_the_next_round() {
        let mut set = set();
        let mut planner = planner(&set);
        let mut store = SeriesStore::new(StoreLimits::default());
        planner.apply(Level::Minimal, &mut set, &mut store);
        set.collect(&HostPaths::system(), at(0));
        planner.apply(Level::Normal, &mut set, &mut store);
        assert_eq!(ran(&mut set, 1), ["memory", "disk", "filesystem", "cgroup"]);
    }

    #[test]
    fn applying_the_same_level_twice_changes_nothing_the_second_time() {
        let mut set = set();
        let mut planner = planner(&set);
        let mut store = SeriesStore::new(StoreLimits::default());
        let first = planner.apply(Level::Conserve, &mut set, &mut store);
        let second = planner.apply(Level::Conserve, &mut set, &mut store);
        assert_eq!(first.changed, 4);
        assert_eq!(second.changed, 0);
    }

    #[test]
    fn a_widened_source_tells_the_store_how_often_it_reports() {
        let mut set = set();
        let mut planner = planner(&set);
        let mut store = SeriesStore::new(StoreLimits::default());
        let samples = set.collect(&HostPaths::system(), at(0)).samples;
        store.ingest_owned("filesystem", &samples);
        planner.apply(Level::Conserve, &mut set, &mut store);
        let period = store
            .iter()
            .find(|(key, _)| key.name() == "filesystem.value")
            .map(|(_, series)| series.period());
        assert_eq!(period, Some(Duration::from_secs(20)));
    }

    #[test]
    fn the_plan_of_a_source_that_was_never_widened_is_the_v01_plan() {
        let schedule = ScheduleConfig::default();
        for class in CostClass::ALL {
            let cadence = schedule.cadence_of("any", class);
            assert_eq!(plan_for(cadence, class, 1, Level::Normal), SourcePlan::EVERY_ROUND);
        }
    }
}
