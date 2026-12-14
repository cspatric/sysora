use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_agent::{Config, LogFormat, SinkConfig};
use sysora_collectors::CollectorKind;
use thiserror::Error;

use crate::args::{InitArgs, SinkChoice};
use crate::locations::Locations;

const STALE_ROUNDS: u32 = 6;

#[derive(Debug, Error)]
pub enum SetupError {
    #[error("--sink-path only makes sense with --sink file or --sink both")]
    SinkPathWithoutFile,
    #[error("{option} must be an absolute path, got {}", .path.display())]
    RelativePath { option: &'static str, path: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Records {
    Stdout,
    File(PathBuf),
    Both(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Setup {
    pub interval: Duration,
    pub collectors: BTreeSet<CollectorKind>,
    pub records: Records,
    pub status: Option<PathBuf>,
    pub recorder: Option<PathBuf>,
    pub containers: Vec<String>,
    pub container_names: bool,
    pub log_level: String,
    pub log_format: LogFormat,
    pub model_budget_mb: u64,
}

impl Setup {
    pub(crate) fn defaults(locations: &Locations) -> Self {
        let base = Config::default();
        Self {
            interval: base.agent.interval,
            collectors: base.collectors.enabled,
            records: Records::Stdout,
            status: Some(locations.status_file()),
            recorder: None,
            containers: Vec::new(),
            container_names: false,
            log_level: base.logging.level,
            log_format: base.logging.format,
            model_budget_mb: base.models.memory_budget_mb,
        }
    }

    pub(crate) fn from_args(args: &InitArgs, locations: &Locations) -> Result<Self, SetupError> {
        let mut setup = Self::defaults(locations);
        if let Some(interval) = args.interval {
            setup.interval = interval;
        }
        if let Some(collectors) = &args.collectors {
            setup.collectors = collectors.iter().copied().collect();
        }
        setup.records = records_from(args, locations)?;
        if args.no_status {
            setup.status = None;
        } else if let Some(path) = &args.status_path {
            setup.status = Some(path.clone());
        }
        if args.record {
            setup.recorder =
                Some(args.record_path.clone().unwrap_or_else(|| locations.trace_file()));
        }
        if let Some(level) = &args.log_level {
            setup.log_level.clone_from(level);
        }
        if let Some(format) = args.log_format.as_deref() {
            setup.log_format = if format == "json" { LogFormat::Json } else { LogFormat::Text };
        }
        setup.validate()?;
        Ok(setup)
    }

    pub(crate) fn validate(&self) -> Result<(), SetupError> {
        let records = match &self.records {
            Records::Stdout => None,
            Records::File(path) | Records::Both(path) => Some(path),
        };
        let paths = [
            ("--sink-path", records),
            ("--status-path", self.status.as_ref()),
            ("--record-path", self.recorder.as_ref()),
        ];
        for (option, path) in paths {
            if let Some(path) = path.filter(|path| !path.is_absolute()) {
                return Err(SetupError::RelativePath { option, path: path.clone() });
            }
        }
        Ok(())
    }

    pub(crate) fn config(&self) -> Config {
        let mut config = Config::default();
        config.agent.interval = self.interval;
        config.store.stale_after = config.store.stale_after.max(self.interval * STALE_ROUNDS);
        config.collectors.enabled.clone_from(&self.collectors);
        config.collectors.cgroup.paths.clone_from(&self.containers);
        config.collectors.cgroup.names.enabled = self.container_names;
        config.sinks = sinks(&self.records);
        match &self.status {
            Some(path) => config.status.path.clone_from(path),
            None => config.status.enabled = false,
        }
        if let Some(path) = &self.recorder {
            config.recorder.enabled = true;
            config.recorder.path.clone_from(path);
        }
        config.logging.level.clone_from(&self.log_level);
        config.logging.format = self.log_format;
        config.models.memory_budget_mb = self.model_budget_mb;
        config
    }
}

fn records_from(args: &InitArgs, locations: &Locations) -> Result<Records, SetupError> {
    let path = |given: &Option<PathBuf>| given.clone().unwrap_or_else(|| locations.records_file());
    match (args.sink, &args.sink_path) {
        (None | Some(SinkChoice::Stdout), None) => Ok(Records::Stdout),
        (None | Some(SinkChoice::Stdout), Some(_)) => Err(SetupError::SinkPathWithoutFile),
        (Some(SinkChoice::File), given) => Ok(Records::File(path(given))),
        (Some(SinkChoice::Both), given) => Ok(Records::Both(path(given))),
    }
}

fn sinks(records: &Records) -> Vec<SinkConfig> {
    let file = |path: &Path| SinkConfig::File {
        path: path.to_path_buf(),
        max_bytes: 64 * 1024 * 1024,
        keep: 3,
    };
    match records {
        Records::Stdout => vec![SinkConfig::Stdout {}],
        Records::File(path) => vec![file(path)],
        Records::Both(path) => vec![SinkConfig::Stdout {}, file(path)],
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use sysora_agent::{Config, LogFormat, SinkConfig};
    use sysora_collectors::CollectorKind;

    use super::{Records, Setup, SetupError};
    use crate::args::{InitArgs, SinkChoice};
    use crate::locations::Locations;

    fn user() -> Locations {
        Locations::from_lookup(|name| (name == "HOME").then(|| PathBuf::from("/home/ana")), false)
    }

    fn root() -> Locations {
        Locations::from_lookup(|_| None, true)
    }

    #[test]
    fn the_defaults_of_a_user_only_move_the_status_file() {
        let config = Setup::defaults(&user()).config();
        let mut expected = Config::default();
        expected.status.path = PathBuf::from("/home/ana/.local/state/sysora/status.json");
        assert_eq!(config, expected);
    }

    #[test]
    fn the_defaults_of_root_are_the_stock_configuration() {
        assert_eq!(Setup::defaults(&root()).config(), Config::default());
    }

    #[test]
    fn a_longer_interval_stretches_the_staleness_window_so_the_file_stays_valid() {
        let mut setup = Setup::defaults(&root());
        setup.interval = Duration::from_secs(300);
        let config = setup.config();
        assert_eq!(config.store.stale_after, Duration::from_secs(1_800));
        assert!(config.validate().is_ok());
        setup.interval = Duration::from_secs(60);
        assert_eq!(setup.config().store.stale_after, Config::default().store.stale_after);
    }

    #[test]
    fn every_answer_lands_in_its_own_setting() {
        let setup = Setup {
            interval: Duration::from_secs(30),
            collectors: [CollectorKind::Memory, CollectorKind::Cpu].into_iter().collect(),
            records: Records::Both(PathBuf::from("/var/lib/sysora/records.jsonl")),
            status: None,
            recorder: Some(PathBuf::from("/var/lib/sysora/trace.jsonl")),
            containers: vec!["system.slice/docker-*.scope".to_owned()],
            container_names: true,
            log_level: "debug".to_owned(),
            log_format: LogFormat::Json,
            model_budget_mb: 64,
        };
        let config = setup.config();
        assert_eq!(config.agent.interval, Duration::from_secs(30));
        assert_eq!(config.collectors.enabled.len(), 2);
        assert_eq!(config.collectors.cgroup.paths, ["system.slice/docker-*.scope"]);
        assert!(config.collectors.cgroup.names.enabled);
        assert_eq!(config.sinks.len(), 2);
        assert!(matches!(config.sinks[0], SinkConfig::Stdout {}));
        assert!(matches!(&config.sinks[1], SinkConfig::File { path, .. }
            if path == &PathBuf::from("/var/lib/sysora/records.jsonl")));
        assert!(!config.status.enabled);
        assert!(config.recorder.enabled);
        assert_eq!(config.recorder.path, PathBuf::from("/var/lib/sysora/trace.jsonl"));
        assert_eq!(config.logging.level, "debug");
        assert_eq!(config.logging.format, LogFormat::Json);
        assert_eq!(config.models.memory_budget_mb, 64);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn flags_override_the_defaults_and_nothing_else() {
        let args = InitArgs {
            interval: Some(Duration::from_secs(5)),
            collectors: Some(vec![CollectorKind::Memory]),
            sink: Some(SinkChoice::File),
            record: true,
            log_level: Some("warn".to_owned()),
            log_format: Some("json".to_owned()),
            ..InitArgs::default()
        };
        let setup = Setup::from_args(&args, &user()).unwrap();
        assert_eq!(setup.interval, Duration::from_secs(5));
        assert_eq!(setup.collectors.len(), 1);
        assert_eq!(
            setup.records,
            Records::File(PathBuf::from("/home/ana/.local/state/sysora/records.jsonl"))
        );
        assert_eq!(
            setup.recorder,
            Some(PathBuf::from("/home/ana/.local/state/sysora/trace.jsonl"))
        );
        assert_eq!(setup.log_level, "warn");
        assert_eq!(setup.log_format, LogFormat::Json);
        assert_eq!(setup.status, Setup::defaults(&user()).status);
        assert!(!setup.container_names);
    }

    #[test]
    fn no_status_turns_the_status_file_off() {
        let args = InitArgs { no_status: true, ..InitArgs::default() };
        assert_eq!(Setup::from_args(&args, &user()).unwrap().status, None);
        assert!(!Setup::from_args(&args, &user()).unwrap().config().status.enabled);
    }

    #[test]
    fn a_sink_path_without_a_file_sink_is_refused() {
        let args = InitArgs {
            sink_path: Some(PathBuf::from("/tmp/records.jsonl")),
            ..InitArgs::default()
        };
        assert!(matches!(Setup::from_args(&args, &user()), Err(SetupError::SinkPathWithoutFile)));
        let args = InitArgs {
            sink: Some(SinkChoice::Stdout),
            sink_path: Some(PathBuf::from("/tmp/records.jsonl")),
            ..InitArgs::default()
        };
        assert!(matches!(Setup::from_args(&args, &user()), Err(SetupError::SinkPathWithoutFile)));
    }

    #[test]
    fn relative_paths_are_refused_with_the_name_of_the_option() {
        let args =
            InitArgs { status_path: Some(PathBuf::from("status.json")), ..InitArgs::default() };
        let error = Setup::from_args(&args, &user()).unwrap_err();
        assert_eq!(error.to_string(), "--status-path must be an absolute path, got status.json");
        let args = InitArgs {
            sink: Some(SinkChoice::File),
            sink_path: Some(PathBuf::from("out/records.jsonl")),
            ..InitArgs::default()
        };
        assert!(matches!(
            Setup::from_args(&args, &user()),
            Err(SetupError::RelativePath { option: "--sink-path", .. })
        ));
        let args = InitArgs {
            record: true,
            record_path: Some(PathBuf::from("trace.jsonl")),
            ..InitArgs::default()
        };
        assert!(matches!(
            Setup::from_args(&args, &user()),
            Err(SetupError::RelativePath { option: "--record-path", .. })
        ));
    }
}
