use std::process::ExitCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failure,
}

impl Outcome {
    pub fn from_success(success: bool) -> Self {
        if success { Self::Success } else { Self::Failure }
    }

    pub fn exit_code(self) -> ExitCode {
        match self {
            Self::Success => ExitCode::SUCCESS,
            Self::Failure => ExitCode::FAILURE,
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
    fn failure_maps_to_a_non_zero_exit() {
        assert_eq!(Outcome::from_success(false), Outcome::Failure);
        assert_eq!(
            format!("{:?}", Outcome::Failure.exit_code()),
            format!("{:?}", ExitCode::FAILURE)
        );
    }
}
