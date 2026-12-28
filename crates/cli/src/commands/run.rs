use std::path::{Path, PathBuf};

use sysora_agent::{Agent, Config, Exit, Shutdown};

use crate::{CliError, ConfigSource, Context, Outcome, logging};

pub(crate) fn execute(context: Context) -> Result<Outcome, CliError> {
    let Context { config, source } = context;
    logging::init(&config.logging)?;
    let _log_rotation = crate::logrotate::Housekeeping::from_environment();
    let shutdown = Shutdown::listen()?;
    let explicit = explicit_path(source);
    let exit = run(config, explicit, &shutdown)?;
    Ok(outcome_of(&exit))
}

#[cfg(not(feature = "uplink"))]
fn run(config: Config, explicit: Option<PathBuf>, shutdown: &Shutdown) -> Result<Exit, CliError> {
    if config.hub.enabled {
        return Err(CliError::FeatureDisabled("uplink"));
    }
    let mut agent =
        Agent::builder(config).reloader(move || reloaded(explicit.as_deref())).build()?;
    Ok(agent.run(shutdown))
}

#[cfg(feature = "uplink")]
fn run(config: Config, explicit: Option<PathBuf>, shutdown: &Shutdown) -> Result<Exit, CliError> {
    if !config.hub.enabled {
        let mut agent =
            Agent::builder(config).reloader(move || reloaded(explicit.as_deref())).build()?;
        return Ok(agent.run(shutdown));
    }
    let parts =
        sysora_uplink::start_from_config(&config.hub, &config.privacy, env!("CARGO_PKG_VERSION"))
            .map_err(|error| CliError::Hub(Box::new(error)))?;
    let built = Agent::builder(config)
        .reloader(move || reloaded(explicit.as_deref()))
        .sink(parts.sink)
        .observer(parts.vitals)
        .outbound(parts.outbound)
        .build();
    let mut agent = match built {
        Ok(agent) => agent,
        Err(error) => {
            parts.uplink.stop();
            return Err(error.into());
        }
    };
    parts.uplink.describe(agent.boot_id(), agent.resource());
    let exit = agent.run(shutdown);
    drop(agent);
    parts.uplink.stop();
    Ok(exit)
}

fn explicit_path(source: ConfigSource) -> Option<PathBuf> {
    match source {
        ConfigSource::File(path) => Some(path),
        ConfigSource::Defaults => None,
    }
}

fn reloaded(explicit: Option<&Path>) -> Result<Config, String> {
    Context::load(explicit).map(|context| context.config).map_err(|error| error.to_string())
}

fn outcome_of(exit: &Exit) -> Outcome {
    match exit {
        Exit::Signal => Outcome::Success,
        Exit::Governor(_) => Outcome::Failure,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use sysora_agent::{Exit, ExitRequest};

    use super::{explicit_path, outcome_of, reloaded};
    use crate::{ConfigSource, Outcome};

    #[test]
    fn the_reloader_reads_the_file_the_agent_started_with_each_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sysora.toml");
        fs::write(&path, "[agent]\ninterval = \"20s\"\n").unwrap();
        let first = reloaded(Some(&path)).unwrap();
        assert_eq!(first.agent.interval, Duration::from_secs(20));
        fs::write(&path, "[agent]\ninterval = \"30s\"\n").unwrap();
        assert_eq!(reloaded(Some(&path)).unwrap().agent.interval, Duration::from_secs(30));
    }

    #[test]
    fn a_file_that_does_not_parse_is_given_back_as_the_reason_and_not_as_a_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sysora.toml");
        fs::write(&path, "[agnet]\ninterval = \"20s\"\n").unwrap();
        let reason = reloaded(Some(&path)).unwrap_err();
        assert!(reason.contains("agnet"), "{reason}");
        let missing = reloaded(Some(&dir.path().join("none.toml"))).unwrap_err();
        assert!(missing.contains("none.toml"), "{missing}");
    }

    #[test]
    fn only_a_file_that_was_named_is_read_again_by_path() {
        let path = PathBuf::from("/etc/sysora/sysora.toml");
        assert_eq!(explicit_path(ConfigSource::File(path.clone())), Some(path));
        assert_eq!(explicit_path(ConfigSource::Defaults), None);
    }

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
