use std::sync::Arc;
use std::time::Duration;

use sysora_provider::{
    Budget, Cancel, DataClass, DeclaredCapabilities, EndpointSpec, Gateway, Health, Limits,
    Message, ModelCapabilities, Provider, ProviderError, Request, RoleSpec, Sensitivity,
};
use sysora_secret::{Resolver, SecretRef};

#[derive(Clone, Debug)]
pub struct LiveConfig {
    pub endpoint: String,
    pub model: String,
    pub context: u32,
    pub key_variable: Option<String>,
}

impl LiveConfig {
    pub fn key_reference(&self) -> Option<SecretRef> {
        let name = self.key_variable.as_ref()?;
        SecretRef::parse(&format!("env:{name}")).ok()
    }
}

#[derive(Debug)]
pub enum Live {
    Skipped(String),
    Ran(Box<LiveReport>),
}

#[derive(Debug)]
pub struct LiveReport {
    pub health: Result<Health, ProviderError>,
    pub capabilities: ModelCapabilities,
    pub answer: Result<String, ProviderError>,
}

impl Live {
    pub fn skipped(&self) -> Option<&str> {
        match self {
            Self::Skipped(note) => Some(note),
            Self::Ran(_) => None,
        }
    }

    pub fn assert_clean(&self) {
        let Self::Ran(report) = self else { return };
        assert!(report.health.is_ok(), "the live health check failed: {:?}", report.health);
        match &report.answer {
            Ok(text) => assert!(!text.trim().is_empty(), "the live answer is empty"),
            Err(error) => panic!("the live request failed: {error}"),
        }
    }
}

pub fn from_environment(prefix: &str) -> Result<LiveConfig, String> {
    let name = |suffix: &str| format!("SYSORA_LIVE_{prefix}_{suffix}");
    let read = |suffix: &str| std::env::var(name(suffix)).ok().filter(|value| !value.is_empty());
    let (Some(endpoint), Some(model)) = (read("ENDPOINT"), read("MODEL")) else {
        return Err(format!(
            "skipped: set {} and {} to run the live suite against a real endpoint",
            name("ENDPOINT"),
            name("MODEL")
        ));
    };
    let context = read("CONTEXT").and_then(|value| value.parse().ok()).unwrap_or(4096);
    Ok(LiveConfig { endpoint, model, context, key_variable: read("KEY_VARIABLE") })
}

pub fn run(prefix: &str, build: impl Fn(&LiveConfig, &Resolver) -> Arc<dyn Provider>) -> Live {
    let config = match from_environment(prefix) {
        Ok(config) => config,
        Err(note) => return Live::Skipped(note),
    };
    let provider = build(&config, &Resolver::from_process());
    let gateway = Gateway::builder()
        .endpoint(EndpointSpec {
            name: "live".to_owned(),
            provider,
            model: config.model.clone(),
            class: DataClass::Local,
            ceiling: None,
            limits: Limits { timeout: Duration::from_secs(120), ..Limits::default() },
            declared: DeclaredCapabilities {
                context_window: Some(config.context),
                ..DeclaredCapabilities::default()
            },
        })
        .role(RoleSpec {
            name: "live".to_owned(),
            provider: "live".to_owned(),
            model: None,
            budget: Budget { max_output_tokens: Some(32), ..Budget::default() },
            fallbacks: Vec::new(),
        })
        .build()
        .expect("the live gateway builds");
    let cancel = Cancel::new();
    let probe = gateway.probe("live", &cancel).expect("the provider is known");
    let request =
        Request::new(vec![Message::user("Reply with the single word: ok", Sensitivity::Aggregate)]);
    let answer = gateway.complete("live", &request, &cancel).map(|done| done.response.text());
    Live::Ran(Box::new(LiveReport {
        health: probe.health,
        capabilities: probe.capabilities,
        answer,
    }))
}

#[cfg(test)]
mod tests {
    use super::{Live, LiveConfig, from_environment};

    #[test]
    fn without_the_variables_the_live_suite_says_how_to_turn_it_on() {
        let note = from_environment("NOSUCHADAPTER").unwrap_err();
        assert!(note.contains("SYSORA_LIVE_NOSUCHADAPTER_ENDPOINT"), "{note}");
        assert!(note.starts_with("skipped"));
    }

    #[test]
    fn a_skipped_run_says_so_and_asserts_nothing() {
        let live = Live::Skipped("skipped: nothing set".to_owned());
        assert_eq!(live.skipped(), Some("skipped: nothing set"));
        live.assert_clean();
    }

    #[test]
    fn the_key_variable_becomes_an_environment_reference() {
        let mut config = LiveConfig {
            endpoint: "http://127.0.0.1:1".to_owned(),
            model: "m".to_owned(),
            context: 4096,
            key_variable: Some("LIVE_KEY".to_owned()),
        };
        assert_eq!(
            config.key_reference().map(|reference| reference.to_string()).as_deref(),
            Some("env:LIVE_KEY")
        );
        config.key_variable = Some("not a name".to_owned());
        assert!(config.key_reference().is_none());
        config.key_variable = None;
        assert!(config.key_reference().is_none());
    }
}
