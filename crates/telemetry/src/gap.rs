use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    CounterReset,
    ClockStep,
}

impl GapReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CounterReset => "counter_reset",
            Self::ClockStep => "clock_step",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::GapReason;

    #[test]
    fn names_match_the_serialized_form() {
        for reason in [GapReason::CounterReset, GapReason::ClockStep] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), format!("\"{}\"", reason.as_str()));
        }
    }
}
