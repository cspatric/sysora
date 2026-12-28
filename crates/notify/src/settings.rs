use std::collections::HashSet;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_provider_http::{check_url, is_loopback_host};
use sysora_redact::{EgressPolicy, Rule, Verdict};
use sysora_secret::{Resolver, SecretRef};

use crate::error::NotifyError;
use crate::event::Level;

pub const MAX_CHANNELS: usize = 16;
pub const MAX_ALLOW: usize = 32;
pub const MAX_TENANTS: usize = 64;
pub const MAX_QUEUE: usize = 10_000;
pub const MAX_RETRIES: u32 = 5;
pub const MAX_RATE: u32 = 600;
pub const MAX_URL_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Webhook,
    Slack,
    Teams,
    Pagerduty,
}

impl ChannelKind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Webhook => "webhook",
            Self::Slack => "slack",
            Self::Teams => "teams",
            Self::Pagerduty => "pagerduty",
        }
    }
}

fn default_queue() -> usize {
    256
}

fn default_level() -> Level {
    Level::Warning
}

fn default_rate() -> u32 {
    30
}

fn default_retries() -> u32 {
    3
}

fn default_timeout() -> Duration {
    Duration::from_secs(10)
}

fn default_backoff() -> Duration {
    Duration::from_secs(1)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotifySettings {
    pub queue: usize,
    pub channels: Vec<ChannelSettings>,
}

impl Default for NotifySettings {
    fn default() -> Self {
        Self { queue: default_queue(), channels: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSettings {
    pub name: String,
    pub kind: ChannelKind,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub url_ref: Option<SecretRef>,
    #[serde(default)]
    pub token_ref: Option<SecretRef>,
    #[serde(default)]
    pub routing_key_ref: Option<SecretRef>,
    pub allow: Vec<String>,
    #[serde(default = "default_level")]
    pub min_severity: Level,
    #[serde(default)]
    pub tenants: Vec<String>,
    #[serde(default = "default_rate")]
    pub rate_per_minute: u32,
    #[serde(default = "default_retries")]
    pub retries: u32,
    #[serde(default = "default_timeout", with = "sysora_telemetry::duration::text")]
    pub timeout: Duration,
    #[serde(default = "default_backoff", with = "sysora_telemetry::duration::text")]
    pub retry_backoff: Duration,
    #[serde(default)]
    pub dry_run: bool,
}

fn problem(channel: &str, message: &str) -> NotifyError {
    NotifyError::Settings(format!("channel `{channel}`: {message}"))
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
        return Err("the URL is too long");
    }
    check_url(url, false)
        .map_err(|_| "the URL is not valid or holds a user name, query or fragment")?;
    let (scheme, rest) = url.split_once("://").ok_or("the URL has no scheme")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(inside) => inside.split(']').next().unwrap_or_default(),
        None => authority.rsplit_once(':').map_or(authority, |(host, _)| host),
    };
    let secure = match scheme {
        "https" => true,
        "http" => false,
        _ => return Err("the URL must start with https://"),
    };
    if !secure && !is_loopback_host(host) {
        return Err("plain http is allowed only to this machine, use https://");
    }
    let has_port = match authority.strip_prefix('[') {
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
        _ => Err("the destination is not in the allowlist of the channel"),
    }
}

impl NotifySettings {
    pub fn from_table(table: &toml::Table) -> Result<Self, NotifyError> {
        let settings: Self = table
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| NotifyError::Settings(error.to_string()))?;
        settings.validate_structure()?;
        Ok(settings)
    }

    pub fn validate_structure(&self) -> Result<(), NotifyError> {
        if !(1..=MAX_QUEUE).contains(&self.queue) {
            return Err(NotifyError::Settings(format!("queue must be between 1 and {MAX_QUEUE}")));
        }
        if self.channels.len() > MAX_CHANNELS {
            return Err(NotifyError::Settings(format!("at most {MAX_CHANNELS} channels")));
        }
        let mut names = HashSet::new();
        for channel in &self.channels {
            channel.validate_structure()?;
            if !names.insert(channel.name.as_str()) {
                return Err(problem(&channel.name, "the name is used twice"));
            }
        }
        Ok(())
    }

    pub fn validate(&self, resolver: &Resolver) -> Result<(), NotifyError> {
        self.validate_structure()?;
        for channel in &self.channels {
            channel.validate_secrets(resolver)?;
        }
        Ok(())
    }
}

impl ChannelSettings {
    fn validate_structure(&self) -> Result<(), NotifyError> {
        let name = self.name.as_str();
        let valid_name = !name.is_empty()
            && name.len() <= 32
            && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'));
        if !valid_name {
            return Err(problem(
                name,
                "the name is 1 to 32 characters: lower case letters, digits, dash and underscore",
            ));
        }
        match (&self.url, &self.url_ref) {
            (Some(_), Some(_)) => return Err(problem(name, "set url or url_ref, not both")),
            (None, None) => return Err(problem(name, "url or url_ref is required")),
            _ => {}
        }
        if self.allow.is_empty() || self.allow.len() > MAX_ALLOW {
            return Err(problem(
                name,
                "allow must list the destinations this channel may reach, at most 32",
            ));
        }
        let policy = policy_of(&self.allow).map_err(|error| problem(name, &error))?;
        if let Some(url) = &self.url {
            check_destination(url, &policy).map_err(|reason| problem(name, reason))?;
        }
        match self.kind {
            ChannelKind::Pagerduty => {
                if self.routing_key_ref.is_none() {
                    return Err(problem(name, "pagerduty needs routing_key_ref"));
                }
                if self.token_ref.is_some() {
                    return Err(problem(name, "pagerduty does not use token_ref"));
                }
            }
            ChannelKind::Webhook => {
                if self.routing_key_ref.is_some() {
                    return Err(problem(name, "routing_key_ref is only for pagerduty"));
                }
            }
            ChannelKind::Slack | ChannelKind::Teams => {
                if self.url.is_some() {
                    return Err(problem(
                        name,
                        "the webhook URL of a slack or teams channel is a credential: use url_ref",
                    ));
                }
                if self.routing_key_ref.is_some() || self.token_ref.is_some() {
                    return Err(problem(
                        name,
                        "slack and teams carry their secret in the webhook URL: use url_ref",
                    ));
                }
            }
        }
        if self.tenants.len() > MAX_TENANTS
            || self.tenants.iter().any(|tenant| tenant.is_empty() || tenant.len() > 64)
        {
            return Err(problem(name, "tenants lists at most 64 non-empty tenant names"));
        }
        if !(1..=MAX_RATE).contains(&self.rate_per_minute) {
            return Err(problem(name, "rate_per_minute must be between 1 and 600"));
        }
        if self.retries > MAX_RETRIES {
            return Err(problem(name, "retries must be at most 5"));
        }
        if !(Duration::from_secs(1)..=Duration::from_secs(60)).contains(&self.timeout) {
            return Err(problem(name, "timeout must be between 1s and 60s"));
        }
        if !(Duration::from_millis(10)..=Duration::from_secs(30)).contains(&self.retry_backoff) {
            return Err(problem(name, "retry_backoff must be between 10ms and 30s"));
        }
        Ok(())
    }

    fn validate_secrets(&self, resolver: &Resolver) -> Result<(), NotifyError> {
        let name = self.name.as_str();
        for (label, reference) in [
            ("url_ref", &self.url_ref),
            ("token_ref", &self.token_ref),
            ("routing_key_ref", &self.routing_key_ref),
        ] {
            let Some(reference) = reference else { continue };
            let secret = resolver
                .resolve(reference)
                .map_err(|error| problem(name, &format!("{label} cannot be resolved: {error}")))?;
            if label == "url_ref" {
                let policy = policy_of(&self.allow).map_err(|error| problem(name, &error))?;
                let text = secret
                    .expose_text()
                    .ok_or_else(|| problem(name, "url_ref does not resolve to text"))?;
                check_destination(text, &policy).map_err(|reason| problem(name, reason))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use sysora_secret::Resolver;

    use super::{ChannelKind, NotifySettings, check_destination, policy_of};

    fn parse(text: &str) -> Result<NotifySettings, String> {
        let table: toml::Table = toml::from_str(text).unwrap();
        NotifySettings::from_table(&table).map_err(|error| error.to_string())
    }

    fn resolver() -> Resolver {
        Resolver::new(
            |name| match name {
                "HOOK_URL" => {
                    Some(OsString::from("https://hooks.example.com/services/T0/B0/x1y2z3"))
                }
                "BAD_URL" => {
                    Some(OsString::from("https://elsewhere.example.net/services/T0/B0/x1y2z3"))
                }
                "TOKEN" => Some(OsString::from("tok-0123456789abcdef")),
                _ => None,
            },
            0,
        )
    }

    const SLACK: &str = r#"
[[channels]]
name = "ops"
kind = "slack"
url_ref = "env:HOOK_URL"
allow = ["hooks.example.com"]
"#;

    #[test]
    fn a_minimal_channel_gets_safe_defaults() {
        let settings = parse(SLACK).unwrap();
        let channel = &settings.channels[0];
        assert_eq!(channel.kind, ChannelKind::Slack);
        assert_eq!(channel.min_severity.as_str(), "warning");
        assert_eq!((channel.rate_per_minute, channel.retries), (30, 3));
        assert!(!channel.dry_run);
        assert_eq!(settings.queue, 256);
        assert!(settings.validate(&resolver()).is_ok());
    }

    #[test]
    fn unknown_keys_and_literal_secrets_are_refused() {
        assert!(parse("surprise = 1").is_err());
        assert!(parse(&format!("{SLACK}surprise = 1")).is_err());
        let literal = r#"
[[channels]]
name = "hook"
kind = "webhook"
url = "https://hooks.example.com/x"
token_ref = "tok-0123456789abcdef"
allow = ["hooks.example.com"]
"#;
        assert!(parse(literal).is_err());
        let command = literal.replace("tok-0123456789abcdef", "command:cat /etc/passwd");
        assert!(parse(&command).is_err());
    }

    #[test]
    fn a_destination_outside_the_allowlist_is_refused_at_validation() {
        let outside = SLACK.replace("hooks.example.com\"]", "hooks.example.org\"]");
        assert!(parse(&outside).is_ok());
        assert!(
            NotifySettings::from_table(&toml::from_str(&outside).unwrap())
                .unwrap()
                .validate(&resolver())
                .unwrap_err()
                .to_string()
                .contains("allowlist")
        );
        let literal = r#"
[[channels]]
name = "hook"
kind = "webhook"
url = "https://hooks.example.com/x"
allow = ["hooks.example.org"]
"#;
        let error = parse(literal).unwrap_err();
        assert!(error.contains("allowlist"), "{error}");
        assert!(!error.contains("hooks.example.com/x"), "{error}");
    }

    #[test]
    fn an_empty_or_missing_allowlist_is_refused() {
        assert!(parse(&SLACK.replace("allow = [\"hooks.example.com\"]", "allow = []")).is_err());
        assert!(parse(&SLACK.replace("allow = [\"hooks.example.com\"]\n", "")).is_err());
        assert!(parse(&SLACK.replace("hooks.example.com\"]", "not a host!\"]")).is_err());
    }

    #[test]
    fn plain_http_is_for_this_machine_only_and_urls_carry_no_user_or_query() {
        let policy = policy_of(&["hooks.example.com".to_owned()]).unwrap();
        assert!(check_destination("https://hooks.example.com/a", &policy).is_ok());
        assert!(check_destination("https://hooks.example.com:8443/a", &policy).is_ok());
        assert!(check_destination("http://127.0.0.1:9/a", &policy).is_ok());
        assert!(check_destination("http://localhost/a", &policy).is_ok());
        assert!(check_destination("http://[::1]:9/a", &policy).is_ok());
        for refused in [
            "http://hooks.example.com/a",
            "https://user:pass@hooks.example.com/a",
            "https://hooks.example.com/a?token=1",
            "https://hooks.example.com/a#x",
            "ftp://hooks.example.com/a",
            "hooks.example.com/a",
            "https://other.example.com/a",
            "https://hooks.example.com.evil.example/a",
            "https://evilhooks.example.com/a",
        ] {
            assert!(check_destination(refused, &policy).is_err(), "{refused}");
        }
        let with_port = policy_of(&["hooks.example.com:443".to_owned()]).unwrap();
        assert!(check_destination("https://hooks.example.com/a", &with_port).is_ok());
        assert!(check_destination("https://hooks.example.com:8443/a", &with_port).is_err());
        let wildcard = policy_of(&["*.example.com".to_owned()]).unwrap();
        assert!(check_destination("https://a.example.com/x", &wildcard).is_ok());
        assert!(check_destination("https://example.com/x", &wildcard).is_err());
    }

    #[test]
    fn each_kind_checks_the_secrets_it_needs() {
        let pagerduty = r#"
[[channels]]
name = "pd"
kind = "pagerduty"
url = "https://events.example.com/v2/enqueue"
allow = ["events.example.com"]
"#;
        assert!(parse(pagerduty).unwrap_err().contains("routing_key_ref"));
        assert!(parse(&format!("{pagerduty}routing_key_ref = \"env:TOKEN\"\n")).is_ok());
        assert!(
            parse(&format!(
                "{pagerduty}routing_key_ref = \"env:TOKEN\"\ntoken_ref = \"env:TOKEN\"\n"
            ))
            .is_err()
        );
        assert!(parse(&format!("{SLACK}token_ref = \"env:TOKEN\"\n")).is_err());
        let webhook = pagerduty.replace("pagerduty", "webhook");
        assert!(parse(&format!("{webhook}token_ref = \"env:TOKEN\"\n")).is_ok());
        assert!(parse(&format!("{webhook}routing_key_ref = \"env:TOKEN\"\n")).is_err());
        let both = format!("{SLACK}url = \"https://hooks.example.com/x\"\n");
        assert!(parse(&both).unwrap_err().contains("not both"));
        let literal_slack =
            SLACK.replace("url_ref = \"env:HOOK_URL\"", "url = \"https://hooks.example.com/x\"");
        let error = parse(&literal_slack).unwrap_err();
        assert!(error.contains("use url_ref") && !error.contains("hooks.example.com/x"), "{error}");
        assert!(parse(&literal_slack.replace("slack", "teams")).is_err());
        let neither = SLACK.replace("url_ref = \"env:HOOK_URL\"\n", "");
        assert!(parse(&neither).unwrap_err().contains("required"));
    }

    #[test]
    fn numbers_names_and_duplicates_are_bounded() {
        for change in [
            ("name = \"ops\"", "name = \"Ops\""),
            ("name = \"ops\"", "name = \"\""),
            ("allow =", "rate_per_minute = 0\nallow ="),
            ("allow =", "rate_per_minute = 601\nallow ="),
            ("allow =", "retries = 6\nallow ="),
            ("allow =", "timeout = \"500ms\"\nallow ="),
            ("allow =", "timeout = \"61s\"\nallow ="),
            ("allow =", "retry_backoff = \"1ms\"\nallow ="),
            ("allow =", "min_severity = \"fatal\"\nallow ="),
            ("allow =", "tenants = [\"\"]\nallow ="),
        ] {
            assert!(parse(&SLACK.replace(change.0, change.1)).is_err(), "{change:?}");
        }
        assert!(parse(&format!("queue = 0\n{SLACK}")).is_err());
        assert!(parse(&format!("queue = 10001\n{SLACK}")).is_err());
        assert!(parse(&format!("{SLACK}{SLACK}")).unwrap_err().contains("twice"));
        let many: String =
            (0..17).map(|index| SLACK.replace("\"ops\"", &format!("\"c{index}\""))).collect();
        assert!(parse(&many).is_err());
    }

    #[test]
    fn secrets_must_resolve_and_their_values_never_appear_in_errors() {
        let settings = parse(SLACK).unwrap();
        let none = Resolver::new(|_| None, 0);
        let error = settings.validate(&none).unwrap_err().to_string();
        assert!(error.contains("ops") && error.contains("url_ref"), "{error}");
        let bad = parse(&SLACK.replace("HOOK_URL", "BAD_URL")).unwrap();
        let error = bad.validate(&resolver()).unwrap_err().to_string();
        assert!(error.contains("allowlist"), "{error}");
        assert!(!error.contains("elsewhere.example.net") && !error.contains("x1y2z3"), "{error}");
    }

    #[test]
    fn the_defaults_round_trip() {
        let settings = NotifySettings::default();
        let text = toml::to_string(&settings).unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(NotifySettings::from_table(&table).unwrap(), settings);
        let full = parse(SLACK).unwrap();
        let table: toml::Table = toml::from_str(&toml::to_string(&full).unwrap()).unwrap();
        assert_eq!(NotifySettings::from_table(&table).unwrap(), full);
    }
}
