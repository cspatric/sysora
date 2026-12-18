use sysora_agent::{Agent, Config, Exit, Shutdown};

use crate::{CliError, Outcome, logging};

pub(crate) fn execute(config: Config) -> Result<Outcome, CliError> {
    logging::init(&config.logging)?;
    let shutdown = Shutdown::listen()?;
    let mut agent = Agent::new(config)?;
    Ok(outcome_of(&agent.run(&shutdown)))
}

fn outcome_of(exit: &Exit) -> Outcome {
    match exit {
        Exit::Signal => Outcome::Success,
        Exit::Governor(_) => Outcome::Failure,
    }
}

#[cfg(test)]
mod tests {
    use sysora_agent::{Exit, ExitRequest};

    use super::outcome_of;
    use crate::Outcome;

    #[test]
    fn a_stop_requested_by_a_signal_is_a_success() {
        assert_eq!(outcome_of(&Exit::Signal), Outcome::Success);
    }

    #[test]
    fn a_stop_requested_by_the_governor_fails_so_that_the_supervisor_restarts_the_agent() {
        let request = ExitRequest { reason: "memory stayed above the hard cap".to_owned() };
        assert_eq!(outcome_of(&Exit::Governor(request)), Outcome::Failure);
    }
}
