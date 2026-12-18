use sysora_provider::{ErrorKind, ProviderError};
use sysora_provider_http::check_url;
use sysora_secret::SecretRef;

pub const SERVICE: &str = "bedrock";
pub const MAX_REGION_LENGTH: usize = 32;

#[derive(Clone, Debug)]
pub struct BedrockConfig {
    pub region: String,
    pub endpoint: Option<String>,
    pub access_key_id: SecretRef,
    pub secret_access_key: SecretRef,
    pub session_token: Option<SecretRef>,
}

fn misconfigured(message: &str) -> ProviderError {
    ProviderError::new(ErrorKind::Misconfigured, message)
}

pub fn valid_region(region: &str) -> bool {
    let bytes = region.as_bytes();
    (4..=MAX_REGION_LENGTH).contains(&bytes.len())
        && bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.last().is_some_and(u8::is_ascii_digit)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && region.contains('-')
}

fn has_no_path(endpoint: &str) -> bool {
    let rest = endpoint.split_once("://").map_or("", |(_, rest)| rest);
    let path = rest.find('/').map_or("", |index| &rest[index..]);
    path.is_empty() || path == "/"
}

impl BedrockConfig {
    pub fn new(
        region: impl Into<String>,
        access_key_id: SecretRef,
        secret_access_key: SecretRef,
    ) -> Self {
        Self {
            region: region.into(),
            endpoint: None,
            access_key_id,
            secret_access_key,
            session_token: None,
        }
    }

    #[must_use]
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    #[must_use]
    pub fn with_session_token(mut self, token: SecretRef) -> Self {
        self.session_token = Some(token);
        self
    }

    pub fn endpoint(&self) -> String {
        self.endpoint
            .clone()
            .unwrap_or_else(|| format!("https://bedrock-runtime.{}.amazonaws.com", self.region))
    }

    pub fn validate(&self) -> Result<(), ProviderError> {
        if !valid_region(&self.region) {
            return Err(misconfigured(
                "the region is a name such as us-east-1: lowercase letters, digits and dashes",
            ));
        }
        let endpoint = self.endpoint();
        check_url(&endpoint, true)?;
        if !has_no_path(&endpoint) {
            return Err(misconfigured(
                "the endpoint is a scheme and a host only, the signed path is added by the adapter",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use sysora_provider::ErrorKind;
    use sysora_secret::SecretRef;

    use super::{BedrockConfig, has_no_path, valid_region};

    fn reference(name: &str) -> SecretRef {
        SecretRef::parse(&format!("env:{name}")).unwrap()
    }

    fn config() -> BedrockConfig {
        BedrockConfig::new("us-east-1", reference("KEY_ID"), reference("SECRET"))
    }

    #[test]
    fn the_default_endpoint_follows_the_region() {
        assert_eq!(config().endpoint(), "https://bedrock-runtime.us-east-1.amazonaws.com");
        let other = BedrockConfig::new("eu-central-1", reference("A"), reference("B"));
        assert_eq!(other.endpoint(), "https://bedrock-runtime.eu-central-1.amazonaws.com");
        assert!(config().validate().is_ok());
        assert!(config().session_token.is_none());
        assert!(config().with_session_token(reference("TOKEN")).session_token.is_some());
    }

    #[test]
    fn regions_are_names_and_never_something_that_could_change_the_host() {
        for region in ["us-east-1", "eu-west-3", "ap-southeast-2", "us-gov-west-1", "me-south-1"] {
            assert!(valid_region(region), "{region}");
        }
        for region in [
            "",
            "us",
            "US-EAST-1",
            "us-east-",
            "us east 1",
            "us-east-1.evil.example",
            "us-east-1/../x",
            "us_east_1",
            "useast1",
            "1-east-1",
            "us-east-1\r\nhost: evil",
            &"a-".repeat(20),
        ] {
            assert!(!valid_region(region), "{region:?}");
            let bad = BedrockConfig::new(region, reference("A"), reference("B"));
            assert_eq!(bad.validate().unwrap_err().kind(), ErrorKind::Misconfigured);
        }
    }

    #[test]
    fn an_endpoint_override_is_checked_like_any_other_endpoint() {
        assert!(config().with_endpoint("https://vpce.example.com").validate().is_ok());
        assert!(config().with_endpoint("http://127.0.0.1:9000").validate().is_ok());
        assert!(config().with_endpoint("https://vpce.example.com/").validate().is_ok());
        for url in [
            "http://192.0.2.10:9000",
            "https://vpce.example.com/prefix",
            "https://user:hunter2@vpce.example.com",
            "https://vpce.example.com?x=1",
            "ftp://vpce.example.com",
        ] {
            let error = config().with_endpoint(url).validate().unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Misconfigured, "{url}");
            assert!(!error.to_string().contains("hunter2"), "{error}");
        }
    }

    #[test]
    fn only_a_bare_authority_counts_as_no_path() {
        assert!(has_no_path("https://example.com"));
        assert!(has_no_path("https://example.com/"));
        assert!(has_no_path("http://127.0.0.1:9000"));
        assert!(!has_no_path("https://example.com/a"));
        assert!(!has_no_path("https://example.com//"));
    }
}
