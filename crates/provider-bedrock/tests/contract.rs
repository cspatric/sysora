use std::sync::Arc;

use sysora_provider::Provider;
use sysora_provider_bedrock::{BedrockConfig, BedrockProvider};
use sysora_provider_contract::suite::{KEY, KEY_ID};
use sysora_provider_contract::{Credentials, Harness, Received, Support, contract_tests, live};

#[cfg(test)]
mod harness {
    use super::{
        Arc, BedrockConfig, BedrockProvider, Credentials, Harness, KEY, KEY_ID, Provider, Received,
        Support,
    };

    pub struct Bedrock;

    impl Harness for Bedrock {
        fn name(&self) -> &'static str {
            "bedrock"
        }

        fn transcripts(&self) -> &'static str {
            include_str!("transcripts.json")
        }

        fn support(&self) -> Support {
            Support { streaming: false, tools: true, discovery: false }
        }

        fn build(&self, endpoint: &str, credentials: &Credentials) -> Arc<dyn Provider> {
            let config =
                BedrockConfig::new("us-east-1", credentials.key_id(), credentials.secret_key())
                    .with_endpoint(endpoint);
            let provider = BedrockProvider::new(config, credentials.resolver());
            Arc::new(provider.expect("a valid configuration"))
        }

        fn carries_credentials(&self, request: &Received, key: &str) -> bool {
            let id = if key == KEY { KEY_ID } else { key };
            request
                .header("authorization")
                .is_some_and(|value| value.contains(&format!("Credential={id}/")))
        }

        fn health_proves_availability(&self) -> bool {
            false
        }
    }
}

use harness::Bedrock;

contract_tests!(Bedrock);

#[test]
fn the_live_suite_runs_only_when_asked_for() {
    let outcome = live::run("BEDROCK", |config, resolver| {
        let reference =
            config.key_reference().expect("SYSORA_LIVE_BEDROCK_KEY_VARIABLE names the key id");
        let secret = std::env::var("SYSORA_LIVE_BEDROCK_SECRET_VARIABLE")
            .expect("SYSORA_LIVE_BEDROCK_SECRET_VARIABLE names the secret access key variable");
        let region = std::env::var("SYSORA_LIVE_BEDROCK_REGION")
            .expect("SYSORA_LIVE_BEDROCK_REGION names the region");
        let secret = sysora_secret::SecretRef::parse(&format!("env:{secret}"))
            .expect("a valid environment reference");
        let settings =
            BedrockConfig::new(region, reference, secret).with_endpoint(config.endpoint.clone());
        let provider = BedrockProvider::new(settings, resolver.clone());
        Arc::new(provider.expect("a valid configuration"))
    });
    if let Some(note) = outcome.skipped() {
        eprintln!("{note}");
    }
    outcome.assert_clean();
}
