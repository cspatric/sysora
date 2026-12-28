use sysora_provider::ProviderError;
use sysora_provider_http::check_url;
use sysora_secret::SecretRef;

pub const DEFAULT_ENDPOINT: &str = "https://api.anthropic.com";
pub const DEFAULT_VERSION: &str = "2023-06-01";

#[derive(Clone, Debug)]
pub struct AnthropicConfig {
    pub endpoint: String,
    pub key: SecretRef,
    pub version: String,
}

impl AnthropicConfig {
    pub fn new(key: SecretRef) -> Self {
        Self { endpoint: DEFAULT_ENDPOINT.to_owned(), key, version: DEFAULT_VERSION.to_owned() }
    }

    #[must_use]
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    pub fn validate(&self) -> Result<(), ProviderError> {
        check_url(&self.endpoint, true)?;
        if self.version.is_empty()
            || !self.version.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        {
            return Err(ProviderError::new(
                sysora_provider::ErrorKind::Misconfigured,
                "the API version is a date such as 2023-06-01",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use sysora_provider::ErrorKind;
    use sysora_secret::SecretRef;

    use super::{AnthropicConfig, DEFAULT_ENDPOINT, DEFAULT_VERSION};

    fn key() -> SecretRef {
        SecretRef::parse("env:ANTHROPIC_KEY").unwrap()
    }

    #[test]
    fn the_defaults_are_the_public_endpoint_and_the_documented_version() {
        let config = AnthropicConfig::new(key());
        assert_eq!(config.endpoint, DEFAULT_ENDPOINT);
        assert_eq!(config.version, DEFAULT_VERSION);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn the_key_never_travels_in_clear_text_to_another_host() {
        let config = AnthropicConfig::new(key()).with_endpoint("http://192.0.2.10:8080");
        assert_eq!(config.validate().unwrap_err().kind(), ErrorKind::Misconfigured);
        assert!(
            AnthropicConfig::new(key()).with_endpoint("http://127.0.0.1:8080").validate().is_ok()
        );
    }

    #[test]
    fn a_version_with_odd_characters_is_refused() {
        let mut config = AnthropicConfig::new(key());
        config.version = "2023-06-01\r\nx-evil: 1".to_owned();
        assert_eq!(config.validate().unwrap_err().kind(), ErrorKind::Misconfigured);
        config.version = String::new();
        assert!(config.validate().is_err());
    }
}
