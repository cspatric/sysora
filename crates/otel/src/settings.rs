use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_provider_http::{check_url, is_loopback_host};
use sysora_redact::{EgressPolicy, Rule, Verdict};
use sysora_secret::{Resolver, SecretRef};

use crate::error::OtelError;

pub const MAX_QUEUE: usize = 100_000;
pub const MAX_BATCH: usize = 1000;
pub const MAX_RESOURCE_ATTRIBUTES: usize = 16;
pub const MAX_ALLOW: usize = 32;
pub const MAX_RETRIES: u32 = 5;
const MAX_URL_BYTES: usize = 2048;

fn default_service() -> String {
    "sysora-hub".to_owned()
}

fn default_queue() -> usize {
    2048
}

fn default_batch() -> usize {
    200
}

fn default_flush() -> Duration {
    Duration::from_secs(5)
}

fn default_timeout() -> Duration {
    Duration::from_secs(10)
}

fn default_retries() -> u32 {
    3
}

fn default_backoff() -> Duration {
    Duration::from_secs(1)
}

fn all_signals() -> Vec<Signal> {
    vec![Signal::Findings, Signal::Incidents, Signal::Metrics]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Findings,
    Incidents,
    Metrics,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OtelSettings {
    pub endpoint: String,
    pub allow: Vec<String>,
    #[serde(default)]
    pub token_ref: Option<SecretRef>,
    #[serde(default)]
    pub token_header: Option<String>,
    #[serde(default = "default_service")]
    pub service_name: String,
    #[serde(default)]
    pub resource: BTreeMap<String, String>,
    #[serde(default = "default_queue")]
    pub queue: usize,
    #[serde(default = "default_batch")]
    pub batch: usize,
    #[serde(default = "default_flush", with = "sysora_telemetry::duration::text")]
    pub flush_interval: Duration,
    #[serde(default = "default_timeout", with = "sysora_telemetry::duration::text")]
    pub timeout: Duration,
    #[serde(default = "default_retries")]
    pub retries: u32,
    #[serde(default = "default_backoff", with = "sysora_telemetry::duration::text")]
    pub retry_backoff: Duration,
    #[serde(default = "all_signals")]
    pub signals: Vec<Signal>,
    #[serde(default)]
    pub dry_run: bool,
}

fn problem(message: &str) -> OtelError {
    OtelError::Settings(message.to_owned())
}

pub(crate) fn policy_of(rules: &[String]) -> Result<EgressPolicy, String> {
    let parsed = rules
        .iter()
        .map(|text| Rule::from_str(text).map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(EgressPolicy::new(false, parsed))
}

pub(crate) fn check_destination(url: &str, policy: &EgressPolicy) -> Result<(), &'static str> {
    if url.len() > MAX_URL_BYTES {
        return Err("the endpoint is too long");
    }
    check_url(url, false)
        .map_err(|_| "the endpoint is not valid or holds a user name, query or fragment")?;
    let (scheme, rest) = url.split_once("://").ok_or("the endpoint has no scheme")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let bracketed = authority.strip_prefix('[');
    let host = match bracketed {
        Some(inside) => inside.split(']').next().unwrap_or_default(),
        None => authority.rsplit_once(':').map_or(authority, |(host, _)| host),
    };
    let secure = match scheme {
        "https" => true,
        "http" => false,
        _ => return Err("the endpoint must start with https://"),
    };
    if !secure && !is_loopback_host(host) {
        return Err("plain http is allowed only to this machine, use https://");
    }
    let has_port = match bracketed {
        Some(inside) => inside.split_once(']').is_some_and(|(_, after)| after.starts_with(':')),
        None => authority.contains(':'),
    };
    let target = if has_port {
        authority.to_owned()
    } else {
        format!("{authority}:{}", if secure { 443 } else { 80 })
    };
    match policy.check_text(&target) {
        Ok(Verdict::Allowed(_)) => Ok(()),
        _ => Err("the endpoint is not in the allowlist"),
    }
}

fn name_ok(text: &str, upper: bool) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text.starts_with(|c: char| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || (upper && c.is_ascii_uppercase())
        })
        && text.chars().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || (upper && c.is_ascii_uppercase())
                || matches!(c, '.' | '_' | '-')
        })
}

impl OtelSettings {
    pub fn from_table(table: &toml::Table) -> Result<Self, OtelError> {
        let settings: Self = table
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| OtelError::Settings(error.to_string()))?;
        settings.validate_structure()?;
        Ok(settings)
    }

    pub fn validate_structure(&self) -> Result<(), OtelError> {
        if self.allow.is_empty() || self.allow.len() > MAX_ALLOW {
            return Err(problem("allow must list the collector destinations, at most 32"));
        }
        let policy = policy_of(&self.allow).map_err(OtelError::Settings)?;
        check_destination(&self.endpoint, &policy).map_err(problem)?;
        if !(1..=MAX_QUEUE).contains(&self.queue) {
            return Err(problem("queue must be between 1 and 100000"));
        }
        if !(1..=MAX_BATCH.min(self.queue)).contains(&self.batch) {
            return Err(problem("batch must be between 1 and 1000 and not above queue"));
        }
        if !(Duration::from_millis(500)..=Duration::from_secs(60)).contains(&self.flush_interval) {
            return Err(problem("flush_interval must be between 500ms and 60s"));
        }
        if !(Duration::from_secs(1)..=Duration::from_secs(60)).contains(&self.timeout) {
            return Err(problem("timeout must be between 1s and 60s"));
        }
        let distinct = self
            .signals
            .iter()
            .enumerate()
            .all(|(at, signal)| !self.signals[..at].contains(signal));
        if self.signals.is_empty() || !distinct {
            return Err(problem(
                "signals lists each of findings, incidents and metrics at most once, and at least one",
            ));
        }
        if self.retries > MAX_RETRIES {
            return Err(problem("retries must be at most 5"));
        }
        if !(Duration::from_millis(10)..=Duration::from_secs(30)).contains(&self.retry_backoff) {
            return Err(problem("retry_backoff must be between 10ms and 30s"));
        }
        if !name_ok(&self.service_name, true) {
            return Err(problem(
                "service_name is 1 to 64 letters, digits, dots, dashes or underscores",
            ));
        }
        if self.resource.len() > MAX_RESOURCE_ATTRIBUTES
            || self.resource.iter().any(|(key, value)| {
                !name_ok(key, false)
                    || key == "service.name"
                    || value.is_empty()
                    || value.chars().count() > 128
                    || value.chars().any(char::is_control)
            })
        {
            return Err(problem(
                "resource holds at most 16 attributes with lower case dotted keys, values of 1 to 128 characters, and never service.name",
            ));
        }
        match (&self.token_ref, &self.token_header) {
            (None, Some(_)) => return Err(problem("token_header needs token_ref")),
            (_, Some(header)) if !name_ok(header, false) || header.contains(['.', '_']) => {
                return Err(problem("token_header is a lower case header name"));
            }
            _ => {}
        }
        Ok(())
    }

    pub fn validate(&self, resolver: &Resolver) -> Result<(), OtelError> {
        self.validate_structure()?;
        if let Some(reference) = &self.token_ref {
            resolver.resolve(reference).map_err(|error| {
                OtelError::Settings(format!("token_ref cannot be resolved: {error}"))
            })?;
        }
        Ok(())
    }

    pub(crate) fn signal_url(&self, path: &str) -> String {
        format!("{}{path}", self.endpoint.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::time::Duration;

    use sysora_secret::Resolver;

    use super::{OtelSettings, Signal, check_destination, policy_of};

    fn parse(text: &str) -> Result<OtelSettings, String> {
        let table: toml::Table = toml::from_str(text).unwrap();
        OtelSettings::from_table(&table).map_err(|error| error.to_string())
    }

    const BASE: &str =
        "endpoint = \"https://collector.example.com:4318\"\nallow = [\"collector.example.com\"]\n";

    #[test]
    fn a_minimal_table_gets_safe_defaults_and_round_trips() {
        let settings = parse(BASE).unwrap();
        assert_eq!(settings.service_name, "sysora-hub");
        assert_eq!((settings.queue, settings.batch, settings.retries), (2048, 200, 3));
        assert_eq!(settings.flush_interval, Duration::from_secs(5));
        assert_eq!(settings.signals, [Signal::Findings, Signal::Incidents, Signal::Metrics]);
        assert!(!settings.dry_run);
        let table: toml::Table = toml::from_str(&toml::to_string(&settings).unwrap()).unwrap();
        assert_eq!(OtelSettings::from_table(&table).unwrap(), settings);
        assert_eq!(settings.signal_url("/v1/logs"), "https://collector.example.com:4318/v1/logs");
    }

    #[test]
    fn the_endpoint_and_the_allowlist_are_required_and_enforced() {
        assert!(parse("").is_err());
        assert!(parse("endpoint = \"https://collector.example.com\"\n").is_err());
        assert!(parse("allow = [\"collector.example.com\"]\n").is_err());
        assert!(parse(&format!("{BASE}surprise = 1")).is_err());
        let error =
            parse(&BASE.replace("collector.example.com\"]", "other.example.com\"]")).unwrap_err();
        assert!(error.contains("allowlist") && !error.contains("4318"), "{error}");
        let policy = policy_of(&["collector.example.com".to_owned()]).unwrap();
        for refused in [
            "http://collector.example.com/",
            "https://user:pass@collector.example.com/",
            "https://collector.example.com/?token=1",
            "https://collector.example.com/#x",
            "https://collector.example.com.evil.example/",
            "grpc://collector.example.com",
        ] {
            assert!(check_destination(refused, &policy).is_err(), "{refused}");
        }
        for accepted in [
            "https://collector.example.com",
            "https://collector.example.com:4318/otlp",
            "http://127.0.0.1:4318",
            "http://[::1]:4318",
            "http://localhost:4318",
        ] {
            assert!(check_destination(accepted, &policy).is_ok(), "{accepted}");
        }
    }

    #[test]
    fn numbers_names_and_resource_attributes_are_bounded() {
        for change in [
            "queue = 0",
            "queue = 100001",
            "queue = 10\nbatch = 11",
            "batch = 0",
            "batch = 1001\nqueue = 5000",
            "flush_interval = \"100ms\"",
            "flush_interval = \"61s\"",
            "timeout = \"500ms\"",
            "retries = 6",
            "retry_backoff = \"1ms\"",
            "service_name = \"bad name\"",
            "service_name = \"\"",
            "resource = { \"service.name\" = \"x\" }",
            "resource = { \"Bad Key\" = \"x\" }",
            "resource = { \"env\" = \"\" }",
            "token_header = \"x-key\"",
            "signals = []",
            "signals = [\"metrics\", \"metrics\"]",
            "signals = [\"traces\"]",
        ] {
            assert!(parse(&format!("{BASE}{change}\n")).is_err(), "{change}");
        }
        let many =
            (0..17).map(|index| format!("\"k{index}\" = \"v\"")).collect::<Vec<_>>().join(", ");
        assert!(parse(&format!("{BASE}resource = {{ {many} }}\n")).is_err());
        assert_eq!(
            parse(&format!("{BASE}signals = [\"incidents\"]\n")).unwrap().signals,
            [Signal::Incidents]
        );
        let fine =
            parse(&format!("{BASE}resource = {{ \"deployment.environment\" = \"prod\" }}\n"))
                .unwrap();
        assert_eq!(fine.resource["deployment.environment"], "prod");
    }

    #[test]
    fn a_token_is_a_reference_that_must_resolve_and_a_literal_is_refused() {
        assert!(parse(&format!("{BASE}token_ref = \"sk-0123456789abcdef\"\n")).is_err());
        let settings =
            parse(&format!("{BASE}token_ref = \"env:OTLP_TOKEN\"\ntoken_header = \"x-api-key\"\n"))
                .unwrap();
        let ready = Resolver::new(
            |name| (name == "OTLP_TOKEN").then(|| OsString::from("tok-0123456789abcdef")),
            0,
        );
        assert!(settings.validate(&ready).is_ok());
        let missing = Resolver::new(|_| None, 0);
        let error = settings.validate(&missing).unwrap_err().to_string();
        assert!(error.contains("token_ref"), "{error}");
        assert!(
            parse(&format!("{BASE}token_ref = \"env:OTLP_TOKEN\"\ntoken_header = \"X_Key\"\n"))
                .is_err()
        );
    }
}
