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
}

impl Default for HubSettings {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("/var/lib/sysora-hub"),
            listen: "0.0.0.0:7443".to_owned(),
            server_names: vec!["localhost".to_owned()],
            api_listen: "unix:/run/sysora-hub/api.sock".to_owned(),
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
                "api_listen tcp ({kind}) is refused: the read API is served on a Unix socket only, \
                 TCP with TLS client authentication is not built"
            )));
        }
        Err(HubError::Config("api_listen must start with `unix:`".to_owned()))
    }

    pub fn validate(&self) -> Result<(), HubError> {
        self.listen_address()?;
        self.api()?;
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
}
