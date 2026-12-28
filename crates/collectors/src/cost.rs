use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::CollectorKind;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CostClass {
    C0,
    C1,
    C2,
    C3,
}

impl CostClass {
    pub const ALL: [Self; 4] = [Self::C0, Self::C1, Self::C2, Self::C3];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::C0 => "C0",
            Self::C1 => "C1",
            Self::C2 => "C2",
            Self::C3 => "C3",
        }
    }

    pub const fn read_budget(self) -> Option<Duration> {
        match self {
            Self::C0 => Some(Duration::from_micros(50)),
            Self::C1 => Some(Duration::from_millis(1)),
            Self::C2 => Some(Duration::from_millis(10)),
            Self::C3 => None,
        }
    }

    pub const fn is_essential(self) -> bool {
        matches!(self, Self::C0)
    }

    pub const fn is_optional(self) -> bool {
        matches!(self, Self::C2 | Self::C3)
    }
}

impl fmt::Display for CostClass {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for CostClass {
    type Err = UnknownCostClass;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|class| class.as_str() == text)
            .ok_or_else(|| UnknownCostClass(text.to_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a cost class, use C0, C1, C2 or C3")]
pub struct UnknownCostClass(String);

impl CollectorKind {
    pub const fn cost(self) -> CostClass {
        match self {
            Self::Memory
            | Self::Vmstat
            | Self::Pressure
            | Self::Load
            | Self::Uptime
            | Self::Cpu => CostClass::C0,
            Self::Disk | Self::Network | Self::Tcp | Self::Limits | Self::Process => CostClass::C1,
            Self::Filesystem | Self::Cgroup => CostClass::C2,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::CostClass;
    use crate::CollectorKind;

    #[test]
    fn every_collector_kind_declares_a_class() {
        let classes: BTreeSet<CostClass> =
            CollectorKind::ALL.iter().map(|kind| kind.cost()).collect();
        assert!(classes.contains(&CostClass::C0));
        assert!(classes.contains(&CostClass::C1));
        assert!(classes.contains(&CostClass::C2));
    }

    #[test]
    fn the_cheap_signals_that_define_the_basic_health_picture_are_essential() {
        for kind in [
            CollectorKind::Memory,
            CollectorKind::Cpu,
            CollectorKind::Load,
            CollectorKind::Pressure,
            CollectorKind::Vmstat,
            CollectorKind::Uptime,
        ] {
            assert!(kind.cost().is_essential(), "{kind}");
        }
    }

    #[test]
    fn the_collectors_that_walk_directories_or_ask_the_filesystem_are_optional() {
        assert!(CollectorKind::Cgroup.cost().is_optional());
        assert!(CollectorKind::Filesystem.cost().is_optional());
        assert!(!CollectorKind::Network.cost().is_optional());
    }

    #[test]
    fn classes_are_ordered_from_cheapest_to_dearest() {
        assert!(CostClass::C0 < CostClass::C1);
        assert!(CostClass::C1 < CostClass::C2);
        assert!(CostClass::C2 < CostClass::C3);
    }

    #[test]
    fn only_the_open_ended_class_has_no_read_budget() {
        let budgets: Vec<_> = CostClass::ALL.iter().map(|class| class.read_budget()).collect();
        assert!(budgets[0].unwrap() < budgets[1].unwrap());
        assert!(budgets[1].unwrap() < budgets[2].unwrap());
        assert_eq!(budgets[3], None);
    }

    #[test]
    fn classes_round_trip_through_text_and_serde() {
        for class in CostClass::ALL {
            assert_eq!(class.as_str().parse::<CostClass>().unwrap(), class);
            assert_eq!(serde_json::to_string(&class).unwrap(), format!("\"{class}\""));
        }
        assert!("C4".parse::<CostClass>().is_err());
        assert!("c0".parse::<CostClass>().is_err());
    }

    #[test]
    fn kinds_are_found_again_by_the_name_a_collector_reports() {
        for kind in CollectorKind::ALL {
            assert_eq!(CollectorKind::from_name(kind.as_str()), Some(kind));
        }
        assert_eq!(CollectorKind::from_name("gpu"), None);
    }
}
