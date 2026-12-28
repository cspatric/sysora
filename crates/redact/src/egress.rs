use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use thiserror::Error;

const MAX_HOST: usize = 253;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum DestinationError {
    #[error("the destination is empty")]
    Empty,
    #[error("the destination {0:?} has no host")]
    NoHost(String),
    #[error("{0:?} is not a valid host name or address")]
    Host(String),
    #[error("{0:?} is not a valid port")]
    Port(String),
    #[error(
        "{0:?} is not a valid network, write an address and a prefix length such as 192.0.2.0/24"
    )]
    Network(String),
    #[error("{0:?} is too long")]
    TooLong(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    Host(String),
    Suffix(String),
    Address(IpAddr),
    Network { base: IpAddr, prefix: u8 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pattern: Pattern,
    port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    Local,
    Host { name: String, port: Option<u16> },
    Address { ip: IpAddr, port: Option<u16> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Local,
    Listed,
    UploadEnabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed(Reason),
    Denied,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EgressPolicy {
    external_upload: bool,
    rules: Vec<Rule>,
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn valid_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= MAX_HOST && host.split('.').all(valid_label)
}

fn parse_port(text: &str) -> Result<u16, DestinationError> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DestinationError::Port(text.to_owned()));
    }
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(DestinationError::Port(text.to_owned())),
    }
}

enum Endpoint {
    Name(String),
    Ip(IpAddr),
}

fn split_endpoint(text: &str) -> Result<(Endpoint, Option<u16>), DestinationError> {
    if let Some(rest) = text.strip_prefix('[') {
        let (inside, after) =
            rest.split_once(']').ok_or_else(|| DestinationError::Host(text.to_owned()))?;
        let ip = Ipv6Addr::from_str(inside).map_err(|_| DestinationError::Host(text.to_owned()))?;
        let port = match after.strip_prefix(':') {
            Some(port) => Some(parse_port(port)?),
            None if after.is_empty() => None,
            None => return Err(DestinationError::Host(text.to_owned())),
        };
        return Ok((Endpoint::Ip(ip.into()), port));
    }
    if let Ok(ip) = Ipv6Addr::from_str(text) {
        return Ok((Endpoint::Ip(ip.into()), None));
    }
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) => (host, Some(parse_port(port)?)),
        None => (text, None),
    };
    if let Ok(ip) = Ipv4Addr::from_str(host) {
        return Ok((Endpoint::Ip(ip.into()), port));
    }
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if !valid_host(&host) {
        return Err(DestinationError::Host(text.to_owned()));
    }
    Ok((Endpoint::Name(host), port))
}

impl Destination {
    pub fn parse(text: &str) -> Result<Self, DestinationError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(DestinationError::Empty);
        }
        if text.len() > 2048 {
            return Err(DestinationError::TooLong(text.chars().take(32).collect()));
        }
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("unix:") || lower.starts_with("file:") {
            return Ok(Self::Local);
        }
        let without_scheme = match text.split_once("://") {
            Some((scheme, rest))
                if !scheme.is_empty()
                    && scheme.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-')
                    }) =>
            {
                rest
            }
            _ => text,
        };
        let authority_end = without_scheme.find(['/', '?', '#']).unwrap_or(without_scheme.len());
        let authority = &without_scheme[..authority_end];
        let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
        if authority.is_empty() {
            return Err(DestinationError::NoHost(text.to_owned()));
        }
        let (endpoint, port) = split_endpoint(authority)?;
        Ok(match endpoint {
            Endpoint::Name(name) if name == "localhost" || name.ends_with(".localhost") => {
                Self::Local
            }
            Endpoint::Name(name) => Self::Host { name, port },
            Endpoint::Ip(ip) if ip.is_loopback() => Self::Local,
            Endpoint::Ip(ip) => Self::Address { ip, port },
        })
    }
}

fn network_contains(base: IpAddr, prefix: u8, candidate: IpAddr) -> bool {
    match (base, candidate) {
        (IpAddr::V4(base), IpAddr::V4(candidate)) => {
            let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix.min(32))) };
            u32::from(base) & mask == u32::from(candidate) & mask
        }
        (IpAddr::V6(base), IpAddr::V6(candidate)) => {
            let mask =
                if prefix == 0 { 0 } else { u128::MAX << (128 - u32::from(prefix.min(128))) };
            u128::from(base) & mask == u128::from(candidate) & mask
        }
        _ => false,
    }
}

impl Rule {
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn matches(&self, destination: &Destination) -> bool {
        let (port, hit) = match destination {
            Destination::Local => return false,
            Destination::Host { name, port } => {
                let hit = match &self.pattern {
                    Pattern::Host(host) => host == name,
                    Pattern::Suffix(suffix) => {
                        name.len() > suffix.len() + 1
                            && name.ends_with(suffix.as_str())
                            && name.as_bytes().get(name.len() - suffix.len() - 1) == Some(&b'.')
                    }
                    Pattern::Address(_) | Pattern::Network { .. } => false,
                };
                (*port, hit)
            }
            Destination::Address { ip, port } => {
                let hit = match &self.pattern {
                    Pattern::Address(address) => address == ip,
                    Pattern::Network { base, prefix } => network_contains(*base, *prefix, *ip),
                    Pattern::Host(_) | Pattern::Suffix(_) => false,
                };
                (*port, hit)
            }
        };
        hit && self.port.is_none_or(|wanted| port == Some(wanted))
    }
}

impl FromStr for Rule {
    type Err = DestinationError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.is_empty() {
            return Err(DestinationError::Empty);
        }
        if text.len() > MAX_HOST + 8 {
            return Err(DestinationError::TooLong(text.chars().take(32).collect()));
        }
        if let Some((base, prefix)) = text.split_once('/') {
            let base = base.trim_start_matches('[').trim_end_matches(']');
            let base =
                IpAddr::from_str(base).map_err(|_| DestinationError::Network(text.to_owned()))?;
            let prefix: u8 =
                prefix.parse().map_err(|_| DestinationError::Network(text.to_owned()))?;
            let limit = if base.is_ipv4() { 32 } else { 128 };
            if prefix > limit {
                return Err(DestinationError::Network(text.to_owned()));
            }
            return Ok(Self { pattern: Pattern::Network { base, prefix }, port: None });
        }
        if let Some(rest) = text.strip_prefix("*.") {
            let (host, port) = match rest.rsplit_once(':') {
                Some((host, port)) => (host, Some(parse_port(port)?)),
                None => (rest, None),
            };
            let host = host.to_ascii_lowercase();
            if !valid_host(&host) || host.contains('_') {
                return Err(DestinationError::Host(text.to_owned()));
            }
            return Ok(Self { pattern: Pattern::Suffix(host), port });
        }
        let (endpoint, port) = split_endpoint(text)?;
        let pattern = match endpoint {
            Endpoint::Name(name) => Pattern::Host(name),
            Endpoint::Ip(ip) => Pattern::Address(ip),
        };
        Ok(Self { pattern, port })
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pattern {
            Pattern::Host(host) => formatter.write_str(host)?,
            Pattern::Suffix(suffix) => write!(formatter, "*.{suffix}")?,
            Pattern::Address(IpAddr::V6(ip)) => write!(formatter, "[{ip}]")?,
            Pattern::Address(ip) => write!(formatter, "{ip}")?,
            Pattern::Network { base, prefix } => write!(formatter, "{base}/{prefix}")?,
        }
        if let Some(port) = self.port {
            write!(formatter, ":{port}")?;
        }
        Ok(())
    }
}

impl EgressPolicy {
    pub fn new(external_upload: bool, rules: Vec<Rule>) -> Self {
        Self { external_upload, rules }
    }

    pub fn closed() -> Self {
        Self::default()
    }

    pub fn external_upload(&self) -> bool {
        self.external_upload
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn check(&self, destination: &Destination) -> Verdict {
        if matches!(destination, Destination::Local) {
            return Verdict::Allowed(Reason::Local);
        }
        if self.rules.iter().any(|rule| rule.matches(destination)) {
            return Verdict::Allowed(Reason::Listed);
        }
        if self.external_upload {
            return Verdict::Allowed(Reason::UploadEnabled);
        }
        Verdict::Denied
    }

    pub fn check_text(&self, destination: &str) -> Result<Verdict, DestinationError> {
        Ok(self.check(&Destination::parse(destination)?))
    }
}

#[cfg(test)]
mod tests {
    use super::{Destination, DestinationError, EgressPolicy, Pattern, Reason, Rule, Verdict};

    fn rule(text: &str) -> Rule {
        text.parse().unwrap()
    }

    fn policy(upload: bool, rules: &[&str]) -> EgressPolicy {
        EgressPolicy::new(upload, rules.iter().map(|text| rule(text)).collect())
    }

    #[test]
    fn a_closed_policy_allows_only_local_destinations() {
        let closed = EgressPolicy::closed();
        for local in [
            "unix:/run/sysora/hub.sock",
            "http://127.0.0.1:9000",
            "localhost:80",
            "https://a.localhost/x",
            "http://[::1]:8080",
            "file:/tmp/x",
        ] {
            assert_eq!(closed.check_text(local), Ok(Verdict::Allowed(Reason::Local)), "{local}");
        }
        for remote in
            ["https://example.com", "203.0.113.5:443", "[2001:db8::1]:443", "hub.example.com"]
        {
            assert_eq!(closed.check_text(remote), Ok(Verdict::Denied), "{remote}");
        }
    }

    #[test]
    fn a_listed_host_is_allowed_and_everything_else_is_not() {
        let policy = policy(
            false,
            &[
                "hub.example.com",
                "*.example.org",
                "192.0.2.0/24",
                "[2001:db8::]/32",
                "198.51.100.7:8443",
            ],
        );
        let allowed = [
            "https://hub.example.com/v1/x",
            "https://HUB.example.com.:443",
            "https://a.example.org",
            "https://a.b.example.org:8443/x",
            "192.0.2.77:80",
            "https://[2001:db8:abcd::1]/x",
            "198.51.100.7:8443",
        ];
        for text in allowed {
            assert_eq!(policy.check_text(text), Ok(Verdict::Allowed(Reason::Listed)), "{text}");
        }
        let denied = [
            "https://example.org",
            "https://evil-hub.example.com",
            "https://hub.example.com.evil.net",
            "https://xexample.org",
            "192.0.3.1",
            "https://[2001:dc8::1]/",
            "198.51.100.7:443",
            "198.51.100.7",
        ];
        for text in denied {
            assert_eq!(policy.check_text(text), Ok(Verdict::Denied), "{text}");
        }
    }

    #[test]
    fn external_upload_opens_every_destination() {
        let open = policy(true, &[]);
        assert_eq!(
            open.check_text("https://anywhere.example.net"),
            Ok(Verdict::Allowed(Reason::UploadEnabled))
        );
        assert!(open.external_upload());
    }

    #[test]
    fn a_port_in_the_rule_restricts_the_destination() {
        let policy = policy(false, &["hub.example.com:8443"]);
        assert_eq!(
            policy.check_text("https://hub.example.com:8443"),
            Ok(Verdict::Allowed(Reason::Listed))
        );
        assert_eq!(policy.check_text("https://hub.example.com"), Ok(Verdict::Denied));
        assert_eq!(policy.check_text("https://hub.example.com:9000"), Ok(Verdict::Denied));
    }

    #[test]
    fn userinfo_cannot_smuggle_a_listed_host() {
        let policy = policy(false, &["hub.example.com"]);
        assert_eq!(
            policy.check_text("https://hub.example.com@evil.example.net/x"),
            Ok(Verdict::Denied)
        );
        assert_eq!(
            policy.check_text("https://evil.example.net/hub.example.com"),
            Ok(Verdict::Denied)
        );
        assert_eq!(
            policy.check_text("https://evil.example.net?h=hub.example.com"),
            Ok(Verdict::Denied)
        );
        assert_eq!(
            policy.check_text("https://user:pw@hub.example.com"),
            Ok(Verdict::Allowed(Reason::Listed))
        );
    }

    #[test]
    fn invalid_destinations_are_errors_not_verdicts() {
        let closed = EgressPolicy::closed();
        assert_eq!(closed.check_text(""), Err(DestinationError::Empty));
        assert!(matches!(closed.check_text("https://"), Err(DestinationError::NoHost(_))));
        assert!(matches!(closed.check_text("host:99999"), Err(DestinationError::Port(_))));
        assert!(matches!(closed.check_text("bad host.com"), Err(DestinationError::Host(_))));
        assert!(matches!(closed.check_text("-bad.example.com"), Err(DestinationError::Host(_))));
        assert!(matches!(closed.check_text(&"a".repeat(3000)), Err(DestinationError::TooLong(_))));
    }

    #[test]
    fn rules_parse_and_print_in_the_same_form() {
        for text in [
            "hub.example.com",
            "*.example.org",
            "192.0.2.0/24",
            "2001:db8::/32",
            "hub.example.com:8443",
            "203.0.113.9",
            "[2001:db8::7]:443",
            "*.example.org:443",
        ] {
            assert_eq!(rule(text).to_string(), text, "{text}");
        }
        assert_eq!(rule("[2001:db8::]/32"), rule("2001:db8::/32"));
    }

    #[test]
    fn invalid_rules_are_rejected() {
        for text in [
            "",
            "*.",
            "*.bad host",
            "192.0.2.0/33",
            "[2001:db8::]/129",
            "192.0.2.0/x",
            "host:0",
            "host:abc",
            "a b",
            "*.exa_mple.com",
            "http://",
            "//x",
        ] {
            assert!(text.parse::<Rule>().is_err(), "{text}");
        }
    }

    #[test]
    fn prefix_zero_matches_the_whole_family() {
        let rule = rule("0.0.0.0/0");
        assert!(rule.matches(&Destination::parse("203.0.113.1").unwrap()));
        assert!(!rule.matches(&Destination::parse("[2001:db8::1]").unwrap()));
        assert!(matches!(rule.pattern(), Pattern::Network { prefix: 0, .. }));
        assert_eq!(rule.port(), None);
    }

    #[test]
    fn an_apex_is_not_matched_by_a_wildcard() {
        let rule = rule("*.example.org");
        assert!(!rule.matches(&Destination::parse("example.org").unwrap()));
        assert!(rule.matches(&Destination::parse("x.example.org").unwrap()));
    }
}
