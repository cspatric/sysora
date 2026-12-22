use sysora_provider::{DataClass, Limits, RetryPolicy, Sensitivity};
use sysora_secret::SecretRef;

use crate::error::{ConfigError, invalid};
use crate::schema::{AgentEntry, Kind, ProviderEntry, ProvidersFile};

pub const MAX_NAME: usize = 48;
const MAX_MODEL: usize = 200;
const MAX_FALLBACKS: usize = 8;

pub fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && name.len() <= MAX_NAME
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

struct Field {
    name: &'static str,
    present: bool,
    kinds: &'static [Kind],
}

fn fields(entry: &ProviderEntry) -> Vec<Field> {
    use Kind::{Anthropic, Bedrock, Gguf, Ollama, Openai};
    let field = |name, present: bool, kinds| Field { name, present, kinds };
    vec![
        field("endpoint", entry.endpoint.is_some(), &[Openai, Ollama, Anthropic, Bedrock]),
        field("api_key", entry.api_key.is_some(), &[Openai, Ollama, Anthropic]),
        field("region", entry.region.is_some(), &[Bedrock]),
        field("access_key_id", entry.access_key_id.is_some(), &[Bedrock]),
        field("secret_access_key", entry.secret_access_key.is_some(), &[Bedrock]),
        field("session_token", entry.session_token.is_some(), &[Bedrock]),
        field("token_field", entry.token_field.is_some(), &[Openai]),
        field("num_ctx", entry.num_ctx.is_some(), &[Ollama]),
        field("binary", entry.binary.is_some(), &[Gguf]),
        field("model_file", entry.model_file.is_some(), &[Gguf]),
        field("model_sha256", entry.model_sha256.is_some(), &[Gguf]),
        field("threads", entry.threads.is_some(), &[Gguf]),
        field("startup_timeout_seconds", entry.startup_timeout_seconds.is_some(), &[Gguf]),
    ]
}

fn required(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Openai => &["endpoint"],
        Kind::Ollama => &[],
        Kind::Anthropic => &["api_key"],
        Kind::Bedrock => &["region", "access_key_id", "secret_access_key"],
        Kind::Gguf => &["binary", "model_file", "model_sha256"],
    }
}

fn needs_context(kind: Kind) -> bool {
    matches!(kind, Kind::Openai | Kind::Anthropic | Kind::Bedrock)
}

pub fn limits_of(entry: &ProviderEntry) -> Result<Limits, String> {
    let mut limits = Limits::default();
    if let Some(seconds) = entry.timeout_seconds {
        limits.timeout = std::time::Duration::from_secs(seconds);
    }
    if let Some(bytes) = entry.max_response_bytes {
        limits.max_response_bytes = bytes;
    }
    if let Some(concurrent) = entry.max_concurrent {
        limits.max_concurrent = concurrent;
    }
    if let Some(attempts) = entry.retry_attempts {
        limits.retry = RetryPolicy::new(
            attempts,
            std::time::Duration::from_millis(500),
            std::time::Duration::from_secs(8),
        )
        .map_err(|error| error.to_string())?;
    }
    limits.validate()?;
    Ok(limits)
}

fn check_provider(name: &str, entry: &ProviderEntry) -> Result<(), ConfigError> {
    let at = |key: &str| format!("providers.{name}.{key}");
    if !valid_name(name) {
        return Err(invalid(
            format!("providers.{name}"),
            "a name is lowercase letters, digits, dashes and underscores, up to 48 characters",
        ));
    }
    if entry.class.parse::<DataClass>().is_err() {
        return Err(invalid(at("class"), "the class is required: local, private or external"));
    }
    if let Some(label) = &entry.max_sensitivity {
        match label.parse::<Sensitivity>() {
            Ok(parsed) if parsed <= Sensitivity::HIGHEST_CEILING => {}
            _ => {
                return Err(invalid(
                    at("max_sensitivity"),
                    "the ceiling is aggregate, identifying or restricted: secret is never sent",
                ));
            }
        }
    }
    if entry.model.is_empty()
        || entry.model.len() > MAX_MODEL
        || entry.model.chars().any(char::is_control)
    {
        return Err(invalid(
            at("model"),
            "the model name is required and has no control characters",
        ));
    }
    let present = fields(entry);
    for field in &present {
        if field.present && !field.kinds.contains(&entry.kind) {
            return Err(invalid(
                at(field.name),
                format!("this option does not apply to the {} kind", entry.kind.as_str()),
            ));
        }
    }
    for key in required(entry.kind) {
        if !present.iter().any(|field| field.name == *key && field.present) {
            return Err(invalid(at(key), format!("required for the {} kind", entry.kind.as_str())));
        }
    }
    if needs_context(entry.kind) && entry.capabilities.context_window.is_none() {
        return Err(invalid(
            at("capabilities.context_window"),
            format!(
                "required for the {} kind: the endpoint does not report it",
                entry.kind.as_str()
            ),
        ));
    }
    if let Some(field) = &entry.token_field
        && !matches!(field.as_str(), "max_tokens" | "max_completion_tokens")
    {
        return Err(invalid(at("token_field"), "max_tokens or max_completion_tokens"));
    }
    for (key, value) in [
        ("api_key", &entry.api_key),
        ("access_key_id", &entry.access_key_id),
        ("secret_access_key", &entry.secret_access_key),
        ("session_token", &entry.session_token),
    ] {
        if let Some(text) = value
            && SecretRef::parse(text).is_err()
        {
            return Err(ConfigError::LiteralSecret { path: at(key) });
        }
    }
    limits_of(entry).map_err(|message| invalid(at("limits"), message))?;
    Ok(())
}

fn check_agent(file: &ProvidersFile, role: &str, agent: &AgentEntry) -> Result<(), ConfigError> {
    let at = |key: &str| format!("agents.{role}.{key}");
    if !valid_name(role) {
        return Err(invalid(
            format!("agents.{role}"),
            "a role name is lowercase letters, digits, dashes and underscores",
        ));
    }
    if !file.providers.contains_key(&agent.provider) {
        return Err(invalid(at("provider"), "this provider is not defined in [providers]"));
    }
    if agent.fallbacks.len() > MAX_FALLBACKS {
        return Err(invalid(at("fallbacks"), format!("at most {MAX_FALLBACKS} fallbacks")));
    }
    for (index, name) in agent.fallbacks.iter().enumerate() {
        if !file.providers.contains_key(name) {
            return Err(invalid(at("fallbacks"), "a fallback is not defined in [providers]"));
        }
        if *name == agent.provider || agent.fallbacks[..index].contains(name) {
            return Err(invalid(at("fallbacks"), "a provider appears twice in the chain"));
        }
    }
    for (key, value) in [
        ("max_input_tokens", agent.max_input_tokens),
        ("max_output_tokens", agent.max_output_tokens),
    ] {
        if value == Some(0) {
            return Err(invalid(at(key), "a budget of zero tokens cannot be used"));
        }
    }
    if agent.session_tokens == Some(0) {
        return Err(invalid(at("session_tokens"), "a budget of zero tokens cannot be used"));
    }
    Ok(())
}

impl ProvidersFile {
    pub fn validate(&self) -> Result<(), ConfigError> {
        for (name, entry) in &self.providers {
            check_provider(name, entry)?;
        }
        for (role, agent) in &self.agents {
            check_agent(self, role, agent)?;
        }
        Ok(())
    }
}
