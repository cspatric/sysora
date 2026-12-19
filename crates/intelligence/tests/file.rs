#[cfg(test)]
mod file {
    use sysora_intelligence::{
        AgentEntry, ConfigError, Kind, ProviderEntry, ProvidersFile, SECRET_KEYS,
    };

    const SECRET: &str = "sk-literal-0123456789abcdefghij";

    const FULL: &str = r#"
[providers.local]
kind = "ollama"
class = "local"
model = "llama"
endpoint = "http://127.0.0.1:11434"
num_ctx = 4096

[providers.cloud]
kind = "openai"
class = "external"
model = "gpt-model"
endpoint = "https://api.example.com/v1"
api_key = "env:OPENAI_API_KEY"
timeout_seconds = 30
max_concurrent = 3
retry_attempts = 2
max_sensitivity = "aggregate"

[providers.cloud.capabilities]
context_window = 128000
tool_calling = true

[providers.aws]
kind = "bedrock"
class = "private"
model = "anthropic.claude-3-5-sonnet-20241022-v2:0"
region = "us-east-1"
access_key_id = "env:AWS_ACCESS_KEY_ID"
secret_access_key = "file:/run/secrets/aws"
session_token = "env:AWS_SESSION_TOKEN"

[providers.aws.capabilities]
context_window = 200000

[providers.mine]
kind = "gguf"
class = "local"
model = "qwen"
binary = "/opt/llama/llama-server"
model_file = "/models/qwen.gguf"
model_sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

[agents.analyst]
provider = "cloud"
max_output_tokens = 512
session_tokens = 100000
fallbacks = ["aws", "local"]

[agents.summary]
provider = "local"
"#;

    fn parse(text: &str) -> Result<ProvidersFile, ConfigError> {
        ProvidersFile::parse(text)
    }

    #[test]
    fn a_complete_file_parses_and_round_trips_through_toml() {
        let file = parse(FULL).unwrap();
        assert_eq!(file.providers.len(), 4);
        assert_eq!(file.agents.len(), 2);
        assert_eq!(file.providers["cloud"].kind, Kind::Openai);
        assert_eq!(file.agents["analyst"].fallbacks, ["aws", "local"]);
        let again = parse(&file.to_toml().unwrap()).unwrap();
        assert_eq!(again, file);
    }

    #[test]
    fn an_empty_file_is_valid_and_means_no_provider() {
        let file = parse("").unwrap();
        assert!(file.providers.is_empty() && file.agents.is_empty());
    }

    #[test]
    fn a_literal_key_is_refused_naming_the_key_and_never_the_value() {
        for key in SECRET_KEYS {
            let text = FULL;
            let literal = format!(
                "{text}\n[providers.bad]\nkind = \"anthropic\"\nclass = \"external\"\nmodel = \"m\"\n{key} = \"{SECRET}\"\n"
            );
            let error = parse(&literal).unwrap_err();
            assert_eq!(
                error,
                ConfigError::LiteralSecret { path: format!("providers.bad.{key}") },
                "{key}"
            );
            let shown = format!("{error} {error:?}");
            assert!(!shown.contains(SECRET) && !shown.contains("0123456789"), "{shown}");
            assert!(shown.contains("env:NAME"), "{shown}");
        }
    }

    #[test]
    fn a_secret_key_that_is_not_a_string_is_invalid_without_echo() {
        let text = format!(
            "{FULL}\n[providers.odd]\nkind = \"anthropic\"\nclass = \"external\"\nmodel = \"m\"\napi_key = 12345678\n"
        );
        let error = parse(&text).unwrap_err();
        assert!(error.to_string().contains("providers.odd.api_key"), "{error}");
        assert!(!error.to_string().contains("12345678"));
    }

    #[test]
    fn wrong_types_never_echo_what_was_written() {
        let text = FULL.replace("timeout_seconds = 30", &format!("timeout_seconds = \"{SECRET}\""));
        let error = parse(&text).unwrap_err();
        assert!(error.to_string().contains("providers.cloud"), "{error}");
        assert!(!error.to_string().contains(SECRET), "{error}");
        let syntax = parse(&format!("[providers.x\nkey = \"{SECRET}\"")).unwrap_err();
        assert!(matches!(syntax, ConfigError::Syntax { .. }), "{syntax:?}");
        assert!(!syntax.to_string().contains(SECRET));
    }

    #[test]
    fn unknown_keys_sections_and_misplaced_options_are_rejected() {
        for (needle, replacement) in [
            ("model = \"llama\"", "model = \"llama\"\nsurprise = 1"),
            ("num_ctx = 4096", "num_ctx = 4096\nregion = \"us-east-1\""),
            ("class = \"local\"\nmodel = \"llama\"", "model = \"llama\""),
            ("class = \"external\"", "class = \"public\""),
            ("max_sensitivity = \"aggregate\"", "max_sensitivity = \"secret\""),
            ("[agents.summary]\nprovider = \"local\"", "[agents.summary]\nprovider = \"ghost\""),
            ("fallbacks = [\"aws\", \"local\"]", "fallbacks = [\"aws\", \"aws\"]"),
            ("fallbacks = [\"aws\", \"local\"]", "fallbacks = [\"ghost\"]"),
            ("[providers.local]", "[providers.Local]"),
            ("max_concurrent = 3", "max_concurrent = 0"),
            (
                "[providers.cloud.capabilities]\ncontext_window = 128000",
                "[providers.cloud.capabilities]\ntool_calling = true",
            ),
            ("session_tokens = 100000", "session_tokens = 0"),
        ] {
            let text = FULL.replacen(needle, replacement, 1);
            assert_ne!(text, FULL, "{needle}");
            assert!(parse(&text).is_err(), "{needle} -> {replacement}");
        }
        assert!(parse("[surprise]\nx = 1").is_err());
        assert!(parse("providers = 3").is_err());
    }

    #[test]
    fn every_kind_states_what_it_requires() {
        for (kind, missing) in [
            ("openai", "endpoint"),
            ("anthropic", "api_key"),
            ("bedrock", "region"),
            ("gguf", "binary"),
        ] {
            let text = format!(
                "[providers.p]\nkind = \"{kind}\"\nclass = \"local\"\nmodel = \"m\"\n[providers.p.capabilities]\ncontext_window = 1000\n"
            );
            let error = parse(&text).unwrap_err();
            assert!(error.to_string().contains(missing), "{kind}: {error}");
        }
    }

    #[test]
    fn editing_keeps_the_file_valid() {
        let mut file = parse(FULL).unwrap();
        let entry = ProviderEntry::new(Kind::Ollama, "local", "other");
        let mut with_endpoint = entry.clone();
        with_endpoint.endpoint = Some("http://127.0.0.1:11434".to_owned());
        assert!(file.add_provider("local", with_endpoint.clone(), false).is_err());
        file.add_provider("local", with_endpoint.clone(), true).unwrap();
        assert_eq!(file.providers["local"].model, "other");
        let mut broken = with_endpoint;
        broken.class = "galaxy".to_owned();
        assert!(file.add_provider("local", broken, true).is_err());
        assert_eq!(file.providers["local"].model, "other");
        let used = file.remove_provider("aws").unwrap_err();
        assert!(used.to_string().contains("analyst"), "{used}");
        assert!(file.remove_provider("ghost").is_err());
        file.remove_provider("mine").unwrap();
        let agent = AgentEntry { provider: "ghost".to_owned(), ..AgentEntry::default() };
        assert!(file.set_agent("new", agent).is_err());
        assert!(!file.agents.contains_key("new"));
        let agent = AgentEntry { provider: "local".to_owned(), ..AgentEntry::default() };
        file.set_agent("new", agent).unwrap();
        assert!(file.agents.contains_key("new"));
    }
}
