use std::sync::Arc;
use std::time::Duration;

use sysora_provider::{
    Budget, BuildError, DataClass, DeclaredCapabilities, EndpointSpec, Gateway, Provider,
    ProviderError, RoleSpec, Sensitivity,
};
use sysora_provider_anthropic::{AnthropicConfig, AnthropicProvider};
use sysora_provider_bedrock::{BedrockConfig, BedrockProvider};
use sysora_provider_gguf::{GgufConfig, GgufProvider};
use sysora_provider_ollama::{OllamaConfig, OllamaProvider};
use sysora_provider_openai::{OpenAiConfig, OpenAiProvider, TokenField};
use sysora_secret::{Resolver, SecretRef};
use thiserror::Error;

use crate::error::ConfigError;
use crate::schema::{Capabilities, Kind, ProviderEntry, ProvidersFile};
use crate::validate::limits_of;

pub const PROBE_ROLE: &str = "probe";
pub const DEFAULT_OLLAMA_ENDPOINT: &str = "http://127.0.0.1:11434";

#[derive(Debug, Error)]
pub enum BuildFailure {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("provider `{name}`: {source}")]
    Provider { name: String, source: ProviderError },
    #[error(transparent)]
    Gateway(#[from] BuildError),
    #[error("provider `{0}` is not defined")]
    Unknown(String),
}

fn reference(text: Option<&str>) -> Result<Option<SecretRef>, ConfigError> {
    text.map(|value| {
        SecretRef::parse(value).map_err(|_| ConfigError::LiteralSecret { path: "secret".into() })
    })
    .transpose()
}

fn required(text: Option<&str>) -> Result<SecretRef, ConfigError> {
    reference(text)?.ok_or(ConfigError::Render)
}

pub fn declared(capabilities: &Capabilities) -> DeclaredCapabilities {
    DeclaredCapabilities {
        context_window: capabilities.context_window,
        max_output_tokens: capabilities.max_output_tokens,
        tool_calling: capabilities.tool_calling,
        streaming: capabilities.streaming,
        structured_output: capabilities.structured_output,
        vision: capabilities.vision,
    }
}

fn adapter(
    entry: &ProviderEntry,
    resolver: &Resolver,
) -> Result<Arc<dyn Provider>, BuildFailureInner> {
    Ok(match entry.kind {
        Kind::Openai => {
            let endpoint = entry.endpoint.clone().unwrap_or_default();
            let mut config = OpenAiConfig::new(endpoint);
            config.key = reference(entry.api_key.as_deref())?;
            if let Some(field) = entry.token_field.as_deref().and_then(TokenField::parse) {
                config.token_field = field;
            }
            Arc::new(OpenAiProvider::new(config, resolver.clone())?)
        }
        Kind::Ollama => {
            let endpoint =
                entry.endpoint.clone().unwrap_or_else(|| DEFAULT_OLLAMA_ENDPOINT.to_owned());
            let mut config = OllamaConfig::new(endpoint);
            config.key = reference(entry.api_key.as_deref())?;
            config.num_ctx = entry.num_ctx;
            Arc::new(OllamaProvider::new(config, resolver.clone())?)
        }
        Kind::Anthropic => {
            let mut config = AnthropicConfig::new(required(entry.api_key.as_deref())?);
            if let Some(endpoint) = &entry.endpoint {
                config = config.with_endpoint(endpoint.clone());
            }
            Arc::new(AnthropicProvider::new(config, resolver.clone())?)
        }
        Kind::Bedrock => {
            let mut config = BedrockConfig::new(
                entry.region.clone().unwrap_or_default(),
                required(entry.access_key_id.as_deref())?,
                required(entry.secret_access_key.as_deref())?,
            );
            if let Some(endpoint) = &entry.endpoint {
                config = config.with_endpoint(endpoint.clone());
            }
            if let Some(token) = reference(entry.session_token.as_deref())? {
                config = config.with_session_token(token);
            }
            Arc::new(BedrockProvider::new(config, resolver.clone())?)
        }
        Kind::Gguf => {
            let mut config = GgufConfig::new(
                entry.binary.clone().unwrap_or_default(),
                entry.model_file.clone().unwrap_or_default(),
                entry.model_sha256.clone().unwrap_or_default(),
                entry.model.clone(),
            );
            config.context_size = entry.capabilities.context_window;
            config.threads = entry.threads;
            if let Some(seconds) = entry.startup_timeout_seconds {
                config.startup_timeout = Duration::from_secs(seconds);
            }
            Arc::new(GgufProvider::new(config, resolver.clone())?)
        }
    })
}

#[derive(Debug, Error)]
enum BuildFailureInner {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

impl ProvidersFile {
    pub fn build(&self, resolver: &Resolver, only: Option<&str>) -> Result<Gateway, BuildFailure> {
        self.validate()?;
        let mut builder = Gateway::builder();
        let names: Vec<&String> = match only {
            Some(name) => {
                let key = self
                    .providers
                    .get_key_value(name)
                    .map(|(key, _)| key)
                    .ok_or_else(|| BuildFailure::Unknown(name.to_owned()))?;
                vec![key]
            }
            None => self.providers.keys().collect(),
        };
        for name in names {
            let entry = &self.providers[name];
            let provider = adapter(entry, resolver).map_err(|error| match error {
                BuildFailureInner::Config(config) => BuildFailure::Config(config),
                BuildFailureInner::Provider(source) => {
                    BuildFailure::Provider { name: name.clone(), source }
                }
            })?;
            let class = entry.class.parse::<DataClass>().map_err(|_| ConfigError::Render)?;
            let ceiling = entry
                .max_sensitivity
                .as_deref()
                .map(str::parse::<Sensitivity>)
                .transpose()
                .map_err(|_| ConfigError::Render)?;
            let limits = limits_of(entry).map_err(|_| ConfigError::Render)?;
            builder = builder.endpoint(EndpointSpec {
                name: name.clone(),
                provider,
                model: entry.model.clone(),
                class,
                ceiling,
                limits,
                declared: declared(&entry.capabilities),
            });
        }
        match only {
            Some(name) => {
                builder = builder.role(RoleSpec {
                    name: PROBE_ROLE.to_owned(),
                    provider: name.to_owned(),
                    model: None,
                    budget: Budget {
                        max_input_tokens: Some(512),
                        max_output_tokens: Some(32),
                        session_tokens: None,
                    },
                    fallbacks: Vec::new(),
                });
            }
            None => {
                for (role, agent) in &self.agents {
                    builder = builder.role(RoleSpec {
                        name: role.clone(),
                        provider: agent.provider.clone(),
                        model: agent.model.clone(),
                        budget: Budget {
                            max_input_tokens: agent.max_input_tokens,
                            max_output_tokens: agent.max_output_tokens,
                            session_tokens: agent.session_tokens,
                        },
                        fallbacks: agent.fallbacks.clone(),
                    });
                }
            }
        }
        Ok(builder.build()?)
    }
}
