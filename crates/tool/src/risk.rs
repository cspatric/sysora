use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
#[error("`{found}` is not one of {allowed}")]
pub struct ParseNameError {
    found: String,
    allowed: String,
}

macro_rules! named_levels {
    ($(#[$meta:meta])* $type:ident { $($variant:ident => $name:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum $type {
            $(
                #[serde(rename = $name)]
                $variant,
            )+
        }

        impl $type {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }

            pub fn names() -> String {
                [$($name),+].join(", ")
            }
        }

        impl fmt::Display for $type {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.name())
            }
        }

        impl FromStr for $type {
            type Err = ParseNameError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    $($name => Ok(Self::$variant),)+
                    _ => Err(ParseNameError { found: text.chars().take(32).collect(), allowed: Self::names() }),
                }
            }
        }
    };
}

named_levels! {
    RiskClass {
        Read => "read",
        Simulate => "simulate",
        WriteWorkspace => "write-workspace",
        WriteHost => "write-host",
        Privileged => "privileged",
    }
}

named_levels! {
    Sensitivity {
        Aggregate => "aggregate",
        Identifying => "identifying",
        Restricted => "restricted",
        Secret => "secret",
    }
}

named_levels! {
    Provenance {
        Untrusted => "untrusted",
        ModelGenerated => "model-generated",
        Operator => "operator",
        Trusted => "trusted",
    }
}

impl RiskClass {
    pub const fn changes_state(self) -> bool {
        !matches!(self, Self::Read | Self::Simulate)
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Cost(u32);

impl Cost {
    pub const ZERO: Self = Self(0);

    pub const fn new(units: u32) -> Self {
        Self(units)
    }

    pub const fn units(self) -> u32 {
        self.0
    }

    #[must_use]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }
}

#[cfg(test)]
mod tests {
    use super::{Cost, Provenance, RiskClass, Sensitivity};

    #[test]
    fn risk_classes_are_ordered_from_harmless_to_privileged() {
        assert!(RiskClass::Read < RiskClass::Simulate);
        assert!(RiskClass::Simulate < RiskClass::WriteWorkspace);
        assert!(RiskClass::WriteWorkspace < RiskClass::WriteHost);
        assert!(RiskClass::WriteHost < RiskClass::Privileged);
        assert!(!RiskClass::Simulate.changes_state());
        assert!(RiskClass::WriteWorkspace.changes_state());
    }

    #[test]
    fn provenance_is_ordered_from_untrusted_to_trusted() {
        assert!(Provenance::Untrusted < Provenance::ModelGenerated);
        assert!(Provenance::ModelGenerated < Provenance::Operator);
        assert!(Provenance::Operator < Provenance::Trusted);
    }

    #[test]
    fn sensitivity_is_ordered_from_aggregate_to_secret() {
        assert!(Sensitivity::Aggregate < Sensitivity::Identifying);
        assert!(Sensitivity::Identifying < Sensitivity::Restricted);
        assert!(Sensitivity::Restricted < Sensitivity::Secret);
    }

    #[test]
    fn names_round_trip_through_text_and_serde() {
        for risk in RiskClass::ALL {
            assert_eq!(risk.name().parse::<RiskClass>().unwrap(), *risk);
            let json = serde_json::to_string(risk).unwrap();
            assert_eq!(json, format!("\"{}\"", risk.name()));
            assert_eq!(serde_json::from_str::<RiskClass>(&json).unwrap(), *risk);
        }
        for level in Provenance::ALL {
            assert_eq!(level.to_string().parse::<Provenance>().unwrap(), *level);
        }
        for class in Sensitivity::ALL {
            assert_eq!(class.to_string().parse::<Sensitivity>().unwrap(), *class);
        }
    }

    #[test]
    fn an_unknown_name_is_refused_and_listed_without_echoing_a_long_input() {
        let error = "root".parse::<RiskClass>().unwrap_err().to_string();
        assert!(error.contains("write-workspace"));
        let long = "x".repeat(500);
        assert!(long.parse::<Provenance>().unwrap_err().to_string().len() < 200);
        assert!(serde_json::from_str::<RiskClass>("\"Read\"").is_err());
    }

    #[test]
    fn costs_add_without_overflowing() {
        assert_eq!(Cost::new(3).saturating_add(Cost::new(4)).units(), 7);
        assert_eq!(Cost::new(u32::MAX).saturating_add(Cost::new(5)).units(), u32::MAX);
        assert_eq!(Cost::default(), Cost::ZERO);
    }
}
