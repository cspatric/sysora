use sysora_agent::{Config, Shutdown};

use crate::{CliError, Outcome, logging};

pub(crate) fn execute(config: Config) -> Result<Outcome, CliError> {
    logging::init(&config.logging)?;
    let shutdown = Shutdown::listen()?;
    run(config, &shutdown)?;
    Ok(Outcome::Success)
}

#[cfg(not(feature = "uplink"))]
fn run(config: Config, shutdown: &Shutdown) -> Result<(), CliError> {
    if config.hub.enabled {
        return Err(CliError::FeatureDisabled("uplink"));
    }
    let mut agent = sysora_agent::Agent::new(config)?;
    agent.run(shutdown);
    Ok(())
}

#[cfg(feature = "uplink")]
fn run(config: Config, shutdown: &Shutdown) -> Result<(), CliError> {
    if !config.hub.enabled {
        let mut agent = sysora_agent::Agent::new(config)?;
        agent.run(shutdown);
        return Ok(());
    }
    let parts = sysora_uplink::start_from_config(&config.hub, env!("CARGO_PKG_VERSION"))
        .map_err(|error| CliError::Hub(Box::new(error)))?;
    let mut agent = match sysora_agent::Agent::builder(config)
        .sink(parts.sink)
        .observer(parts.vitals)
        .build()
    {
        Ok(agent) => agent,
        Err(error) => {
            parts.uplink.stop();
            return Err(error.into());
        }
    };
    parts.uplink.describe(agent.boot_id(), agent.resource());
    agent.run(shutdown);
    drop(agent);
    parts.uplink.stop();
    Ok(())
}
