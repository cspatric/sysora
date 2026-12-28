#[cfg(test)]
mod behaviour {
    use std::fmt::Write as _;
    use std::ops::ControlFlow;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::{Value, json};
    use sysora_provider::{
        CallOptions, Cancel, DeclaredCapabilities, ErrorKind, Fact, Gateway, Provider,
        ResponseFormat, StreamEvent,
    };
    use sysora_provider_anthropic::{AnthropicConfig, AnthropicProvider};
    use sysora_provider_contract::{Body, Exchange, Expect, MockServer, Reply, suite};
    use sysora_secret::{Resolver, SecretRef};

    const KEY: &str = "sk-ant-behaviour-0123456789";

    fn resolver() -> Resolver {
        Resolver::new(|name| (name == "BEHAVIOUR_KEY").then(|| std::ffi::OsString::from(KEY)), 0)
    }

    fn provider(
        server: &MockServer,
        adjust: impl FnOnce(&mut AnthropicConfig),
    ) -> Arc<AnthropicProvider> {
        let mut config = AnthropicConfig::new(SecretRef::parse("env:BEHAVIOUR_KEY").unwrap())
            .with_endpoint(server.url());
        adjust(&mut config);
        Arc::new(AnthropicProvider::new(config, resolver()).unwrap())
    }

    fn gateway(provider: Arc<AnthropicProvider>) -> Gateway {
        let declared = DeclaredCapabilities {
            context_window: Some(8192),
            structured_output: Some(true),
            ..Default::default()
        };
        suite::gateway(provider, "m", declared)
    }

    fn exchange(reply: Reply) -> Exchange {
        Exchange { expect: Expect::default(), reply }
    }

    fn answer(text: &str) -> Reply {
        Reply::json(
            200,
            &json!({
                "type": "message", "role": "assistant", "model": "m",
                "content": [{"type": "text", "text": text}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 3, "output_tokens": 2}
            }),
        )
    }

    fn sse(events: &[Value]) -> Reply {
        let mut text = String::new();
        for event in events {
            let name = event["type"].as_str().unwrap_or("message");
            let _ = write!(text, "event: {name}\ndata: {event}\n\n");
        }
        Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
            body: Body::Bytes(text.into_bytes()),
        }
    }

    fn start() -> Value {
        json!({"type": "message_start", "message": {"model": "m", "usage": {"input_tokens": 3}}})
    }

    fn delta(text: &str) -> Value {
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}})
    }

    fn options() -> CallOptions {
        CallOptions::new(Duration::from_secs(5), 1 << 20)
    }

    #[test]
    fn the_key_the_version_and_the_system_prompt_are_sent_as_documented() {
        let expect = Expect {
            method: Some("POST".to_owned()),
            path: Some("/v1/messages".to_owned()),
            headers: vec![
                ("x-api-key".to_owned(), KEY.to_owned()),
                ("anthropic-version".to_owned(), "2024-01-01".to_owned()),
            ],
            headers_absent: vec!["authorization".to_owned()],
            json: Some(json!({"system": "You observe hosts."})),
            ..Expect::default()
        };
        let server = MockServer::start(vec![Exchange { expect, reply: answer("ok") }]);
        let gateway = gateway(provider(&server, |config| config.version = "2024-01-01".to_owned()));
        gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        let received = server.finish();
        let roles: Vec<&str> = received[0].json().unwrap()["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|message| message["role"].as_str())
            .map(|role| if role == "user" { "user" } else { "other" })
            .collect();
        assert_eq!(roles, ["user"]);
    }

    #[test]
    fn a_request_for_json_is_refused_before_anything_is_sent() {
        let server = MockServer::start(vec![]);
        let gateway = gateway(provider(&server, |_| {}));
        let mut request = suite::ask();
        request.response_format = ResponseFormat::JsonObject;
        let error = gateway.complete("r", &request, &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(server.received().is_empty());
        server.finish();
    }

    #[test]
    fn a_model_that_does_not_exist_is_reported_as_unavailable_and_discovery_says_not_found() {
        let missing = Reply::json(
            404,
            &json!({"type": "error", "error": {"type": "not_found_error", "message": "model: m"}}),
        );
        let server = MockServer::start(vec![exchange(missing.clone()), exchange(missing)]);
        let provider = provider(&server, |_| {});
        assert_eq!(provider.health("m", &options()).unwrap().model_available, Some(false));
        assert_eq!(provider.discover("m", &options()).unwrap_err().kind(), ErrorKind::NotFound);
        server.finish();
    }

    #[test]
    fn a_model_name_with_odd_characters_cannot_change_the_path() {
        let ok = Reply::json(200, &json!({"type": "model", "id": "x"}));
        let expect =
            Expect { path: Some("/v1/models/a%2Fb%3Fc%3Dd%23e".to_owned()), ..Expect::default() };
        let server = MockServer::start(vec![Exchange { expect, reply: ok }]);
        let health = provider(&server, |_| {}).health("a/b?c=d#e", &options()).unwrap();
        assert_eq!(health.model_available, Some(true));
        server.finish();
    }

    #[test]
    fn discovery_reads_the_limits_the_record_carries_and_nothing_else() {
        let full =
            json!({"type": "model", "id": "m", "max_input_tokens": 200_000, "max_tokens": 64_000});
        let bare = json!({"type": "model", "id": "m"});
        let server = MockServer::start(vec![
            exchange(Reply::json(200, &full)),
            exchange(Reply::json(200, &bare)),
        ]);
        let provider = provider(&server, |_| {});
        let capabilities = provider.discover("m", &options()).unwrap();
        assert_eq!(capabilities.context_window, Fact::Discovered(200_000));
        assert_eq!(capabilities.max_output_tokens, Fact::Discovered(64_000));
        assert!(capabilities.tool_calling.is_unknown());
        let none = provider.discover("m", &options()).unwrap();
        assert!(none.context_window.is_unknown() && none.max_output_tokens.is_unknown());
        server.finish();
    }

    #[test]
    fn an_overloaded_service_is_unavailable() {
        let reply = Reply::json(
            529,
            &json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}),
        );
        let server = MockServer::start(vec![exchange(reply)]);
        let error = gateway(provider(&server, |_| {}))
            .complete("r", &suite::ask(), &Cancel::new())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unavailable);
        assert_eq!(error.status(), Some(529));
        server.finish();
    }

    #[test]
    fn an_error_event_in_the_middle_of_a_stream_is_reported_after_the_text_was_delivered() {
        let failure = json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}});
        let server = MockServer::start(vec![exchange(sse(&[start(), delta("Hi"), failure]))]);
        let mut seen = Vec::new();
        let error = gateway(provider(&server, |_| {}))
            .stream("r", &suite::ask(), &Cancel::new(), &mut |event| {
                seen.push(event.clone());
                ControlFlow::Continue(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unavailable);
        assert!(seen.contains(&StreamEvent::Text("Hi".to_owned())));
        assert_eq!(server.finish().len(), 1);
    }

    #[test]
    fn a_stream_without_a_stop_is_an_invalid_reply() {
        let server = MockServer::start(vec![exchange(sse(&[start(), delta("Hi")]))]);
        let error = gateway(provider(&server, |_| {}))
            .stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Continue(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
        server.finish();
    }

    #[test]
    fn a_stream_may_end_with_the_stop_reason_and_no_message_stop() {
        let stop = json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 1}});
        let server = MockServer::start(vec![exchange(sse(&[start(), delta("Hi"), stop]))]);
        let done = gateway(provider(&server, |_| {}))
            .stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Continue(()))
            .unwrap();
        assert_eq!(done.response.text(), "Hi");
        server.finish();
    }

    #[test]
    fn a_consumer_that_stops_the_stream_ends_the_call_as_cancelled() {
        let server =
            MockServer::start(vec![exchange(sse(&[start(), delta("Hi"), delta(" there")]))]);
        let error = gateway(provider(&server, |_| {}))
            .stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Break(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        drop(server);
    }

    #[test]
    fn a_key_is_refused_for_a_clear_text_endpoint_on_another_host() {
        let config = AnthropicConfig::new(SecretRef::parse("env:BEHAVIOUR_KEY").unwrap())
            .with_endpoint("http://192.0.2.10:8080");
        assert_eq!(
            AnthropicProvider::new(config, resolver()).unwrap_err().kind(),
            ErrorKind::Misconfigured
        );
    }

    #[test]
    fn a_missing_key_variable_fails_the_call_before_anything_is_sent() {
        let server = MockServer::start(vec![]);
        let gateway = gateway(provider(&server, |config| {
            config.key = SecretRef::parse("env:SYSORA_ABSENT_KEY").unwrap();
        }));
        let error = gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Credential);
        assert!(server.received().is_empty());
        server.finish();
    }
}
