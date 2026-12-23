use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sysora_collectors::{CollectorKind, CostClass};
use thiserror::Error;

pub const MAX_MULTIPLE: u32 = 360;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cadence {
    pub every: u32,
    pub floor: u32,
    pub ceiling: u32,
}

impl Cadence {
    pub const fn fixed(every: u32) -> Self {
        Self { every, floor: every, ceiling: every }
    }

    pub const fn clamp(self, multiple: u32) -> u32 {
        if multiple < self.floor {
            self.floor
        } else if multiple > self.ceiling {
            self.ceiling
        } else {
            multiple
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceOverride {
    pub every: Option<u32>,
    pub floor: Option<u32>,
    pub ceiling: Option<u32>,
}

impl SourceOverride {
    pub fn over(self, base: Cadence) -> Cadence {
        Cadence {
            every: self.every.unwrap_or(base.every),
            floor: self.floor.unwrap_or(base.floor),
            ceiling: self.ceiling.unwrap_or(base.ceiling),
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(with = "RawSchedule"))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "RawSchedule")]
pub struct ScheduleConfig {
    pub classes: BTreeMap<CostClass, Cadence>,
    pub collectors: BTreeMap<String, SourceOverride>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawSchedule {
    classes: BTreeMap<CostClass, SourceOverride>,
    collectors: BTreeMap<String, SourceOverride>,
}

impl From<RawSchedule> for ScheduleConfig {
    fn from(raw: RawSchedule) -> Self {
        let classes = CostClass::ALL
            .into_iter()
            .map(|class| {
                let base = Self::default_cadence(class);
                (class, raw.classes.get(&class).map_or(base, |named| named.over(base)))
            })
            .collect();
        Self { classes, collectors: raw.collectors }
    }
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        RawSchedule::default().into()
    }
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum ScheduleProblem {
    #[error(
        "schedule.classes.{class}: floor, every and ceiling must satisfy 1 <= floor <= every <= ceiling <= {MAX_MULTIPLE}, found {floor}, {every} and {ceiling}"
    )]
    ClassOrder { class: CostClass, floor: u32, every: u32, ceiling: u32 },
    #[error(
        "schedule.collectors.{collector}: floor, every and ceiling must satisfy 1 <= floor <= every <= ceiling <= {MAX_MULTIPLE}, found {floor}, {every} and {ceiling}"
    )]
    CollectorOrder { collector: String, floor: u32, every: u32, ceiling: u32 },
    #[error("schedule.collectors.{0} is not a collector, use one of {names}", names = collector_names())]
    UnknownCollector(String),
    #[error("schedule.classes has no entry for {0}")]
    MissingClass(CostClass),
}

fn collector_names() -> String {
    CollectorKind::ALL.map(CollectorKind::as_str).join(", ")
}

impl ScheduleConfig {
    pub const fn default_cadence(class: CostClass) -> Cadence {
        match class {
            CostClass::C0 => Cadence { every: 1, floor: 1, ceiling: 1 },
            CostClass::C1 => Cadence { every: 1, floor: 1, ceiling: 2 },
            CostClass::C2 => Cadence { every: 1, floor: 1, ceiling: 4 },
            CostClass::C3 => Cadence { every: 1, floor: 1, ceiling: 8 },
        }
    }

    pub fn cadence_of(&self, collector: &str, class: CostClass) -> Cadence {
        let base =
            self.classes.get(&class).copied().unwrap_or_else(|| Self::default_cadence(class));
        self.collectors.get(collector).map_or(base, |named| named.over(base))
    }

    pub fn validate(&self) -> Result<(), ScheduleProblem> {
        for class in CostClass::ALL {
            let cadence = self.classes.get(&class).ok_or(ScheduleProblem::MissingClass(class))?;
            if !ordered(*cadence) {
                return Err(ScheduleProblem::ClassOrder {
                    class,
                    floor: cadence.floor,
                    every: cadence.every,
                    ceiling: cadence.ceiling,
                });
            }
        }
        for name in self.collectors.keys() {
            let kind = CollectorKind::from_name(name)
                .ok_or_else(|| ScheduleProblem::UnknownCollector(name.clone()))?;
            let cadence = self.cadence_of(name, kind.cost());
            if !ordered(cadence) {
                return Err(ScheduleProblem::CollectorOrder {
                    collector: name.clone(),
                    floor: cadence.floor,
                    every: cadence.every,
                    ceiling: cadence.ceiling,
                });
            }
        }
        Ok(())
    }
}

fn ordered(cadence: Cadence) -> bool {
    1 <= cadence.floor
        && cadence.floor <= cadence.every
        && cadence.every <= cadence.ceiling
        && cadence.ceiling <= MAX_MULTIPLE
}

#[cfg(test)]
mod tests {
    use sysora_collectors::CostClass;

    use super::{Cadence, ScheduleConfig, ScheduleProblem};

    #[test]
    fn by_default_every_source_runs_in_every_round() {
        let config = ScheduleConfig::default();
        assert!(config.validate().is_ok());
        for class in CostClass::ALL {
            assert_eq!(config.cadence_of("anything", class).every, 1, "{class}");
        }
    }

    #[test]
    fn the_ceilings_grow_with_the_cost_of_the_class_and_the_essential_class_cannot_be_stretched() {
        let ceilings: Vec<u32> = CostClass::ALL
            .iter()
            .map(|class| ScheduleConfig::default_cadence(*class).ceiling)
            .collect();
        assert_eq!(ceilings, [1, 2, 4, 8]);
    }

    #[test]
    fn a_class_table_overrides_only_what_it_names() {
        let config: ScheduleConfig = toml::from_str(
            "
            [classes.C2]
            every = 3
            ceiling = 6
            ",
        )
        .unwrap();
        assert_eq!(
            config.cadence_of("cgroup", CostClass::C2),
            Cadence { every: 3, floor: 1, ceiling: 6 }
        );
        assert_eq!(
            config.cadence_of("memory", CostClass::C0),
            Cadence { every: 1, floor: 1, ceiling: 1 }
        );
        assert_eq!(config.classes.len(), 4);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn a_collector_override_replaces_the_class_values_it_names_and_inherits_the_rest() {
        let config: ScheduleConfig = toml::from_str(
            "
            [collectors.filesystem]
            every = 3
            ceiling = 6
            ",
        )
        .unwrap();
        assert_eq!(
            config.cadence_of("filesystem", CostClass::C2),
            Cadence { every: 3, floor: 1, ceiling: 6 }
        );
        assert_eq!(
            config.cadence_of("cgroup", CostClass::C2),
            ScheduleConfig::default_cadence(CostClass::C2)
        );
        assert!(config.validate().is_ok());
    }

    #[test]
    fn a_period_above_the_ceiling_or_below_the_floor_is_refused_with_the_names_in_the_message() {
        let mut config = ScheduleConfig::default();
        config.collectors.insert(
            "disk".to_owned(),
            super::SourceOverride { every: Some(5), ..Default::default() },
        );
        let error = config.validate().unwrap_err();
        assert!(matches!(error, ScheduleProblem::CollectorOrder { .. }), "{error}");
        assert!(error.to_string().contains("schedule.collectors.disk"));

        let mut config = ScheduleConfig::default();
        config.classes.insert(CostClass::C1, Cadence { every: 1, floor: 2, ceiling: 4 });
        assert!(matches!(config.validate(), Err(ScheduleProblem::ClassOrder { .. })));

        let mut config = ScheduleConfig::default();
        config.classes.insert(CostClass::C3, Cadence { every: 1, floor: 1, ceiling: 100_000 });
        assert!(matches!(config.validate(), Err(ScheduleProblem::ClassOrder { .. })));
    }

    #[test]
    fn a_period_of_zero_is_refused() {
        let mut config = ScheduleConfig::default();
        config.classes.insert(CostClass::C0, Cadence { every: 0, floor: 0, ceiling: 1 });
        assert!(config.validate().is_err());
    }

    #[test]
    fn a_name_that_is_not_a_collector_is_refused_and_the_valid_names_are_listed() {
        let mut config = ScheduleConfig::default();
        config.collectors.insert("gpu".to_owned(), super::SourceOverride::default());
        let message = config.validate().unwrap_err().to_string();
        assert!(
            message.contains("`gpu`") || message.contains("schedule.collectors.gpu"),
            "{message}"
        );
        assert!(message.contains("cgroup") && message.contains("filesystem"), "{message}");
    }

    #[test]
    fn a_missing_class_is_refused() {
        let mut config = ScheduleConfig::default();
        config.classes.remove(&CostClass::C2);
        assert_eq!(config.validate(), Err(ScheduleProblem::MissingClass(CostClass::C2)));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(toml::from_str::<ScheduleConfig>("speed = 1").is_err());
        assert!(toml::from_str::<ScheduleConfig>("[classes.C2]\nevery = 2\nspeed = 1").is_err());
        assert!(toml::from_str::<ScheduleConfig>("[collectors.disk]\nspeed = 1").is_err());
    }

    #[test]
    fn the_default_schedule_survives_a_toml_round_trip() {
        let config = ScheduleConfig::default();
        let text = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<ScheduleConfig>(&text).unwrap(), config);
    }

    #[test]
    fn clamping_keeps_a_multiple_between_the_floor_and_the_ceiling() {
        let cadence = Cadence { every: 3, floor: 2, ceiling: 6 };
        assert_eq!([1, 2, 4, 6, 9].map(|multiple| cadence.clamp(multiple)), [2, 2, 4, 6, 6]);
    }
}
