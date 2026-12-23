use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::HubError;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HubSettings {
    pub data_dir: PathBuf,
    pub listen: String,
    pub server_names: Vec<String>,
    pub api_listen: String,
    pub operator_listen: String,
    pub operator_max_connections: usize,
    pub operator_max_per_address: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub operator_request_timeout: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub operator_credential_lifetime: Duration,
    pub enrollment: bool,
    pub max_connections: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub io_timeout: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub token_ttl: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub credential_lifetime: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub renewal_grace: Duration,
    pub retention_days: u32,
    pub records_per_minute: u32,
    pub max_hosts_per_tenant: u32,
    pub max_tenant_mb: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<toml::Table>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otel: Option<toml::Table>,
}

impl Default for HubSettings {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("/var/lib/sysora-hub"),
            listen: "0.0.0.0:7443".to_owned(),
            server_names: vec!["localhost".to_owned()],
            api_listen: "unix:/run/sysora-hub/api.sock".to_owned(),
            operator_listen: String::new(),
            operator_max_connections: 16,
            operator_max_per_address: 4,
            operator_request_timeout: Duration::from_secs(10),
            operator_credential_lifetime: Duration::from_secs(30 * 24 * 3600),
            enrollment: true,
            max_connections: 256,
            io_timeout: Duration::from_secs(30),
            token_ttl: Duration::from_secs(3600),
            credential_lifetime: Duration::from_secs(90 * 24 * 3600),
            renewal_grace: Duration::from_secs(24 * 3600),
            retention_days: 30,
            records_per_minute: 6000,
            max_hosts_per_tenant: 1000,
            max_tenant_mb: 1024,
            notify: None,
            otel: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiListen {
    Unix(PathBuf),
}

impl HubSettings {
    pub fn from_toml(text: &str) -> Result<Self, HubError> {
        let settings: Self =
            toml::from_str(text).map_err(|error| HubError::Config(error.to_string()))?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn load(path: &Path) -> Result<Self, HubError> {
        Self::from_toml(&std::fs::read_to_string(path)?)
    }

    pub fn listen_address(&self) -> Result<SocketAddr, HubError> {
        self.listen
            .parse()
            .map_err(|_| HubError::Config(format!("listen `{}` is not host:port", self.listen)))
    }

    pub fn operator_address(&self) -> Result<Option<SocketAddr>, HubError> {
        if self.operator_listen.is_empty() {
            return Ok(None);
        }
        self.operator_listen.parse().map(Some).map_err(|_| {
            HubError::Config(format!("operator_listen `{}` is not host:port", self.operator_listen))
        })
    }

    pub fn api(&self) -> Result<ApiListen, HubError> {
        if let Some(path) = self.api_listen.strip_prefix("unix:") {
            if path.is_empty() {
                return Err(HubError::Config("api_listen has an empty socket path".to_owned()));
            }
            return Ok(ApiListen::Unix(PathBuf::from(path)));
        }
        if let Some(address) = self.api_listen.strip_prefix("tcp:") {
            let kind = match address.parse::<SocketAddr>().map(|address| address.ip()) {
                Ok(IpAddr::V4(ip)) if ip.is_loopback() => "loopback",
                Ok(IpAddr::V6(ip)) if ip.is_loopback() => "loopback",
                _ => "non-loopback",
            };
            return Err(HubError::Config(format!(
                "api_listen tcp ({kind}) is refused: the local API is served on a Unix socket only, \
                 use operator_listen for the read-only TLS listener with client certificates"
            )));
        }
        Err(HubError::Config("api_listen must start with `unix:`".to_owned()))
    }

    pub fn validate(&self) -> Result<(), HubError> {
        self.listen_address()?;
        self.api()?;
        self.validate_operator()?;
        crate::alerts::check(self.notify.as_ref())?;
        crate::export::check(self.otel.as_ref())?;
        if self.data_dir.as_os_str().is_empty() {
            return Err(HubError::Config("data_dir is empty".to_owned()));
        }
        if self.server_names.is_empty() || self.server_names.iter().any(String::is_empty) {
            return Err(HubError::Config("server_names must list at least one name".to_owned()));
        }
        if !(1..=65_536).contains(&self.max_connections) {
            return Err(HubError::Config("max_connections must be between 1 and 65536".to_owned()));
        }
        for (name, value) in [
            ("io_timeout", self.io_timeout),
            ("token_ttl", self.token_ttl),
            ("credential_lifetime", self.credential_lifetime),
            ("renewal_grace", self.renewal_grace),
        ] {
            if value.is_zero() {
                return Err(HubError::Config(format!("{name} must not be zero")));
            }
        }
        if self.retention_days == 0
            || self.records_per_minute == 0
            || self.max_hosts_per_tenant == 0
            || self.max_tenant_mb == 0
        {
            return Err(HubError::Config(
                "retention_days, records_per_minute, max_hosts_per_tenant and max_tenant_mb must be positive".to_owned(),
            ));
        }
        Ok(())
    }
}

impl HubSettings {
    fn validate_operator(&self) -> Result<(), HubError> {
        self.operator_address()?;
        if !(1..=1024).contains(&self.operator_max_connections) {
            return Err(HubError::Config(
                "operator_max_connections must be between 1 and 1024".to_owned(),
            ));
        }
        if !(1..=self.operator_max_connections).contains(&self.operator_max_per_address) {
            return Err(HubError::Config(
                "operator_max_per_address must be between 1 and operator_max_connections"
                    .to_owned(),
            ));
        }
        if !(Duration::from_secs(1)..=Duration::from_secs(60))
            .contains(&self.operator_request_timeout)
        {
            return Err(HubError::Config(
                "operator_request_timeout must be between 1s and 60s".to_owned(),
            ));
        }
        if !(Duration::from_secs(3600)..=Duration::from_secs(366 * 24 * 3600))
            .contains(&self.operator_credential_lifetime)
        {
            return Err(HubError::Config(
                "operator_credential_lifetime must be between 1h and 366d".to_owned(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ApiListen, HubSettings};

    #[test]
    fn the_defaults_are_valid_and_survive_a_round_trip() {
        let defaults = HubSettings::default();
        assert!(defaults.validate().is_ok());
        let text = toml::to_string_pretty(&defaults).unwrap();
        assert_eq!(HubSettings::from_toml(&text).unwrap(), defaults);
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(HubSettings::from_toml("secret = 1").is_err());
    }

    #[test]
    fn the_api_defaults_to_a_unix_socket() {
        assert!(matches!(HubSettings::default().api().unwrap(), ApiListen::Unix(_)));
    }

    #[test]
    fn tcp_api_listeners_are_refused_whether_loopback_or_not() {
        for address in ["tcp:127.0.0.1:9000", "tcp:0.0.0.0:9000", "tcp:192.0.2.10:9000", "http://x"]
        {
            let settings = HubSettings { api_listen: address.to_owned(), ..HubSettings::default() };
            assert!(settings.validate().is_err(), "{address}");
        }
    }

    #[test]
    fn the_operator_listener_is_off_by_default_and_its_bounds_are_checked() {
        let defaults = HubSettings::default();
        assert_eq!(defaults.operator_address().unwrap(), None);
        let on = HubSettings::from_toml("operator_listen = \"127.0.0.1:7444\"").unwrap();
        assert_eq!(on.operator_address().unwrap().map(|address| address.port()), Some(7444));
        for text in [
            "operator_listen = \"nope\"",
            "operator_listen = \"7444\"",
            "operator_max_connections = 0",
            "operator_max_connections = 1025",
            "operator_max_per_address = 0",
            "operator_max_per_address = 17",
            "operator_request_timeout = \"500ms\"",
            "operator_request_timeout = \"61s\"",
            "operator_credential_lifetime = \"59m\"",
            "operator_credential_lifetime = \"367d\"",
        ] {
            assert!(HubSettings::from_toml(text).is_err(), "{text}");
        }
        for text in [
            "operator_max_connections = 1024\noperator_max_per_address = 1024",
            "operator_request_timeout = \"1s\"",
            "operator_request_timeout = \"60s\"",
            "operator_credential_lifetime = \"1h\"",
            "operator_credential_lifetime = \"366d\"",
        ] {
            assert!(HubSettings::from_toml(text).is_ok(), "{text}");
        }
    }

    #[test]
    fn the_refusal_of_a_tcp_api_points_to_the_operator_listener() {
        let settings =
            HubSettings { api_listen: "tcp:192.0.2.10:9000".to_owned(), ..HubSettings::default() };
        let message = settings.validate().unwrap_err().to_string();
        assert!(message.contains("operator_listen"), "{message}");
    }

    #[test]
    fn nonsense_values_are_refused() {
        for text in [
            "listen = \"nope\"",
            "max_connections = 0",
            "retention_days = 0",
            "server_names = []",
            "io_timeout = \"0s\"",
        ] {
            assert!(HubSettings::from_toml(text).is_err(), "{text}");
        }
    }

    #[cfg(not(feature = "notify"))]
    #[test]
    fn a_notify_table_is_refused_by_a_hub_built_without_notifications() {
        let error = HubSettings::from_toml("[notify]\nqueue = 10\n").unwrap_err().to_string();
        assert!(error.contains("built without notifications"), "{error}");
    }

    #[cfg(feature = "notify")]
    #[test]
    fn a_notify_table_is_validated_and_survives_a_round_trip() {
        let text = "[notify]\nqueue = 10\n\n[[notify.channels]]\nname = \"ops\"\nkind = \"webhook\"\nurl = \"https://hooks.example.com/x\"\nallow = [\"hooks.example.com\"]\n";
        let settings = HubSettings::from_toml(text).unwrap();
        assert!(settings.notify.is_some());
        let again = HubSettings::from_toml(&toml::to_string_pretty(&settings).unwrap()).unwrap();
        assert_eq!(again, settings);
        for broken in [
            "[notify]\nsurprise = 1\n",
            "[notify]\nqueue = 0\n",
            "[[notify.channels]]\nname = \"ops\"\nkind = \"webhook\"\nurl = \"https://hooks.example.com/x\"\nallow = [\"other.example.com\"]\n",
        ] {
            assert!(HubSettings::from_toml(broken).is_err(), "{broken}");
        }
    }

    #[cfg(not(feature = "otel"))]
    #[test]
    fn an_otel_table_is_refused_by_a_hub_built_without_opentelemetry() {
        let error = HubSettings::from_toml("[otel]\nendpoint = \"http://127.0.0.1:4318\"\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("built without OpenTelemetry"), "{error}");
    }

    #[cfg(feature = "otel")]
    #[test]
    fn an_otel_table_is_validated_and_survives_a_round_trip() {
        let text = "[otel]\nendpoint = \"https://collector.example.com:4318\"\nallow = [\"collector.example.com\"]\nsignals = [\"incidents\"]\n";
        let settings = HubSettings::from_toml(text).unwrap();
        assert!(settings.otel.is_some());
        let again = HubSettings::from_toml(&toml::to_string_pretty(&settings).unwrap()).unwrap();
        assert_eq!(again, settings);
        for broken in [
            "[otel]\nendpoint = \"https://collector.example.com\"\n",
            "[otel]\nendpoint = \"https://collector.example.com\"\nallow = [\"other.example.com\"]\n",
            "[otel]\nsurprise = 1\n",
        ] {
            assert!(HubSettings::from_toml(broken).is_err(), "{broken}");
        }
    }
}
