use sysora_agent::{Agent, Config, Shutdown};

use crate::{CliError, Outcome, logging};

pub(crate) fn execute(config: Config) -> Result<Outcome, CliError> {
    logging::init(&config.logging)?;
    let shutdown = Shutdown::listen()?;
    let mut agent = Agent::new(config)?;
    agent.run(&shutdown);
    Ok(Outcome::Success)
}
