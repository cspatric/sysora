use sysora_provider::ProviderError;
use sysora_provider_http::check_url;
use sysora_secret::SecretRef;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TokenField {
    #[default]
    MaxTokens,
    MaxCompletionTokens,
}

impl TokenField {
    pub fn name(self) -> &'static str {
        match self {
            Self::MaxTokens => "max_tokens",
            Self::MaxCompletionTokens => "max_completion_tokens",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "max_tokens" => Some(Self::MaxTokens),
            "max_completion_tokens" => Some(Self::MaxCompletionTokens),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OpenAiConfig {
    pub endpoint: String,
    pub key: Option<SecretRef>,
    pub token_field: TokenField,
}

impl OpenAiConfig {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self { endpoint: endpoint.into(), key: None, token_field: TokenField::default() }
    }

    pub fn validate(&self) -> Result<(), ProviderError> {
        check_url(&self.endpoint, self.key.is_some())
    }
}

#[cfg(test)]
mod tests {
    use sysora_provider::ErrorKind;
    use sysora_secret::SecretRef;

    use super::{OpenAiConfig, TokenField};

    #[test]
    fn the_token_field_has_two_names_and_round_trips() {
        for field in [TokenField::MaxTokens, TokenField::MaxCompletionTokens] {
            assert_eq!(TokenField::parse(field.name()), Some(field));
        }
        assert_eq!(TokenField::parse("max_new_tokens"), None);
        assert_eq!(TokenField::default(), TokenField::MaxTokens);
    }

    #[test]
    fn a_key_needs_a_safe_endpoint_and_no_key_needs_nothing_more_than_a_url() {
        let mut config = OpenAiConfig::new("http://192.0.2.10:8000/v1");
        assert!(config.validate().is_ok());
        config.key = Some(SecretRef::parse("env:OPENAI_KEY").unwrap());
        assert_eq!(config.validate().unwrap_err().kind(), ErrorKind::Misconfigured);
        config.endpoint = "https://api.example.com/v1".to_owned();
        assert!(config.validate().is_ok());
        config.endpoint = "http://127.0.0.1:8000/v1".to_owned();
        assert!(config.validate().is_ok());
    }
}
