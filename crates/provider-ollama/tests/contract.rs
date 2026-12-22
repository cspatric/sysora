use std::sync::Arc;

use sysora_provider::Provider;
use sysora_provider_contract::{Credentials, Harness, Received, Support, contract_tests, live};
use sysora_provider_ollama::{OllamaConfig, OllamaProvider};

#[cfg(test)]
mod harness {
    use super::{
        Arc, Credentials, Harness, OllamaConfig, OllamaProvider, Provider, Received, Support,
    };

    pub struct Ollama;

    impl Harness for Ollama {
        fn name(&self) -> &'static str {
            "ollama"
        }

        fn transcripts(&self) -> &'static str {
            include_str!("transcripts.json")
        }

        fn support(&self) -> Support {
            Support { streaming: true, tools: true, discovery: true }
        }

        fn build(&self, endpoint: &str, credentials: &Credentials) -> Arc<dyn Provider> {
            let mut config = OllamaConfig::new(endpoint);
            config.key = Some(credentials.key());
            let provider = OllamaProvider::new(config, credentials.resolver());
            Arc::new(provider.expect("a valid configuration"))
        }

        fn carries_credentials(&self, request: &Received, key: &str) -> bool {
            request.header("authorization") == Some(format!("Bearer {key}").as_str())
        }
    }
}

use harness::Ollama;

contract_tests!(Ollama);

#[test]
fn the_live_suite_runs_only_when_asked_for() {
    let outcome = live::run("OLLAMA", |config, resolver| {
        let mut settings = OllamaConfig::new(config.endpoint.clone());
        settings.key = config.key_reference();
        settings.num_ctx = Some(config.context);
        let provider = OllamaProvider::new(settings, resolver.clone());
        Arc::new(provider.expect("a valid configuration"))
    });
    if let Some(note) = outcome.skipped() {
        eprintln!("{note}");
    }
    outcome.assert_clean();
}
