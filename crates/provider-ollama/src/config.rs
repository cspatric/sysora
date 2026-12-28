use sysora_provider::ProviderError;
use sysora_provider_http::check_url;
use sysora_secret::SecretRef;

#[derive(Clone, Debug)]
pub struct OllamaConfig {
    pub endpoint: String,
    pub key: Option<SecretRef>,
    pub num_ctx: Option<u32>,
}

impl OllamaConfig {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self { endpoint: endpoint.into(), key: None, num_ctx: None }
    }

    pub fn validate(&self) -> Result<(), ProviderError> {
        check_url(&self.endpoint, self.key.is_some())
    }
}

#[cfg(test)]
mod tests {
    use sysora_provider::ErrorKind;
    use sysora_secret::SecretRef;

    use super::OllamaConfig;

    #[test]
    fn a_default_configuration_asks_for_nothing_extra() {
        let config = OllamaConfig::new("http://127.0.0.1:11434");
        assert!(config.key.is_none() && config.num_ctx.is_none());
        assert!(config.validate().is_ok());
    }

    #[test]
    fn a_key_needs_a_safe_endpoint() {
        let mut config = OllamaConfig::new("http://192.0.2.10:11434");
        config.key = Some(SecretRef::parse("env:OLLAMA_KEY").unwrap());
        assert_eq!(config.validate().unwrap_err().kind(), ErrorKind::Misconfigured);
        config.endpoint = "https://ollama.example.com".to_owned();
        assert!(config.validate().is_ok());
    }
}
