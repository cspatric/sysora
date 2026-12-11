use std::fmt;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Bytes,
    Count,
    Percent,
    Ratio,
    Seconds,
    Microseconds,
    BytesPerSecond,
    CountPerSecond,
    Cores,
}

impl Unit {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bytes => "bytes",
            Self::Count => "count",
            Self::Percent => "percent",
            Self::Ratio => "ratio",
            Self::Seconds => "seconds",
            Self::Microseconds => "microseconds",
            Self::BytesPerSecond => "bytes_per_second",
            Self::CountPerSecond => "count_per_second",
            Self::Cores => "cores",
        }
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Unit;

    #[test]
    fn display_matches_the_serialized_name() {
        for unit in [
            Unit::Bytes,
            Unit::Count,
            Unit::Percent,
            Unit::Ratio,
            Unit::Seconds,
            Unit::Microseconds,
            Unit::BytesPerSecond,
            Unit::CountPerSecond,
            Unit::Cores,
        ] {
            let serialized = serde_json::to_string(&unit).unwrap();
            assert_eq!(serialized, format!("\"{unit}\""));
        }
    }
}
