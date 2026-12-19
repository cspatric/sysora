use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::McpError;
use crate::limits::McpLimits;
use crate::secret::CredentialRef;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    #[default]
    Required,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransportConfig {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        read_only_paths: Vec<PathBuf>,
        #[serde(default)]
        sandbox: SandboxMode,
    },
    Http {
        url: String,
        #[serde(default)]
        bearer: Option<String>,
        #[serde(default)]
        allow_plaintext_remote: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEntry {
    pub name: String,
    #[serde(flatten)]
    pub transport: TransportConfig,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenEntry {
    pub name: String,
    pub sha256: String,
    #[serde(default = "default_rate")]
    pub requests_per_minute: u32,
    #[serde(default = "default_response")]
    pub max_response_bytes: usize,
}

fn default_rate() -> u32 {
    60
}

fn default_response() -> usize {
    256 * 1024
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServeSettings {
    pub bind: String,
    pub tokens: Vec<TokenEntry>,
    pub allow_remote_plaintext: bool,
    pub max_connections: usize,
    pub audit_log: Option<PathBuf>,
    pub repository: Option<PathBuf>,
}

impl Default for ServeSettings {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:0".to_owned(),
            tokens: Vec::new(),
            allow_remote_plaintext: false,
            max_connections: 16,
            audit_log: None,
            repository: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpConfig {
    pub limits: McpLimits,
    pub servers: Vec<ServerEntry>,
    pub serve: ServeSettings,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

pub fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub fn split_http_url(url: &str) -> Result<(String, u16, String), McpError> {
    if url.starts_with("https://") {
        return Err(McpError::Config(
            "https is not supported yet, use http to a loopback address".to_owned(),
        ));
    }
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| McpError::Config("the url must start with http://".to_owned()))?;
    let (authority, path) =
        rest.split_once('/').map_or((rest, "/".to_owned()), |(a, p)| (a, format!("/{p}")));
    if authority.is_empty() || authority.contains('@') || path.contains(['\r', '\n', ' ']) {
        return Err(McpError::Config("the url is not acceptable".to_owned()));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => (
            host.to_owned(),
            port.parse::<u16>().map_err(|_| McpError::Config("the port is invalid".to_owned()))?,
        ),
        _ => (authority.to_owned(), 80),
    };
    Ok((host, port, path))
}

impl McpConfig {
    pub fn validate(&self) -> Result<(), McpError> {
        self.limits.validate()?;
        let mut seen = std::collections::BTreeSet::new();
        for entry in &self.servers {
            if !valid_name(&entry.name) || !seen.insert(entry.name.as_str()) {
                return Err(McpError::Config(format!(
                    "server name {:?} is invalid or repeated",
                    entry.name
                )));
            }
            match &entry.transport {
                TransportConfig::Stdio { command, args, env, read_only_paths, .. } => {
                    let bad = command.is_empty()
                        || command.contains('\0')
                        || args.iter().any(|arg| arg.contains('\0'))
                        || env.iter().any(|(name, value)| {
                            name.is_empty() || name.contains(['=', '\0']) || value.contains('\0')
                        })
                        || read_only_paths.iter().any(|path| !path.is_absolute());
                    if bad {
                        return Err(McpError::Config(format!(
                            "server {} has an invalid command",
                            entry.name
                        )));
                    }
                }
                TransportConfig::Http { url, bearer, allow_plaintext_remote } => {
                    let (host, _, _) = split_http_url(url)?;
                    if !is_loopback_host(&host) && !allow_plaintext_remote {
                        return Err(McpError::Config(format!(
                            "server {} is not on a loopback address and plaintext http to it is not allowed",
                            entry.name
                        )));
                    }
                    if let Some(reference) = bearer {
                        CredentialRef::parse(reference)?;
                    }
                }
            }
        }
        self.serve.validate()
    }
}

impl ServeSettings {
    pub fn validate(&self) -> Result<(), McpError> {
        let address: SocketAddr = self.bind.parse().map_err(|_| {
            McpError::Config("serve.bind must be an address like 127.0.0.1:7777".to_owned())
        })?;
        if self.max_connections == 0 || self.max_connections > 256 {
            return Err(McpError::Config("serve.max_connections must be 1 to 256".to_owned()));
        }
        let mut names = std::collections::BTreeSet::new();
        for token in &self.tokens {
            let hex = token.sha256.len() == 64
                && token.sha256.bytes().all(|byte| byte.is_ascii_hexdigit());
            if !valid_name(&token.name) || !names.insert(token.name.as_str()) || !hex {
                return Err(McpError::Config(format!(
                    "token {:?} is invalid or repeated",
                    token.name
                )));
            }
            if token.requests_per_minute == 0 || token.max_response_bytes == 0 {
                return Err(McpError::Config(format!("token {} has a zero limit", token.name)));
            }
        }
        if !address.ip().is_loopback() {
            if self.tokens.is_empty() {
                return Err(McpError::Config(
                    "serve.bind is not a loopback address and no tokens are configured".to_owned(),
                ));
            }
            if !self.allow_remote_plaintext {
                return Err(McpError::Config(
                    "serve.bind is not a loopback address; TLS is not supported, so allow_remote_plaintext must be set explicitly".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

pub fn parse_config(text: &str) -> Result<McpConfig, McpError> {
    let config: McpConfig =
        toml::from_str(text).map_err(|error| McpError::Config(error.to_string()))?;
    config.validate()?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::{parse_config, split_http_url};

    #[test]
    fn a_complete_configuration_parses() {
        let text = r#"
[limits]
max_tools = 32

[[servers]]
name = "files"
kind = "stdio"
command = "/usr/bin/example-server"
args = ["--stdio"]
read_only_paths = ["/opt/example"]
[servers.env]
LEVEL = "info"

[[servers]]
name = "remote"
kind = "http"
url = "http://127.0.0.1:8080/mcp"
bearer = "env:REMOTE_TOKEN"

[serve]
bind = "127.0.0.1:7777"
[[serve.tokens]]
name = "ops"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
"#;
        let config = parse_config(text).unwrap();
        assert_eq!(config.servers.len(), 2);
        assert_eq!(config.limits.max_tools, 32);
        assert_eq!(config.serve.tokens[0].requests_per_minute, 60);
    }

    #[test]
    fn unsafe_or_unknown_settings_are_rejected() {
        for bad in [
            "unknown = 1",
            "[[servers]]\nname = \"A\"\nkind = \"stdio\"\ncommand = \"x\"",
            "[[servers]]\nname = \"a\"\nkind = \"stdio\"\ncommand = \"\"",
            "[[servers]]\nname = \"a\"\nkind = \"stdio\"\ncommand = \"x\"\nnetwork = true",
            "[[servers]]\nname = \"a\"\nkind = \"http\"\nurl = \"https://example.com/mcp\"",
            "[[servers]]\nname = \"a\"\nkind = \"http\"\nurl = \"http://192.0.2.10/mcp\"",
            "[[servers]]\nname = \"a\"\nkind = \"http\"\nurl = \"http://127.0.0.1/mcp\"\nbearer = \"literal-token\"",
            "[[servers]]\nname = \"a\"\nkind = \"stdio\"\ncommand = \"x\"\n[[servers]]\nname = \"a\"\nkind = \"stdio\"\ncommand = \"x\"",
            "[serve]\nbind = \"0.0.0.0:7777\"",
            "[serve]\nbind = \"0.0.0.0:7777\"\n[[serve.tokens]]\nname = \"t\"\nsha256 = \"00\"",
            "[serve]\nbind = \"not an address\"",
            "[limits]\nmax_tools = 0",
        ] {
            assert!(parse_config(bad).is_err(), "{bad}");
        }
        let remote = "[serve]\nbind = \"0.0.0.0:7777\"\n[[serve.tokens]]\nname = \"t\"\nsha256 = \"0000000000000000000000000000000000000000000000000000000000000000\"";
        assert!(parse_config(remote).is_err());
        assert!(parse_config(&format!("{remote}\n")).is_err());
        let allowed =
            format!("[serve]\nallow_remote_plaintext = true\n{}", &remote["[serve]\n".len()..]);
        assert!(parse_config(&allowed).is_ok());
    }

    #[test]
    fn urls_are_split_strictly() {
        assert_eq!(
            split_http_url("http://127.0.0.1:8080/mcp").unwrap(),
            ("127.0.0.1".to_owned(), 8080, "/mcp".to_owned())
        );
        assert_eq!(
            split_http_url("http://localhost").unwrap(),
            ("localhost".to_owned(), 80, "/".to_owned())
        );
        for bad in ["ftp://x", "http://", "http://user@host/", "http://h:99999/", "http://h/a b"] {
            assert!(split_http_url(bad).is_err(), "{bad}");
        }
    }
}
