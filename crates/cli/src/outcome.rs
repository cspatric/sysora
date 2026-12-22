use std::process::ExitCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failure,
    Exhausting,
    Interrupted,
    Escalated,
    Unverified,
    NoFix,
}

const EXHAUSTING_EXIT_CODE: u8 = 3;
const INTERRUPTED_EXIT_CODE: u8 = 130;
const ESCALATED_EXIT_CODE: u8 = 3;
const UNVERIFIED_EXIT_CODE: u8 = 4;
const NO_FIX_EXIT_CODE: u8 = 5;

impl Outcome {
    pub fn from_success(success: bool) -> Self {
        if success { Self::Success } else { Self::Failure }
    }

    pub fn exit_code(self) -> ExitCode {
        match self {
            Self::Success => ExitCode::SUCCESS,
            Self::Failure => ExitCode::FAILURE,
            Self::Exhausting => ExitCode::from(EXHAUSTING_EXIT_CODE),
            Self::Interrupted => ExitCode::from(INTERRUPTED_EXIT_CODE),
            Self::Escalated => ExitCode::from(ESCALATED_EXIT_CODE),
            Self::Unverified => ExitCode::from(UNVERIFIED_EXIT_CODE),
            Self::NoFix => ExitCode::from(NO_FIX_EXIT_CODE),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use super::Outcome;

    #[test]
    fn success_maps_to_a_zero_exit() {
        assert_eq!(Outcome::from_success(true), Outcome::Success);
        assert_eq!(
            format!("{:?}", Outcome::Success.exit_code()),
            format!("{:?}", ExitCode::SUCCESS)
        );
    }

    #[test]
    fn an_interrupted_command_exits_like_a_shell_that_was_interrupted() {
        assert_eq!(
            format!("{:?}", Outcome::Interrupted.exit_code()),
            format!("{:?}", ExitCode::from(130))
        );
    }

    #[test]
    fn a_forecast_that_reaches_its_limit_exits_with_three() {
        assert_eq!(
            format!("{:?}", Outcome::Exhausting.exit_code()),
            format!("{:?}", ExitCode::from(3))
        );
    }

    #[test]
    fn an_escalation_exits_with_three() {
        assert_eq!(
            format!("{:?}", Outcome::Escalated.exit_code()),
            format!("{:?}", ExitCode::from(3))
        );
    }

    #[test]
    fn a_patch_that_is_not_verified_and_a_missing_patch_have_exit_codes_of_their_own() {
        assert_eq!(
            format!("{:?}", Outcome::Unverified.exit_code()),
            format!("{:?}", ExitCode::from(4))
        );
        assert_eq!(format!("{:?}", Outcome::NoFix.exit_code()), format!("{:?}", ExitCode::from(5)));
    }

    #[test]
    fn failure_maps_to_a_non_zero_exit() {
        assert_eq!(Outcome::from_success(false), Outcome::Failure);
        assert_eq!(
            format!("{:?}", Outcome::Failure.exit_code()),
            format!("{:?}", ExitCode::FAILURE)
        );
    }
}
