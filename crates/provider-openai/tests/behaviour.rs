#[cfg(test)]
mod behaviour {
    use std::fmt::Write as _;
    use std::ops::ControlFlow;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::{Value, json};
    use sysora_provider::{
        CallOptions, Cancel, DeclaredCapabilities, ErrorKind, Fact, Provider, StreamEvent,
    };
    use sysora_provider_contract::{Body, Exchange, Expect, MockServer, Reply, suite};
    use sysora_provider_openai::{OpenAiConfig, OpenAiProvider, TokenField};
    use sysora_secret::{Resolver, SecretRef};

    fn provider(
        server: &MockServer,
        adjust: impl FnOnce(&mut OpenAiConfig),
    ) -> Arc<OpenAiProvider> {
        let mut config = OpenAiConfig::new(format!("{}/v1", server.url()));
        adjust(&mut config);
        Arc::new(OpenAiProvider::new(config, Resolver::new(|_| None, 0)).unwrap())
    }

    fn gateway(provider: Arc<OpenAiProvider>) -> sysora_provider::Gateway {
        let declared = DeclaredCapabilities { context_window: Some(8192), ..Default::default() };
        suite::gateway(provider, "m", declared)
    }

    fn exchange(reply: Reply) -> Exchange {
        Exchange { expect: Expect::default(), reply }
    }

    fn answer(text: &str) -> Reply {
        Reply::json(
            200,
            &json!({
                "model": "m",
                "choices": [{"message": {"content": text}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 3, "completion_tokens": 2}
            }),
        )
    }

    fn sse(frames: &[Value]) -> Reply {
        let mut text = String::new();
        for frame in frames {
            match frame {
                Value::String(raw) => {
                    let _ = write!(text, "{raw}\n\n");
                }
                other => {
                    let _ = write!(text, "data: {other}\n\n");
                }
            }
        }
        Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
            body: Body::Bytes(text.into_bytes()),
        }
    }

    fn delta(text: &str) -> Value {
        json!({"choices": [{"delta": {"content": text}}]})
    }

    fn options() -> CallOptions {
        CallOptions::new(Duration::from_secs(5), 1 << 20)
    }

    #[test]
    fn no_key_means_no_authorization_header() {
        let expect =
            Expect { headers_absent: vec!["authorization".to_owned()], ..Expect::default() };
        let server = MockServer::start(vec![Exchange { expect, reply: answer("ok") }]);
        let gateway = gateway(provider(&server, |_| {}));
        let done = gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        assert_eq!(done.response.text(), "ok");
        server.finish();
    }

    #[test]
    fn the_output_limit_goes_into_the_configured_field() {
        for (field, name, other) in [
            (TokenField::MaxTokens, "max_tokens", "max_completion_tokens"),
            (TokenField::MaxCompletionTokens, "max_completion_tokens", "max_tokens"),
        ] {
            let server = MockServer::start(vec![exchange(answer("ok"))]);
            let gateway = gateway(provider(&server, |config| config.token_field = field));
            let mut request = suite::ask();
            request.max_output_tokens = Some(64);
            gateway.complete("r", &request, &Cancel::new()).unwrap();
            let received = server.finish();
            let body = received[0].json().unwrap();
            assert_eq!(body[name], 64);
            assert!(body.get(other).is_none(), "{body}");
        }
    }

    #[test]
    fn a_model_that_is_not_listed_is_reported_as_unavailable() {
        let list = json!({"object": "list", "data": [{"id": "another", "object": "model"}]});
        let server = MockServer::start(vec![exchange(Reply::json(200, &list))]);
        let health = provider(&server, |_| {}).health("m", &options()).unwrap();
        assert_eq!(health.model_available, Some(false));
        server.finish();
    }

    #[test]
    fn an_endpoint_without_a_model_list_is_reachable_and_unchecked() {
        for status in [404, 405, 501] {
            let reply = Reply::json(status, &json!({"error": {"message": "no such route"}}));
            let server = MockServer::start(vec![exchange(reply.clone()), exchange(reply)]);
            let provider = provider(&server, |_| {});
            let health = provider.health("m", &options()).unwrap();
            assert_eq!(health.model_available, None, "{status}");
            let capabilities = provider.discover("m", &options()).unwrap();
            assert!(capabilities.context_window.is_unknown());
            server.finish();
        }
    }

    #[test]
    fn a_server_error_on_the_model_list_is_an_error_and_not_a_guess() {
        let reply = Reply::json(500, &json!({"error": {"message": "boom"}}));
        let server = MockServer::start(vec![exchange(reply)]);
        let error = provider(&server, |_| {}).health("m", &options()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unavailable);
        server.finish();
    }

    #[test]
    fn discovery_reads_the_context_length_that_vllm_reports() {
        let list = json!({"data": [{"id": "m", "max_model_len": 32768}, {"id": "o"}]});
        let server = MockServer::start(vec![exchange(Reply::json(200, &list))]);
        let capabilities = provider(&server, |_| {}).discover("m", &options()).unwrap();
        assert_eq!(capabilities.context_window, Fact::Discovered(32768));
        assert!(capabilities.tool_calling.is_unknown());
        server.finish();
    }

    #[test]
    fn a_stream_may_end_with_a_finish_reason_and_no_done_marker() {
        let finish = json!({"choices": [{"delta": {}, "finish_reason": "stop"}]});
        let server = MockServer::start(vec![exchange(sse(&[delta("Hi"), finish]))]);
        let gateway = gateway(provider(&server, |_| {}));
        let done =
            gateway.stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Continue(()));
        assert_eq!(done.unwrap().response.text(), "Hi");
        server.finish();
    }

    #[test]
    fn a_stream_that_just_stops_is_an_invalid_reply() {
        let server = MockServer::start(vec![exchange(sse(&[delta("Hi")]))]);
        let gateway = gateway(provider(&server, |_| {}));
        let error = gateway
            .stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Continue(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse, "{error}");
        server.finish();
    }

    #[test]
    fn an_error_in_the_middle_of_a_stream_is_reported_after_the_text_was_delivered() {
        let failure =
            json!({"error": {"message": "The server had an error", "type": "server_error"}});
        let server = MockServer::start(vec![exchange(sse(&[delta("Hi"), failure]))]);
        let gateway = gateway(provider(&server, |_| {}));
        let mut seen = Vec::new();
        let error = gateway
            .stream("r", &suite::ask(), &Cancel::new(), &mut |event| {
                seen.push(event.clone());
                ControlFlow::Continue(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unavailable);
        assert_eq!(seen, [StreamEvent::Text("Hi".to_owned())]);
        assert_eq!(server.finish().len(), 1);
    }

    #[test]
    fn a_consumer_that_stops_the_stream_ends_the_call_as_cancelled() {
        let server = MockServer::start(vec![exchange(sse(&[delta("Hi"), delta(" there")]))]);
        let gateway = gateway(provider(&server, |_| {}));
        let error = gateway
            .stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Break(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        drop(server);
    }

    #[test]
    fn a_key_is_refused_for_a_clear_text_endpoint_on_another_host() {
        let mut config = OpenAiConfig::new("http://192.0.2.10:8000/v1");
        config.key = Some(SecretRef::parse("env:OPENAI_KEY").unwrap());
        let error = OpenAiProvider::new(config, Resolver::new(|_| None, 0)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Misconfigured);
    }

    #[test]
    fn a_missing_key_variable_fails_the_call_before_anything_is_sent() {
        let server = MockServer::start(vec![]);
        let gateway = gateway(provider(&server, |config| {
            config.key = Some(SecretRef::parse("env:SYSORA_ABSENT_KEY").unwrap());
        }));
        let error = gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Credential);
        assert!(error.message().contains("SYSORA_ABSENT_KEY"), "{error}");
        assert!(server.received().is_empty());
        server.finish();
    }
}
