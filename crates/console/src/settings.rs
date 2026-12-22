use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use crate::error::ConsoleError;

pub const DEFAULT_LISTEN: &str = "127.0.0.1:8787";

pub const HARD_MAX_CONNECTIONS: usize = 256;
pub const HARD_MAX_PER_ADDRESS: usize = 64;
pub const HARD_MAX_UPSTREAM: usize = 4;
pub const HARD_MAX_TIMEOUT: Duration = Duration::from_secs(60);
pub const MIN_HEAD_BYTES: usize = 1024;
pub const HARD_MAX_HEAD_BYTES: usize = 64 * 1024;
pub const HARD_MAX_HOSTS_PER_PAGE: u32 = 1000;
pub const HARD_MAX_INCIDENTS_PER_PAGE: u32 = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    Unix(PathBuf),
    Loopback(SocketAddr),
}

impl Listen {
    pub fn parse(text: &str) -> Result<Self, ConsoleError> {
        let listen = if let Some(path) = text.strip_prefix("unix:") {
            Self::Unix(PathBuf::from(path))
        } else {
            let address: SocketAddr = text.parse().map_err(|_| {
                ConsoleError::Config(
                    "the listen address must be unix:/absolute/path or a loopback address with a port, such as 127.0.0.1:8787 or [::1]:8787"
                        .to_owned(),
                )
            })?;
            Self::Loopback(address)
        };
        listen.validate()?;
        Ok(listen)
    }

    pub fn validate(&self) -> Result<(), ConsoleError> {
        match self {
            Self::Unix(path) if path.is_absolute() => Ok(()),
            Self::Unix(_) => Err(ConsoleError::Config(
                "a unix: listen address needs an absolute path, such as unix:/run/sysora/console.sock"
                    .to_owned(),
            )),
            Self::Loopback(address) if address.ip().is_loopback() => Ok(()),
            Self::Loopback(address) => Err(ConsoleError::Config(format!(
                "refusing to listen on {}: the Console has no client authentication, so it only binds to a loopback address or a Unix socket; reach it from elsewhere through SSH port forwarding or a reverse proxy that authenticates",
                address.ip()
            ))),
        }
    }
}

impl fmt::Display for Listen {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unix(path) => write!(formatter, "unix:{}", path.display()),
            Self::Loopback(address) => write!(formatter, "{address}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_connections: usize,
    pub max_per_address: usize,
    pub max_upstream: usize,
    pub request_timeout: Duration,
    pub upstream_timeout: Duration,
    pub max_head_bytes: usize,
    pub hosts_per_page: u32,
    pub incidents_per_page: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 32,
            max_per_address: 8,
            max_upstream: 2,
            request_timeout: Duration::from_secs(10),
            upstream_timeout: Duration::from_secs(5),
            max_head_bytes: 8 * 1024,
            hosts_per_page: 200,
            incidents_per_page: 100,
        }
    }
}

fn within(name: &str, value: u64, low: u64, high: u64) -> Result<(), ConsoleError> {
    if value < low || value > high {
        return Err(ConsoleError::Config(format!(
            "{name} must be from {low} to {high}, not {value}"
        )));
    }
    Ok(())
}

fn timeout(name: &str, value: Duration) -> Result<(), ConsoleError> {
    if value.is_zero() || value > HARD_MAX_TIMEOUT {
        return Err(ConsoleError::Config(format!(
            "{name} must be above zero and at most {} seconds",
            HARD_MAX_TIMEOUT.as_secs()
        )));
    }
    Ok(())
}

impl Limits {
    pub fn validate(&self) -> Result<(), ConsoleError> {
        let wide = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
        within("max_connections", wide(self.max_connections), 1, wide(HARD_MAX_CONNECTIONS))?;
        within("max_per_address", wide(self.max_per_address), 1, wide(HARD_MAX_PER_ADDRESS))?;
        within("max_upstream", wide(self.max_upstream), 1, wide(HARD_MAX_UPSTREAM))?;
        within(
            "max_head_bytes",
            wide(self.max_head_bytes),
            wide(MIN_HEAD_BYTES),
            wide(HARD_MAX_HEAD_BYTES),
        )?;
        within(
            "hosts_per_page",
            u64::from(self.hosts_per_page),
            1,
            u64::from(HARD_MAX_HOSTS_PER_PAGE),
        )?;
        within(
            "incidents_per_page",
            u64::from(self.incidents_per_page),
            1,
            u64::from(HARD_MAX_INCIDENTS_PER_PAGE),
        )?;
        timeout("request_timeout", self.request_timeout)?;
        timeout("upstream_timeout", self.upstream_timeout)?;
        if self.max_per_address > self.max_connections {
            return Err(ConsoleError::Config(
                "max_per_address cannot exceed max_connections".to_owned(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleSettings {
    pub listen: Listen,
    pub limits: Limits,
}

impl ConsoleSettings {
    #[must_use]
    pub fn new(listen: Listen) -> Self {
        Self { listen, limits: Limits::default() }
    }

    pub fn validate(&self) -> Result<(), ConsoleError> {
        self.listen.validate()?;
        self.limits.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::{ConsoleSettings, DEFAULT_LISTEN, Limits, Listen};

    #[test]
    fn loopback_addresses_and_absolute_unix_paths_are_accepted() {
        assert!(matches!(Listen::parse(DEFAULT_LISTEN), Ok(Listen::Loopback(_))));
        assert!(matches!(Listen::parse("127.0.0.1:0"), Ok(Listen::Loopback(_))));
        assert!(matches!(Listen::parse("127.5.5.5:9000"), Ok(Listen::Loopback(_))));
        assert!(matches!(Listen::parse("[::1]:8787"), Ok(Listen::Loopback(_))));
        assert_eq!(
            Listen::parse("unix:/run/sysora/console.sock").unwrap(),
            Listen::Unix("/run/sysora/console.sock".into())
        );
    }

    #[test]
    fn every_other_address_is_refused_and_the_reason_names_the_missing_authentication() {
        for text in [
            "0.0.0.0:8787",
            "[::]:8787",
            "192.0.2.10:8787",
            "198.51.100.1:80",
            "[2001:db8::1]:8787",
            "[::ffff:127.0.0.1]:8787",
            "localhost:8787",
            "example.com:80",
            "8787",
            ":8787",
            "",
            "127.0.0.1",
            "unix:relative.sock",
            "unix:",
            "tcp:127.0.0.1:8787",
        ] {
            assert!(Listen::parse(text).is_err(), "{text:?}");
        }
        let message = Listen::parse("0.0.0.0:8787").unwrap_err().to_string();
        assert!(message.contains("no client authentication"), "{message}");
        assert!(message.contains("SSH port forwarding"), "{message}");
    }

    #[test]
    fn a_settings_value_built_by_hand_is_refused_on_a_public_address_too() {
        for address in ["0.0.0.0:80", "192.0.2.1:8787", "[::]:8787"] {
            let listen = Listen::Loopback(address.parse().unwrap());
            assert!(listen.validate().is_err(), "{address}");
            assert!(ConsoleSettings::new(listen).validate().is_err(), "{address}");
        }
        assert!(
            ConsoleSettings::new(Listen::Loopback("127.0.0.1:0".parse().unwrap()))
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn every_limit_refuses_zero_and_anything_above_its_ceiling() {
        assert!(Limits::default().validate().is_ok());
        let defaults = Limits::default();
        for broken in [
            Limits { max_connections: 0, ..defaults },
            Limits { max_connections: 257, ..defaults },
            Limits { max_per_address: 0, ..defaults },
            Limits { max_per_address: 65, ..defaults },
            Limits { max_per_address: 33, ..defaults },
            Limits { max_upstream: 0, ..defaults },
            Limits { max_upstream: 5, ..defaults },
            Limits { max_head_bytes: 100, ..defaults },
            Limits { max_head_bytes: 70_000, ..defaults },
            Limits { hosts_per_page: 0, ..defaults },
            Limits { hosts_per_page: 1001, ..defaults },
            Limits { incidents_per_page: 0, ..defaults },
            Limits { incidents_per_page: 501, ..defaults },
            Limits { request_timeout: std::time::Duration::ZERO, ..defaults },
            Limits { request_timeout: std::time::Duration::from_secs(61), ..defaults },
            Limits { upstream_timeout: std::time::Duration::from_secs(61), ..defaults },
        ] {
            assert!(broken.validate().is_err(), "{broken:?}");
        }
    }
}
