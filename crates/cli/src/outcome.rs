use std::process::ExitCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failure,
    Exhausting,
    Interrupted,
}

const EXHAUSTING_EXIT_CODE: u8 = 3;
const INTERRUPTED_EXIT_CODE: u8 = 130;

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
    fn a_forecast_that_reaches_its_limit_has_its_own_exit_code() {
        assert_eq!(
            format!("{:?}", Outcome::Exhausting.exit_code()),
            format!("{:?}", ExitCode::from(3))
        );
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
