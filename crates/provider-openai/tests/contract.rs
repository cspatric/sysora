use std::sync::Arc;

use sysora_provider::Provider;
use sysora_provider_contract::{Credentials, Harness, Received, Support, contract_tests, live};
use sysora_provider_openai::{OpenAiConfig, OpenAiProvider};

#[cfg(test)]
mod harness {
    use super::{
        Arc, Credentials, Harness, OpenAiConfig, OpenAiProvider, Provider, Received, Support,
    };

    pub struct OpenAi;

    impl Harness for OpenAi {
        fn name(&self) -> &'static str {
            "openai"
        }

        fn transcripts(&self) -> &'static str {
            include_str!("transcripts.json")
        }

        fn support(&self) -> Support {
            Support { streaming: true, tools: true, discovery: true }
        }

        fn build(&self, endpoint: &str, credentials: &Credentials) -> Arc<dyn Provider> {
            let mut config = OpenAiConfig::new(format!("{endpoint}/v1"));
            config.key = Some(credentials.key());
            let provider = OpenAiProvider::new(config, credentials.resolver());
            Arc::new(provider.expect("a valid configuration"))
        }

        fn carries_credentials(&self, request: &Received, key: &str) -> bool {
            request.header("authorization") == Some(format!("Bearer {key}").as_str())
        }
    }
}

use harness::OpenAi;

contract_tests!(OpenAi);

#[test]
fn the_live_suite_runs_only_when_asked_for() {
    let outcome = live::run("OPENAI", |config, resolver| {
        let mut settings = OpenAiConfig::new(config.endpoint.clone());
        settings.key = config.key_reference();
        let provider = OpenAiProvider::new(settings, resolver.clone());
        Arc::new(provider.expect("a valid configuration"))
    });
    if let Some(note) = outcome.skipped() {
        eprintln!("{note}");
    }
    outcome.assert_clean();
}
