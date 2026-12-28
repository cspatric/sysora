use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const MIN_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_BACKOFF: Duration = Duration::from_secs(3600);
pub const MIN_STATUS_PERIOD: Duration = Duration::from_secs(10);
pub const MAX_STATUS_PERIOD: Duration = Duration::from_secs(24 * 3600);

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Redaction {
    #[default]
    Strict,
    None,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HubConfig {
    pub enabled: bool,
    pub address: String,
    pub server_name: String,
    pub identity: PathBuf,
    pub spool_dir: PathBuf,
    pub spool_max_mb: u64,
    pub spool_max_records: u64,
    pub queue_max_records: usize,
    pub batch_max_records: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub connect_timeout: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub io_timeout: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub backoff_min: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub backoff_max: Duration,
    pub redaction: Redaction,
    pub send_status: bool,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub status_period: Duration,
    pub send_cases: bool,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            address: String::new(),
            server_name: String::new(),
            identity: PathBuf::from("/var/lib/sysora/hub/identity.pem"),
            spool_dir: PathBuf::from("/var/lib/sysora/hub/spool"),
            spool_max_mb: 32,
            spool_max_records: 100_000,
            queue_max_records: 1024,
            batch_max_records: 256,
            connect_timeout: Duration::from_secs(10),
            io_timeout: Duration::from_secs(30),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(300),
            redaction: Redaction::Strict,
            send_status: false,
            status_period: Duration::from_secs(60),
            send_cases: false,
        }
    }
}

impl HubConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn host(&self) -> &str {
        let address = self.address.as_str();
        let host = address.rsplit_once(':').map_or(address, |(host, _)| host);
        host.trim_start_matches('[').trim_end_matches(']')
    }

    pub fn tls_name(&self) -> &str {
        if self.server_name.is_empty() { self.host() } else { &self.server_name }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.enabled {
            let valid_port = self
                .address
                .rsplit_once(':')
                .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok());
            if !valid_port {
                return Err("hub.address must be host:port when the Hub is enabled".to_owned());
            }
            if self.identity.as_os_str().is_empty() {
                return Err("hub.identity is empty".to_owned());
            }
            if self.spool_dir.as_os_str().is_empty() {
                return Err("hub.spool_dir is empty".to_owned());
            }
        }
        if !(1..=4096).contains(&self.spool_max_mb) {
            return Err("hub.spool_max_mb must be between 1 and 4096".to_owned());
        }
        if !(16..=10_000_000).contains(&self.spool_max_records) {
            return Err("hub.spool_max_records must be between 16 and 10000000".to_owned());
        }
        if !(16..=65_536).contains(&self.queue_max_records) {
            return Err("hub.queue_max_records must be between 16 and 65536".to_owned());
        }
        if !(1..=4096).contains(&self.batch_max_records) {
            return Err("hub.batch_max_records must be between 1 and 4096".to_owned());
        }
        for (name, value) in
            [("hub.connect_timeout", self.connect_timeout), ("hub.io_timeout", self.io_timeout)]
        {
            if !(MIN_TIMEOUT..=MAX_TIMEOUT).contains(&value) {
                return Err(format!("{name} must be between 1s and 10m"));
            }
        }
        if self.backoff_min < MIN_TIMEOUT || self.backoff_min > self.backoff_max {
            return Err(
                "hub.backoff_min must be at least 1s and not above hub.backoff_max".to_owned()
            );
        }
        if self.backoff_max > MAX_BACKOFF {
            return Err("hub.backoff_max must not exceed 1h".to_owned());
        }
        if !(MIN_STATUS_PERIOD..=MAX_STATUS_PERIOD).contains(&self.status_period) {
            return Err("hub.status_period must be between 10s and 24h".to_owned());
        }
        Ok(())
    }

    pub fn sends_detail(&self) -> bool {
        self.enabled && (self.send_status || self.send_cases)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{HubConfig, Redaction};
    use crate::Config;

    fn enabled() -> HubConfig {
        HubConfig {
            enabled: true,
            address: "hub.example.com:7443".to_owned(),
            ..HubConfig::default()
        }
    }

    #[test]
    fn the_default_is_disabled_and_valid() {
        let config = HubConfig::default();
        assert!(!config.enabled);
        assert!(config.is_default());
        assert!(config.validate().is_ok());
    }

    #[test]
    fn a_default_hub_section_is_not_written_back() {
        let text = Config::default().to_toml().unwrap();
        assert!(!text.contains("[hub]"));
    }

    #[test]
    fn a_changed_hub_section_round_trips() {
        let hub = HubConfig {
            redaction: Redaction::None,
            backoff_max: Duration::from_secs(120),
            ..enabled()
        };
        let config = Config { hub, ..Config::default() };
        let text = config.to_toml().unwrap();
        assert!(text.contains("[hub]"));
        assert_eq!(Config::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn unknown_hub_keys_are_rejected() {
        let error = Config::from_toml("[hub]\nenabled = true\nsecret = \"x\"\n").unwrap_err();
        assert!(error.to_string().contains("secret"));
    }

    #[test]
    fn an_enabled_hub_needs_an_address_with_a_port() {
        for address in ["", "hub.example.com", ":7443", "hub.example.com:port", "hub:99999"] {
            let config = HubConfig { address: address.to_owned(), ..enabled() };
            assert!(config.validate().is_err(), "{address}");
        }
        assert!(enabled().validate().is_ok());
    }

    #[test]
    fn a_disabled_hub_does_not_need_an_address() {
        assert!(HubConfig { enabled: false, ..HubConfig::default() }.validate().is_ok());
    }

    #[test]
    fn numeric_bounds_are_enforced() {
        let cases = [
            HubConfig { spool_max_mb: 0, ..enabled() },
            HubConfig { spool_max_mb: 5000, ..enabled() },
            HubConfig { spool_max_records: 1, ..enabled() },
            HubConfig { queue_max_records: 1, ..enabled() },
            HubConfig { batch_max_records: 0, ..enabled() },
            HubConfig { batch_max_records: 5000, ..enabled() },
            HubConfig { connect_timeout: Duration::from_millis(10), ..enabled() },
            HubConfig { io_timeout: Duration::from_secs(3600), ..enabled() },
            HubConfig {
                backoff_min: Duration::from_secs(10),
                backoff_max: Duration::from_secs(5),
                ..enabled()
            },
            HubConfig { backoff_max: Duration::from_secs(7200), ..enabled() },
            HubConfig { status_period: Duration::from_secs(9), ..enabled() },
            HubConfig { status_period: Duration::from_secs(25 * 3600), ..enabled() },
        ];
        for case in cases {
            assert!(case.validate().is_err(), "{case:?}");
        }
    }

    #[test]
    fn the_status_and_case_producers_are_off_by_default_and_only_count_when_the_hub_is_on() {
        let config = HubConfig::default();
        assert!(!config.send_status && !config.send_cases);
        assert_eq!(config.status_period, Duration::from_secs(60));
        assert!(!config.sends_detail());
        assert!(!HubConfig { send_status: true, ..HubConfig::default() }.sends_detail());
        assert!(HubConfig { send_status: true, ..enabled() }.sends_detail());
        assert!(HubConfig { send_cases: true, ..enabled() }.sends_detail());
    }

    #[test]
    fn the_status_period_floor_and_ceiling_are_inclusive() {
        for period in [Duration::from_secs(10), Duration::from_secs(24 * 3600)] {
            assert!(HubConfig { status_period: period, ..enabled() }.validate().is_ok());
        }
    }

    #[test]
    fn a_producer_section_round_trips_and_is_written_back() {
        let hub = HubConfig {
            send_status: true,
            send_cases: true,
            status_period: Duration::from_secs(120),
            ..enabled()
        };
        let privacy = sysora_redact::PrivacySettings {
            allowed_destinations: vec!["hub.example.com:7443".to_owned()],
            ..sysora_redact::PrivacySettings::default()
        };
        let config = Config { hub, privacy, ..Config::default() };
        let text = config.to_toml().unwrap();
        assert!(text.contains("send_status = true"));
        assert_eq!(Config::from_toml(&text).unwrap(), config);
    }

    #[test]
    fn the_tls_name_defaults_to_the_host_of_the_address() {
        assert_eq!(enabled().tls_name(), "hub.example.com");
        let v6 = HubConfig { address: "[2001:db8::1]:7443".to_owned(), ..enabled() };
        assert_eq!(v6.tls_name(), "2001:db8::1");
        let named = HubConfig { server_name: "hub.internal".to_owned(), ..enabled() };
        assert_eq!(named.tls_name(), "hub.internal");
    }

    #[test]
    fn an_invalid_hub_section_fails_the_whole_configuration() {
        let error = Config::from_toml("[hub]\nenabled = true\n").unwrap_err();
        assert!(error.to_string().contains("hub.address"));
    }
}
