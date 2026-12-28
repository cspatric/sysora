use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_collectors::{CollectorsSettings, OptionalKind};
use sysora_event_engine::StoreLimits;
use sysora_host::HostPaths;
use sysora_observers::{HostCalibration, Hysteresis, LearnedEntry, ModelPolicy, ObserversConfig};
use sysora_redact::{PrivacySettings, SamplingSettings};
use sysora_trust::TrustSettings;

use crate::history::MINIMUM_SAVE_EVERY;
use crate::{
    BaselineSettings, BudgetConfig, ConfigError, ConfigProblem, FlowConfig, HubConfig,
    ScheduleConfig, TierSettings,
};

const MINIMUM_INTERVAL: Duration = Duration::from_secs(1);
const MAX_COOLDOWN: Duration = Duration::from_secs(7 * 24 * 3_600);
const LOG_LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentSection {
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub interval: Duration,
}

impl Default for AgentSection {
    fn default() -> Self {
        Self { interval: Duration::from_secs(10) }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoreConfig {
    pub capacity_per_series: NonZeroUsize,
    pub max_series: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub stale_after: Duration,
    pub owner_quota: usize,
    pub tiers: TierSettings,
    pub baselines: BaselineSettings,
}

impl Default for StoreConfig {
    fn default() -> Self {
        let defaults = StoreLimits::default();
        Self {
            capacity_per_series: defaults.capacity_per_series,
            max_series: defaults.max_series,
            stale_after: Duration::from_secs(600),
            owner_quota: 0,
            tiers: TierSettings::default(),
            baselines: BaselineSettings::default(),
        }
    }
}

impl StoreConfig {
    pub fn limits(&self) -> StoreLimits {
        StoreLimits { capacity_per_series: self.capacity_per_series, max_series: self.max_series }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelsConfig {
    pub enabled: bool,
    pub dir: PathBuf,
    pub memory_budget_mb: u64,
    pub calibration: CalibrationMode,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub warmup: Duration,
    pub host_quantile: f64,
    pub host_margin: f64,
    pub raise_after: u32,
    pub clear_after: u32,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub cooldown: Duration,
    pub state: PathBuf,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationMode {
    #[default]
    Pack,
    Host,
}

impl ModelsConfig {
    pub fn host_calibration(&self, interval: Duration) -> Option<HostCalibration> {
        (self.calibration == CalibrationMode::Host).then_some(HostCalibration {
            warmup: self.warmup,
            quantile: self.host_quantile,
            margin: self.host_margin,
            interval,
        })
    }

    pub fn policy(&self, interval: Duration, learned: Vec<LearnedEntry>) -> ModelPolicy {
        ModelPolicy {
            hysteresis: Hysteresis::new(self.raise_after, self.clear_after),
            cooldown: self.cooldown,
            host: self.host_calibration(interval),
            learned,
        }
    }

    fn validate(&self, interval: Duration) -> Result<(), ConfigProblem> {
        if self.raise_after == 0 || self.clear_after == 0 {
            return Err(ConfigProblem::ModelPersistence);
        }
        if self.cooldown > MAX_COOLDOWN {
            return Err(ConfigProblem::ModelCooldown);
        }
        if self.calibration == CalibrationMode::Host {
            if let Some(host) = self.host_calibration(interval) {
                host.validate().map_err(ConfigProblem::ModelCalibration)?;
            }
            if self.state.as_os_str().is_empty() {
                return Err(ConfigProblem::EmptyModelState);
            }
        }
        Ok(())
    }
}

impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: PathBuf::from("/usr/share/sysora/models"),
            memory_budget_mb: 100,
            calibration: CalibrationMode::Pack,
            warmup: Duration::from_secs(24 * 3_600),
            host_quantile: 0.99,
            host_margin: 1.0,
            raise_after: 2,
            clear_after: 3,
            cooldown: Duration::ZERO,
            state: PathBuf::from("/var/lib/sysora/model-state.json"),
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SinkConfig {
    Stdout {},
    File {
        path: PathBuf,
        #[serde(default = "default_max_bytes")]
        max_bytes: u64,
        #[serde(default = "default_keep")]
        keep: u32,
    },
}

const fn default_max_bytes() -> u64 {
    64 * 1024 * 1024
}

const fn default_keep() -> u32 {
    3
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StatusConfig {
    pub enabled: bool,
    pub path: PathBuf,
}

impl Default for StatusConfig {
    fn default() -> Self {
        Self { enabled: true, path: PathBuf::from("/run/sysora/status.json") }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecorderConfig {
    pub enabled: bool,
    pub path: PathBuf,
    pub max_bytes: u64,
    pub keep: u32,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            path: PathBuf::from("/var/lib/sysora/trace.jsonl"),
            max_bytes: default_max_bytes(),
            keep: default_keep(),
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogFormat {
    #[default]
    Text,
    Json,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoggingConfig {
    pub level: String,
    pub format: LogFormat,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self { level: "info".to_owned(), format: LogFormat::Text }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub agent: AgentSection,
    pub paths: HostPaths,
    pub store: StoreConfig,
    pub collectors: CollectorsSettings,
    pub graph: sysora_graph::GraphSettings,
    pub investigation: sysora_cognition::InvestigationSettings,
    pub observers: ObserversConfig,
    pub models: ModelsConfig,
    pub sinks: Vec<SinkConfig>,
    pub status: StatusConfig,
    pub recorder: RecorderConfig,
    #[serde(skip_serializing_if = "HubConfig::is_default")]
    pub hub: HubConfig,
    pub logging: LoggingConfig,
    pub schedule: ScheduleConfig,
    pub budget: BudgetConfig,
    pub flow: FlowConfig,
    pub privacy: PrivacySettings,
    pub sampling: SamplingSettings,
    pub trust: TrustSettings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            agent: AgentSection::default(),
            paths: HostPaths::default(),
            store: StoreConfig::default(),
            collectors: CollectorsSettings::default(),
            graph: sysora_graph::GraphSettings::default(),
            investigation: sysora_cognition::InvestigationSettings::default(),
            observers: ObserversConfig::default(),
            models: ModelsConfig::default(),
            sinks: vec![SinkConfig::Stdout {}],
            status: StatusConfig::default(),
            recorder: RecorderConfig::default(),
            hub: HubConfig::default(),
            logging: LoggingConfig::default(),
            schedule: ScheduleConfig::default(),
            budget: BudgetConfig::default(),
            flow: FlowConfig::default(),
            privacy: PrivacySettings::default(),
            sampling: SamplingSettings::default(),
            trust: TrustSettings::default(),
        }
    }
}

impl Config {
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let text = fs::read_to_string(path)
            .map_err(|source| ConfigError::Read { path: path.to_path_buf(), source })?;
        Self::from_toml(&text)
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn validate(&self) -> Result<(), ConfigProblem> {
        if self.agent.interval < MINIMUM_INTERVAL {
            return Err(ConfigProblem::IntervalTooShort { minimum: MINIMUM_INTERVAL });
        }
        if self.store.max_series == 0 {
            return Err(ConfigProblem::NoSeries);
        }
        if self.store.stale_after < self.agent.interval * 3 {
            return Err(ConfigProblem::StaleTooShort);
        }
        if self.store.tiers.enabled {
            self.store.tiers.validate().map_err(|error| ConfigProblem::Tiers(error.to_string()))?;
        }
        if self.store.baselines.enabled {
            if self.store.baselines.path.as_os_str().is_empty() {
                return Err(ConfigProblem::EmptyBaselinePath);
            }
            if self.store.baselines.save_every < MINIMUM_SAVE_EVERY {
                return Err(ConfigProblem::BaselineSaveTooOften);
            }
            if !self.store.tiers.enabled {
                return Err(ConfigProblem::BaselinesNeedTiers);
            }
        }
        for sink in &self.sinks {
            if let SinkConfig::File { path, max_bytes, .. } = sink {
                if path.as_os_str().is_empty() {
                    return Err(ConfigProblem::EmptySinkPath);
                }
                if *max_bytes == 0 {
                    return Err(ConfigProblem::EmptySinkLimit);
                }
            }
        }
        if self.status.enabled && self.status.path.as_os_str().is_empty() {
            return Err(ConfigProblem::EmptyStatusPath);
        }
        if self.models.enabled && self.models.memory_budget_mb == 0 {
            return Err(ConfigProblem::NoModelBudget);
        }
        self.models.validate(self.agent.interval)?;
        if self.recorder.enabled {
            if self.recorder.path.as_os_str().is_empty() {
                return Err(ConfigProblem::EmptyRecorderPath);
            }
            if self.recorder.max_bytes == 0 {
                return Err(ConfigProblem::EmptyRecorderLimit);
            }
        }
        let names = &self.collectors.cgroup.names;
        if names.enabled {
            if names.socket.as_os_str().is_empty() {
                return Err(ConfigProblem::EmptyNamesSocket);
            }
            if names.timeout.is_zero() {
                return Err(ConfigProblem::NoNamesTimeout);
            }
        }
        self.validate_optional_collectors()?;
        self.hub.validate().map_err(ConfigProblem::Hub)?;
        self.collectors.process.validate()?;
        self.graph.validate()?;
        self.investigation.validate()?;
        if self.investigation.enabled && !(self.graph.enabled && self.collectors.process.scan) {
            return Err(ConfigProblem::InvestigationNeedsGraph);
        }
        self.collectors.cgroup.discovery.validate()?;
        if !LOG_LEVELS.contains(&self.logging.level.as_str()) {
            return Err(ConfigProblem::LogLevel(self.logging.level.clone()));
        }
        self.observers.validate()?;
        self.schedule.validate()?;
        self.budget.validate()?;
        self.flow.validate()?;
        self.privacy.validate()?;
        self.sampling.validate()?;
        self.trust.validate()?;
        self.validate_hub_egress()?;
        Ok(())
    }

    fn validate_hub_egress(&self) -> Result<(), ConfigProblem> {
        if !self.hub.sends_detail() {
            return Ok(());
        }
        let allowed = matches!(
            self.privacy.egress()?.check_text(&self.hub.address),
            Ok(sysora_redact::Verdict::Allowed(_))
        );
        if allowed {
            return Ok(());
        }
        Err(ConfigProblem::Hub(format!(
            "hub.send_status and hub.send_cases send host detail to {}, which [privacy] does not allow: list it in privacy.allowed_destinations or set privacy.external_upload = true",
            self.hub.address
        )))
    }

    fn validate_optional_collectors(&self) -> Result<(), ConfigProblem> {
        let collectors = &self.collectors;
        if collectors.optional.contains(&OptionalKind::HttpChecks) {
            collectors.http_checks.validate().map_err(|(index, error)| {
                ConfigProblem::CollectorSetting(format!(
                    "collectors.http_checks.endpoints[{index}]: {error}"
                ))
            })?;
        }
        if collectors.optional.contains(&OptionalKind::GitChanges) {
            collectors.git.validate().map_err(|message| {
                ConfigProblem::CollectorSetting(format!("collectors.git.{message}"))
            })?;
        }
        if collectors.optional.contains(&OptionalKind::SystemdUnits) {
            collectors.systemd_units.validate().map_err(|message| {
                ConfigProblem::CollectorSetting(format!("collectors.systemd_units.{message}"))
            })?;
        }
        if collectors.optional.contains(&OptionalKind::Journal) {
            collectors.journal.validate().map_err(|message| {
                ConfigProblem::CollectorSetting(format!("collectors.journal.{message}"))
            })?;
        }
        if collectors.optional.contains(&OptionalKind::KernelLog) {
            collectors.kernel_log.validate().map_err(|message| {
                ConfigProblem::CollectorSetting(format!("collectors.kernel_log.{message}"))
            })?;
        }
        if collectors.optional.contains(&OptionalKind::SockDiag) {
            collectors.sock_diag.validate().map_err(|message| {
                ConfigProblem::CollectorSetting(format!("collectors.sock_diag.{message}"))
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use super::{Config, LogFormat, SinkConfig};
    use crate::{ConfigError, ConfigProblem};

    #[test]
    fn listed_systemd_units_settings_are_validated_and_unlisted_ones_are_not() {
        let bad = "[collectors.systemd_units]\nmax_units = 0\n";
        assert!(Config::from_toml(bad).is_ok());
        let listed = format!("[collectors]\noptional = [\"systemd-units\"]\n{bad}");
        assert!(matches!(
            Config::from_toml(&listed),
            Err(ConfigError::Invalid(ConfigProblem::CollectorSetting(message)))
                if message.contains("collectors.systemd_units.max_units")
        ));
        let good = "[collectors]\noptional = [\"systemd-units\"]\n[collectors.systemd_units]\nunit_names = true\n";
        assert!(Config::from_toml(good).is_ok());
    }

    #[test]
    fn listed_journal_settings_are_validated_and_unlisted_ones_are_not() {
        let bad = "[collectors.journal]\nexecutables = [\"journalctl\"]\n";
        assert!(Config::from_toml(bad).is_ok());
        let listed = format!("[collectors]\noptional = [\"journal\"]\n{bad}");
        assert!(matches!(
            Config::from_toml(&listed),
            Err(ConfigError::Invalid(ConfigProblem::CollectorSetting(message)))
                if message.contains("collectors.journal.executables")
        ));
        let good =
            "[collectors]\noptional = [\"journal\"]\n[collectors.journal]\nunit_labels = true\n";
        assert!(Config::from_toml(good).is_ok());
    }

    #[test]
    fn a_listed_kernel_log_position_file_must_be_absolute() {
        let bad = "[collectors.kernel_log]\nposition_file = \"position\"\n";
        assert!(Config::from_toml(bad).is_ok());
        let listed = format!("[collectors]\noptional = [\"kernel-log\"]\n{bad}");
        assert!(matches!(
            Config::from_toml(&listed),
            Err(ConfigError::Invalid(ConfigProblem::CollectorSetting(message)))
                if message.contains("collectors.kernel_log.position_file")
        ));
        let good = "[collectors]\noptional = [\"kernel-log\"]\n[collectors.kernel_log]\nposition_file = \"/var/lib/sysora/kernel-log.position\"\n";
        assert!(Config::from_toml(good).is_ok());
    }

    #[test]
    fn listed_sock_diag_settings_are_validated_and_unlisted_ones_are_not() {
        let bad = "[collectors.sock_diag]\nmax_sockets = 0\n";
        assert!(Config::from_toml(bad).is_ok());
        let listed = format!("[collectors]\noptional = [\"sock-diag\"]\n{bad}");
        assert!(matches!(
            Config::from_toml(&listed),
            Err(ConfigError::Invalid(ConfigProblem::CollectorSetting(message)))
                if message.contains("collectors.sock_diag.max_sockets")
        ));
        let good = "[collectors]\noptional = [\"sock-diag\"]\n[collectors.sock_diag]\ntimeout = \"250ms\"\n";
        assert!(Config::from_toml(good).is_ok());
    }

    #[test]
    fn listed_http_checks_and_git_settings_are_validated_and_unlisted_ones_are_not() {
        let bad = "[collectors.http_checks]\nendpoints = [{ name = \"a\", url = \"http://example.com/\" }]\n[collectors.git]\nrepositories = [{ name = \"a\", path = \"rel\" }]\n";
        assert!(Config::from_toml(bad).is_ok());
        let listed = format!(
            "[collectors]
optional = [\"http-checks\"]
{bad}"
        );
        assert!(matches!(
            Config::from_toml(&listed),
            Err(ConfigError::Invalid(ConfigProblem::CollectorSetting(message))) if message.contains("http_checks")
        ));
        let git = format!("[collectors]\noptional = [\"git-changes\"]\n{bad}");
        assert!(matches!(
            Config::from_toml(&git),
            Err(ConfigError::Invalid(ConfigProblem::CollectorSetting(message))) if message.contains("git")
        ));
    }

    #[test]
    fn scan_and_discovery_limits_are_validated_at_load() {
        assert!(matches!(
            Config::from_toml("[collectors.process]\ntop_k = 0\n"),
            Err(ConfigError::Invalid(ConfigProblem::ProcessScan(_)))
        ));
        assert!(matches!(
            Config::from_toml("[collectors.cgroup.discovery]\nmax_depth = 99\n"),
            Err(ConfigError::Invalid(ConfigProblem::CgroupDiscovery(_)))
        ));
        assert!(Config::from_toml("[collectors.process]\nscan = true\ntop_k = 4\n").is_ok());
        assert!(Config::from_toml("[collectors.process]\nscna = true\n").is_err());
    }

    #[test]
    fn an_investigation_needs_the_graph_and_the_process_scan() {
        let only = "[investigation]\nenabled = true\n";
        assert!(matches!(
            Config::from_toml(only),
            Err(ConfigError::Invalid(ConfigProblem::InvestigationNeedsGraph))
        ));
        let all = "[graph]\nenabled = true\n[collectors.process]\nscan = true\n[investigation]\nenabled = true\n";
        assert!(Config::from_toml(all).is_ok());
        assert!(Config::from_toml("[investigation]\ncore_share = 0.5\n").is_err());
    }

    #[test]
    fn the_default_configuration_is_valid() {
        assert!(Config::default().validate().is_ok());
    }

    #[test]
    fn host_detail_for_the_hub_needs_the_egress_policy_to_allow_the_address() {
        let base = "[hub]\nenabled = true\naddress = \"hub.example.com:7443\"\n";
        assert!(Config::from_toml(base).is_ok());
        for key in ["send_status = true\n", "send_cases = true\n"] {
            let denied = format!("{base}{key}");
            assert!(matches!(
                Config::from_toml(&denied),
                Err(ConfigError::Invalid(ConfigProblem::Hub(message))) if message.contains("privacy.allowed_destinations")
            ));
            let listed =
                format!("{denied}[privacy]\nallowed_destinations = [\"hub.example.com:7443\"]\n");
            assert!(Config::from_toml(&listed).is_ok(), "{listed}");
            let open = format!("{denied}[privacy]\nexternal_upload = true\n");
            assert!(Config::from_toml(&open).is_ok(), "{open}");
        }
        let local = "[hub]\nenabled = true\naddress = \"127.0.0.1:7443\"\nsend_status = true\n";
        assert!(Config::from_toml(local).is_ok());
        let other = "[hub]\nenabled = true\naddress = \"hub.example.com:7443\"\nsend_status = true\n[privacy]\nallowed_destinations = [\"other.example.com\"]\n";
        assert!(Config::from_toml(other).is_err());
    }

    #[test]
    fn an_empty_document_yields_the_defaults() {
        assert_eq!(Config::from_toml("").unwrap(), Config::default());
    }

    #[test]
    fn the_default_configuration_survives_a_toml_round_trip() {
        let text = Config::default().to_toml().unwrap();
        assert_eq!(Config::from_toml(&text).unwrap(), Config::default());
    }

    #[test]
    fn sections_override_only_what_they_name() {
        let config = Config::from_toml(
            r#"
[agent]
interval = "30s"

[paths]
root = "/host/root"
sys = "/host/sys"

[store]
max_series = 100
stale_after = "5m"

[models]
enabled = false

[[sinks]]
kind = "stdout"

[[sinks]]
kind = "file"
path = "/var/lib/sysora/records.jsonl"
max_bytes = 1048576
keep = 5

[status]
path = "/tmp/sysora/status.json"

[logging]
level = "debug"
format = "json"
"#,
        )
        .unwrap();
        assert_eq!(config.agent.interval, Duration::from_secs(30));
        assert_eq!(config.paths.root(), PathBuf::from("/host/root"));
        assert_eq!(config.paths.proc(), PathBuf::from("/proc"));
        assert_eq!(config.store.max_series, 100);
        assert!(!config.models.enabled);
        assert_eq!(config.sinks.len(), 2);
        assert_eq!(
            config.sinks[1],
            SinkConfig::File {
                path: PathBuf::from("/var/lib/sysora/records.jsonl"),
                max_bytes: 1_048_576,
                keep: 5
            }
        );
        assert_eq!(config.logging.format, LogFormat::Json);
        assert_eq!(config.store.capacity_per_series.get(), 360);
    }

    #[test]
    fn unknown_keys_are_rejected_at_every_level() {
        for text in [
            "[agent]\ninterval = \"10s\"\nspeed = 1\n",
            "[agnet]\ninterval = \"10s\"\n",
            "[[sinks]]\nkind = \"stdout\"\nextra = 1\n",
            "[collectors.cpu]\nx = 1\n",
        ] {
            assert!(matches!(Config::from_toml(text), Err(ConfigError::Syntax(_))), "{text}");
        }
    }

    #[test]
    fn validation_rejects_unsafe_values() {
        let mut config = Config::default();
        config.agent.interval = Duration::from_millis(200);
        assert!(matches!(config.validate(), Err(ConfigProblem::IntervalTooShort { .. })));

        let mut config = Config::default();
        config.store.max_series = 0;
        assert!(matches!(config.validate(), Err(ConfigProblem::NoSeries)));

        let mut config = Config::default();
        config.store.stale_after = Duration::from_secs(20);
        assert!(matches!(config.validate(), Err(ConfigProblem::StaleTooShort)));

        let config = Config {
            sinks: vec![SinkConfig::File { path: PathBuf::new(), max_bytes: 1, keep: 1 }],
            ..Config::default()
        };
        assert!(matches!(config.validate(), Err(ConfigProblem::EmptySinkPath)));

        let config = Config {
            sinks: vec![SinkConfig::File { path: PathBuf::from("/x"), max_bytes: 0, keep: 1 }],
            ..Config::default()
        };
        assert!(matches!(config.validate(), Err(ConfigProblem::EmptySinkLimit)));

        let mut config = Config::default();
        config.logging.level = "loud".to_owned();
        assert!(matches!(config.validate(), Err(ConfigProblem::LogLevel(_))));

        let mut config = Config::default();
        config.models.memory_budget_mb = 0;
        assert!(matches!(config.validate(), Err(ConfigProblem::NoModelBudget)));
    }

    #[test]
    fn the_recorder_is_off_by_default_and_validated_only_when_on() {
        assert!(!Config::default().recorder.enabled);
        let mut config = Config::default();
        config.recorder.path = PathBuf::new();
        assert!(config.validate().is_ok());
        config.recorder.enabled = true;
        assert!(matches!(config.validate(), Err(ConfigProblem::EmptyRecorderPath)));
        config.recorder.path = PathBuf::from("/var/lib/sysora/trace.jsonl");
        config.recorder.max_bytes = 0;
        assert!(matches!(config.validate(), Err(ConfigProblem::EmptyRecorderLimit)));
    }

    #[test]
    fn container_names_are_off_by_default_and_validated_only_when_on() {
        assert!(!Config::default().collectors.cgroup.names.enabled);
        let mut config = Config::default();
        config.collectors.cgroup.names.socket = PathBuf::new();
        config.collectors.cgroup.names.timeout = Duration::ZERO;
        assert!(config.validate().is_ok());
        config.collectors.cgroup.names.enabled = true;
        assert!(matches!(config.validate(), Err(ConfigProblem::EmptyNamesSocket)));
        config.collectors.cgroup.names.socket = PathBuf::from("/run/docker.sock");
        assert!(matches!(config.validate(), Err(ConfigProblem::NoNamesTimeout)));
        config.collectors.cgroup.names.timeout = Duration::from_millis(500);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn a_names_table_overrides_only_what_it_names() {
        let config =
            Config::from_toml("[collectors.cgroup.names]\nenabled = true\nretry = \"1m\"\n")
                .unwrap();
        let names = &config.collectors.cgroup.names;
        assert!(names.enabled);
        assert_eq!(names.retry, Duration::from_secs(60));
        assert_eq!(names.timeout, Duration::from_millis(500));
        assert_eq!(names.socket, PathBuf::from("/var/run/docker.sock"));
        assert!(matches!(
            Config::from_toml("[collectors.cgroup.names]\nsocked = \"x\"\n"),
            Err(ConfigError::Syntax(_))
        ));
        assert!(matches!(
            Config::from_toml("[collectors.cgroup.names]\nenabled = true\ntimeout = \"0s\"\n"),
            Err(ConfigError::Invalid(ConfigProblem::NoNamesTimeout))
        ));
    }

    #[test]
    fn a_recorder_section_overrides_only_what_it_names() {
        let config = Config::from_toml("[recorder]\nenabled = true\nkeep = 7\n").unwrap();
        assert!(config.recorder.enabled);
        assert_eq!(config.recorder.keep, 7);
        assert_eq!(config.recorder.max_bytes, 64 * 1024 * 1024);
    }

    #[test]
    fn observer_rule_problems_surface_through_the_configuration() {
        let text = r#"
[[observers.threshold.rules]]
id = "broken"
description = "No limits"
metric = "x"
domain = "memory"
comparison = "above"
"#;
        assert!(matches!(
            Config::from_toml(text),
            Err(ConfigError::Invalid(ConfigProblem::Observers(_)))
        ));
    }

    #[test]
    fn a_missing_file_is_a_read_error() {
        let directory = tempfile::tempdir().unwrap();
        let result = Config::load(directory.path().join("absent.toml"));
        assert!(matches!(result, Err(ConfigError::Read { .. })));
    }

    #[test]
    fn a_file_is_loaded_and_validated() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sysora.toml");
        std::fs::write(&path, "[agent]\ninterval = \"15s\"\n").unwrap();
        assert_eq!(Config::load(&path).unwrap().agent.interval, Duration::from_secs(15));
    }
}
