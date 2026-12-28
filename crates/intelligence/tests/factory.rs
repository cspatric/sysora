#[cfg(test)]
mod factory {
    use std::ffi::OsString;

    use serde_json::json;
    use sysora_intelligence::{BuildFailure, ProvidersFile, run_test};
    use sysora_provider::{Cancel, DataClass, Message, Request, Sensitivity};
    use sysora_provider_contract::{Exchange, Expect, MockServer, Reply};
    use sysora_secret::Resolver;

    const KEY: &str = "sk-factory-0123456789abcdef";

    fn resolver() -> Resolver {
        Resolver::new(|name| (name == "FACTORY_KEY").then(|| OsString::from(KEY)), 0)
    }

    fn file(endpoint: &str) -> ProvidersFile {
        let text = format!(
            r#"
[providers.p]
kind = "openai"
class = "private"
model = "m"
endpoint = "{endpoint}/v1"
api_key = "env:FACTORY_KEY"
timeout_seconds = 5

[providers.p.capabilities]
context_window = 8192

[providers.cloud]
kind = "anthropic"
class = "external"
model = "claude-model"
api_key = "env:FACTORY_KEY"

[providers.cloud.capabilities]
context_window = 8192

[agents.analyst]
provider = "p"
max_output_tokens = 64
"#
        );
        ProvidersFile::parse(&text).unwrap()
    }

    fn models() -> Reply {
        Reply::json(200, &json!({"object": "list", "data": [{"id": "m", "object": "model"}]}))
    }

    fn exchange(reply: Reply) -> Exchange {
        Exchange { expect: Expect::default(), reply }
    }

    fn answer() -> Reply {
        Reply::json(
            200,
            &json!({"id": "c", "object": "chat.completion", "model": "m",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}}),
        )
    }

    #[test]
    fn building_makes_the_providers_and_roles_without_touching_the_network() {
        let gateway = file("http://127.0.0.1:1").build(&resolver(), None).unwrap();
        assert_eq!(gateway.provider_names().len(), 2);
        assert_eq!(gateway.role_names(), ["analyst"]);
    }

    #[test]
    fn a_bad_endpoint_or_an_unsafe_secret_route_fails_the_build_naming_the_provider() {
        let mut broken = file("http://127.0.0.1:1");
        broken.providers.get_mut("p").unwrap().endpoint =
            Some("http://192.0.2.10:8000/v1".to_owned());
        let error = broken.build(&resolver(), None).unwrap_err();
        assert!(matches!(&error, BuildFailure::Provider { name, .. } if name == "p"), "{error}");
        assert!(!error.to_string().contains(KEY));
        assert!(matches!(
            file("http://127.0.0.1:1").build(&resolver(), Some("ghost")),
            Err(BuildFailure::Unknown(_))
        ));
    }

    #[test]
    fn a_fallback_that_is_more_external_than_its_primary_fails_the_build() {
        let mut stricter = file("http://127.0.0.1:1");
        stricter.agents.get_mut("analyst").unwrap().fallbacks = vec!["cloud".to_owned()];
        assert!(matches!(stricter.build(&resolver(), None), Err(BuildFailure::Gateway(_))));
    }

    #[test]
    fn a_role_runs_through_the_gate_the_budget_and_the_adapter() {
        let expect = Expect {
            path: Some("/v1/chat/completions".to_owned()),
            json: Some(json!({"max_tokens": 64})),
            ..Expect::default()
        };
        let server = MockServer::start(vec![
            Exchange { expect, reply: answer() },
            exchange(models()),
            exchange(models()),
        ]);
        let gateway = file(&server.url()).build(&resolver(), None).unwrap();
        let ask = Request::new(vec![Message::user("hi", Sensitivity::Aggregate)]);
        let done = gateway.complete("analyst", &ask, &Cancel::new()).unwrap();
        assert_eq!(done.response.text(), "ok");
        let probe = gateway.probe("p", &Cancel::new());
        assert_eq!(probe.unwrap().class, DataClass::Private);
        server.finish();
    }

    #[test]
    fn the_test_runner_reports_health_capabilities_gate_and_a_tiny_request() {
        let server =
            MockServer::start(vec![exchange(models()), exchange(models()), exchange(answer())]);
        let report =
            run_test(&file(&server.url()), "p", &resolver(), &Cancel::new(), true).unwrap();
        assert!(report.passed(), "{report:?}");
        assert_eq!(report.model_available, Some(true));
        assert_eq!(report.class, "private");
        assert_eq!(report.ceiling, "restricted");
        assert_eq!(
            report.gate.iter().map(|line| line.allowed).collect::<Vec<_>>(),
            [true, true, true, false]
        );
        assert_eq!(report.request.as_ref().unwrap().detail, "ok");
        assert!(report.health.latency_millis.unwrap() < 5000);
        let shown = serde_json::to_string(&report).unwrap();
        assert!(!shown.contains(KEY), "{shown}");
        server.finish();
    }

    #[test]
    fn the_test_runner_reports_an_unreachable_endpoint_as_a_failed_check_not_a_crash() {
        let mut down = file(&MockServer::closed());
        down.providers.get_mut("p").unwrap().timeout_seconds = Some(1);
        let report = run_test(&down, "p", &resolver(), &Cancel::new(), true).unwrap();
        assert!(!report.passed());
        assert!(report.health.detail.contains("unreachable"), "{report:?}");
        assert!(!report.request.unwrap().ok);
    }
}
