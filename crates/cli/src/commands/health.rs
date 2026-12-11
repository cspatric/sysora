use std::io::Write;

use sysora_agent::{Config, Liveness, StatusFile};
use sysora_telemetry::Timestamp;

use crate::{CliError, Outcome, render};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Healthy,
    Unhealthy(String),
}

pub(crate) fn judge(config: &Config, now: Timestamp) -> Verdict {
    if !config.status.enabled {
        return Verdict::Unhealthy(
            "the status file is disabled in the configuration, so health cannot be known"
                .to_owned(),
        );
    }
    let report = match StatusFile::new(&config.status.path).read() {
        Ok(report) => report,
        Err(error) => return Verdict::Unhealthy(error.to_string()),
    };
    match report.liveness(now) {
        Liveness::Alive => Verdict::Healthy,
        Liveness::Stale => Verdict::Unhealthy(format!(
            "the status file was last updated {} ago",
            render::duration(now.duration_since(report.updated_at))
        )),
        Liveness::Stopped => Verdict::Unhealthy("the agent has stopped".to_owned()),
    }
}

pub(crate) fn execute(config: &Config, err: &mut dyn Write) -> Result<Outcome, CliError> {
    match judge(config, Timestamp::now()) {
        Verdict::Healthy => Ok(Outcome::Success),
        Verdict::Unhealthy(reason) => {
            writeln!(err, "unhealthy: {reason}")?;
            Ok(Outcome::Failure)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_agent::{Agent, Config, ModelsConfig, StatusConfig};
    use sysora_host::HostPaths;
    use sysora_telemetry::Timestamp;

    use super::{Verdict, execute, judge};
    use crate::Outcome;

    fn config_in(dir: &std::path::Path) -> Config {
        Config {
            paths: HostPaths::under(dir),
            sinks: Vec::new(),
            status: StatusConfig { enabled: true, path: dir.join("status.json") },
            models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
            ..Config::default()
        }
    }

    fn written(config: &Config, at: Timestamp) -> Agent {
        let mut agent = Agent::new(config.clone()).unwrap();
        agent.tick(at);
        agent
    }

    #[test]
    fn a_fresh_status_file_is_healthy() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let now = Timestamp::from_unix_millis(1_700_000_000_000);
        written(&config, now);
        assert_eq!(judge(&config, now), Verdict::Healthy);
        assert_eq!(judge(&config, now.saturating_add(Duration::from_secs(30))), Verdict::Healthy);
    }

    #[test]
    fn an_old_status_file_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let then = Timestamp::from_unix_millis(1_700_000_000_000);
        written(&config, then);
        let verdict = judge(&config, then.saturating_add(Duration::from_secs(120)));
        assert_eq!(
            verdict,
            Verdict::Unhealthy("the status file was last updated 2m ago".to_owned())
        );
    }

    #[test]
    fn a_stopped_agent_is_unhealthy() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let now = Timestamp::from_unix_millis(1_700_000_000_000);
        let mut agent = written(&config, now);
        agent.stop();
        assert_eq!(
            judge(&config, Timestamp::now()),
            Verdict::Unhealthy("the agent has stopped".to_owned())
        );
    }

    #[test]
    fn a_missing_status_file_is_unhealthy_and_names_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let Verdict::Unhealthy(reason) = judge(&config, Timestamp::now()) else {
            panic!("expected an unhealthy verdict");
        };
        assert!(reason.contains("status.json"), "{reason}");
    }

    #[test]
    fn a_disabled_status_file_cannot_prove_health() {
        let mut config = Config::default();
        config.status.enabled = false;
        assert!(matches!(judge(&config, Timestamp::now()), Verdict::Unhealthy(_)));
    }

    #[test]
    fn the_command_is_silent_on_success_and_explains_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let mut err = Vec::new();
        assert_eq!(execute(&config, &mut err).unwrap(), Outcome::Failure);
        assert!(String::from_utf8(err).unwrap().starts_with("unhealthy: "));
        written(&config, Timestamp::now());
        let mut err = Vec::new();
        assert_eq!(execute(&config, &mut err).unwrap(), Outcome::Success);
        assert_eq!(err, Vec::<u8>::new());
    }
}
