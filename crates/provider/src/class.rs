use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("unknown {what}, expected one of {expected}")]
pub struct UnknownName {
    what: &'static str,
    expected: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataClass {
    Local,
    Private,
    External,
}

impl DataClass {
    pub const ALL: [Self; 3] = [Self::Local, Self::Private, Self::External];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Private => "private",
            Self::External => "external",
        }
    }

    pub fn default_ceiling(self) -> Sensitivity {
        match self {
            Self::Local | Self::Private => Sensitivity::Restricted,
            Self::External => Sensitivity::Aggregate,
        }
    }

    pub fn may_fall_back_to(self, target: Self) -> bool {
        target <= self
    }
}

impl fmt::Display for DataClass {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for DataClass {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, UnknownName> {
        Self::ALL
            .into_iter()
            .find(|class| class.as_str() == text)
            .ok_or(UnknownName { what: "data class", expected: "local, private or external" })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    Aggregate,
    Identifying,
    Restricted,
    Secret,
}

impl Sensitivity {
    pub const ALL: [Self; 4] = [Self::Aggregate, Self::Identifying, Self::Restricted, Self::Secret];
    pub const HIGHEST_CEILING: Self = Self::Restricted;

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aggregate => "aggregate",
            Self::Identifying => "identifying",
            Self::Restricted => "restricted",
            Self::Secret => "secret",
        }
    }
}

impl fmt::Display for Sensitivity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for Sensitivity {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, UnknownName> {
        Self::ALL.into_iter().find(|label| label.as_str() == text).ok_or(UnknownName {
            what: "sensitivity",
            expected: "aggregate, identifying, restricted or secret",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{DataClass, Sensitivity};

    #[test]
    fn the_classes_are_ordered_from_the_operator_outwards() {
        assert!(DataClass::Local < DataClass::Private);
        assert!(DataClass::Private < DataClass::External);
    }

    #[test]
    fn the_labels_are_ordered_from_harmless_to_forbidden() {
        let mut sorted = Sensitivity::ALL;
        sorted.sort();
        assert_eq!(sorted, Sensitivity::ALL);
        assert!(Sensitivity::Aggregate < Sensitivity::Secret);
    }

    #[test]
    fn the_default_ceilings_follow_the_decision_record() {
        assert_eq!(DataClass::Local.default_ceiling(), Sensitivity::Restricted);
        assert_eq!(DataClass::Private.default_ceiling(), Sensitivity::Restricted);
        assert_eq!(DataClass::External.default_ceiling(), Sensitivity::Aggregate);
    }

    #[test]
    fn names_round_trip_through_text_and_serde() {
        for class in DataClass::ALL {
            assert_eq!(class.to_string().parse::<DataClass>(), Ok(class));
            let json = serde_json::to_string(&class).unwrap();
            assert_eq!(json, format!("\"{class}\""));
            assert_eq!(serde_json::from_str::<DataClass>(&json).unwrap(), class);
        }
        for label in Sensitivity::ALL {
            assert_eq!(label.to_string().parse::<Sensitivity>(), Ok(label));
        }
        assert!("public".parse::<DataClass>().is_err());
        assert!("top-secret".parse::<Sensitivity>().is_err());
    }

    #[test]
    fn a_fallback_may_only_stay_or_move_towards_the_operator() {
        for primary in DataClass::ALL {
            for target in DataClass::ALL {
                assert_eq!(primary.may_fall_back_to(target), target <= primary);
            }
        }
        assert!(DataClass::External.may_fall_back_to(DataClass::Local));
        assert!(!DataClass::Local.may_fall_back_to(DataClass::External));
        assert!(!DataClass::Private.may_fall_back_to(DataClass::External));
    }
}
