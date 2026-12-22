use std::sync::Arc;

use sysora_provider::Provider;
use sysora_provider_anthropic::{AnthropicConfig, AnthropicProvider};
use sysora_provider_contract::{Credentials, Harness, Received, Support, contract_tests, live};

#[cfg(test)]
mod harness {
    use super::{
        AnthropicConfig, AnthropicProvider, Arc, Credentials, Harness, Provider, Received, Support,
    };

    pub struct Anthropic;

    impl Harness for Anthropic {
        fn name(&self) -> &'static str {
            "anthropic"
        }

        fn transcripts(&self) -> &'static str {
            include_str!("transcripts.json")
        }

        fn support(&self) -> Support {
            Support { streaming: true, tools: true, discovery: true }
        }

        fn build(&self, endpoint: &str, credentials: &Credentials) -> Arc<dyn Provider> {
            let config = AnthropicConfig::new(credentials.key()).with_endpoint(endpoint);
            let provider = AnthropicProvider::new(config, credentials.resolver());
            Arc::new(provider.expect("a valid configuration"))
        }

        fn carries_credentials(&self, request: &Received, key: &str) -> bool {
            request.header("x-api-key") == Some(key) && request.header("authorization").is_none()
        }
    }
}

use harness::Anthropic;

contract_tests!(Anthropic);

#[test]
fn the_live_suite_runs_only_when_asked_for() {
    let outcome = live::run("ANTHROPIC", |config, resolver| {
        let reference =
            config.key_reference().expect("SYSORA_LIVE_ANTHROPIC_KEY_VARIABLE names the key");
        let settings = AnthropicConfig::new(reference).with_endpoint(config.endpoint.clone());
        let provider = AnthropicProvider::new(settings, resolver.clone());
        Arc::new(provider.expect("a valid configuration"))
    });
    if let Some(note) = outcome.skipped() {
        eprintln!("{note}");
    }
    outcome.assert_clean();
}
