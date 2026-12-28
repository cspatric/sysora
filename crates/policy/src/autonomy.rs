use std::fmt;

use serde::{Deserialize, Serialize};
use sysora_tool::RiskClass;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Autonomy {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "observe")]
    Observe,
    #[serde(rename = "propose")]
    Propose,
    #[serde(rename = "approve")]
    Approve,
    #[serde(rename = "autonomous-within-policy")]
    AutonomousWithinPolicy,
}

impl Autonomy {
    pub const ALL: &'static [Self] =
        &[Self::Off, Self::Observe, Self::Propose, Self::Approve, Self::AutonomousWithinPolicy];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Observe => "observe",
            Self::Propose => "propose",
            Self::Approve => "approve",
            Self::AutonomousWithinPolicy => "autonomous-within-policy",
        }
    }

    pub const fn level(self) -> &'static str {
        match self {
            Self::Off => "none",
            Self::Observe => "L0-L1",
            Self::Propose => "L2",
            Self::Approve => "L3",
            Self::AutonomousWithinPolicy => "L4",
        }
    }

    pub fn allows_risk(self, risk: RiskClass) -> bool {
        match self {
            Self::Off => false,
            Self::Observe => risk == RiskClass::Read,
            Self::Propose => risk <= RiskClass::Simulate,
            Self::Approve | Self::AutonomousWithinPolicy => true,
        }
    }

    pub const fn may_skip_approval(self) -> bool {
        matches!(self, Self::AutonomousWithinPolicy)
    }
}

impl fmt::Display for Autonomy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use sysora_tool::RiskClass;

    use super::Autonomy;

    #[test]
    fn each_level_allows_the_risk_classes_of_its_stage() {
        let table = [
            (Autonomy::Off, [false, false, false, false, false]),
            (Autonomy::Observe, [true, false, false, false, false]),
            (Autonomy::Propose, [true, true, false, false, false]),
            (Autonomy::Approve, [true, true, true, true, true]),
            (Autonomy::AutonomousWithinPolicy, [true, true, true, true, true]),
        ];
        for (autonomy, expected) in table {
            for (risk, allowed) in RiskClass::ALL.iter().zip(expected) {
                assert_eq!(autonomy.allows_risk(*risk), allowed, "{autonomy} {risk}");
            }
        }
    }

    #[test]
    fn only_the_highest_level_may_skip_approval() {
        for autonomy in Autonomy::ALL {
            assert_eq!(autonomy.may_skip_approval(), *autonomy == Autonomy::AutonomousWithinPolicy);
        }
    }

    #[test]
    fn names_are_the_ones_written_in_the_file() {
        for autonomy in Autonomy::ALL {
            let json = serde_json::to_string(autonomy).unwrap();
            assert_eq!(json, format!("\"{}\"", autonomy.name()));
            assert_eq!(serde_json::from_str::<Autonomy>(&json).unwrap(), *autonomy);
        }
        assert!(serde_json::from_str::<Autonomy>("\"autonomous\"").is_err());
        assert_eq!(Autonomy::Approve.level(), "L3");
        assert_eq!(Autonomy::Approve.to_string(), "approve");
    }

    #[test]
    fn levels_are_ordered_from_off_to_autonomous() {
        assert!(Autonomy::Off < Autonomy::Observe);
        assert!(Autonomy::Observe < Autonomy::Propose);
        assert!(Autonomy::Propose < Autonomy::Approve);
        assert!(Autonomy::Approve < Autonomy::AutonomousWithinPolicy);
    }
}
