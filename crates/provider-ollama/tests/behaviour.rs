#[cfg(test)]
mod behaviour {
    use std::fmt::Write as _;
    use std::ops::ControlFlow;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;
    use sysora_provider::{
        CallOptions, Cancel, DeclaredCapabilities, ErrorKind, Fact, Gateway, Provider, StreamEvent,
        ToolChoice,
    };
    use sysora_provider_contract::{Exchange, Expect, MockServer, Reply, suite};
    use sysora_provider_ollama::{OllamaConfig, OllamaProvider};
    use sysora_secret::{Resolver, SecretRef};

    fn provider(
        server: &MockServer,
        adjust: impl FnOnce(&mut OllamaConfig),
    ) -> Arc<OllamaProvider> {
        let mut config = OllamaConfig::new(server.url());
        adjust(&mut config);
        Arc::new(OllamaProvider::new(config, Resolver::new(|_| None, 0)).unwrap())
    }

    fn gateway(provider: Arc<OllamaProvider>) -> Gateway {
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
                "message": {"role": "assistant", "content": text},
                "done_reason": "stop",
                "done": true,
                "prompt_eval_count": 3,
                "eval_count": 2
            }),
        )
    }

    fn ndjson(lines: &[serde_json::Value]) -> Reply {
        let mut text = String::new();
        for line in lines {
            let _ = writeln!(text, "{line}");
        }
        Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/x-ndjson".to_owned())],
            body: sysora_provider_contract::Body::Bytes(text.into_bytes()),
        }
    }

    fn options() -> CallOptions {
        CallOptions::new(Duration::from_secs(5), 1 << 20)
    }

    #[test]
    fn the_configured_window_is_sent_with_every_request() {
        let server = MockServer::start(vec![exchange(answer("ok"))]);
        let gateway = gateway(provider(&server, |config| config.num_ctx = Some(16_384)));
        gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        let received = server.finish();
        assert_eq!(received[0].json().unwrap()["options"]["num_ctx"], 16_384);
    }

    #[test]
    fn no_window_means_no_context_option() {
        let server = MockServer::start(vec![exchange(answer("ok"))]);
        let gateway = gateway(provider(&server, |_| {}));
        gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        let received = server.finish();
        let body = received[0].json().unwrap();
        assert!(body["options"].get("num_ctx").is_none(), "{body}");
        assert!(body["options"].get("num_predict").is_some(), "{body}");
    }

    #[test]
    fn a_request_that_requires_a_tool_call_is_refused_before_anything_is_sent() {
        let server = MockServer::start(vec![]);
        let declared = DeclaredCapabilities {
            context_window: Some(8192),
            tool_calling: Some(true),
            ..Default::default()
        };
        let gateway = suite::gateway(provider(&server, |_| {}), "m", declared);
        let mut request = suite::with_tool(suite::ask());
        request.tool_choice = ToolChoice::Required;
        let error = gateway.complete("r", &request, &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(server.received().is_empty());
        server.finish();
    }

    #[test]
    fn a_model_that_is_not_installed_is_reported_as_unavailable() {
        let tags = json!({"models": [{"name": "another:latest", "model": "another:latest"}]});
        let server = MockServer::start(vec![exchange(Reply::json(200, &tags))]);
        let health = provider(&server, |_| {}).health("m", &options()).unwrap();
        assert_eq!(health.model_available, Some(false));
        server.finish();
    }

    #[test]
    fn show_reports_the_capabilities_a_newer_server_lists_and_leaves_the_rest_unknown() {
        let show = json!({
            "parameters": "num_ctx 4096",
            "capabilities": ["completion", "tools", "vision"]
        });
        let bare = json!({"modelfile": "FROM x"});
        let server = MockServer::start(vec![
            exchange(Reply::json(200, &show)),
            exchange(Reply::json(200, &bare)),
        ]);
        let provider = provider(&server, |_| {});
        let full = provider.discover("m", &options()).unwrap();
        assert_eq!(full.context_window, Fact::Discovered(4096));
        assert_eq!(full.tool_calling, Fact::Discovered(true));
        assert_eq!(full.vision, Fact::Discovered(true));
        assert!(full.structured_output.is_unknown() && full.streaming.is_unknown());
        let none = provider.discover("m", &options()).unwrap();
        assert!(none.context_window.is_unknown() && none.tool_calling.is_unknown());
        server.finish();
    }

    #[test]
    fn show_for_a_model_that_is_not_installed_is_not_found() {
        let reply =
            Reply::json(404, &json!({"error": "model \"m\" not found, try pulling it first"}));
        let server = MockServer::start(vec![exchange(reply)]);
        let error = provider(&server, |_| {}).discover("m", &options()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound);
        server.finish();
    }

    #[test]
    fn an_error_in_the_middle_of_a_stream_is_reported_after_the_text_was_delivered() {
        let lines = [
            json!({"message": {"content": "Hi"}, "done": false}),
            json!({"error": "llama runner process has terminated: exit status 2"}),
        ];
        let server = MockServer::start(vec![exchange(ndjson(&lines))]);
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
    fn a_stream_that_just_stops_is_an_invalid_reply() {
        let lines = [json!({"message": {"content": "Hi"}, "done": false})];
        let server = MockServer::start(vec![exchange(ndjson(&lines))]);
        let gateway = gateway(provider(&server, |_| {}));
        let error = gateway
            .stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Continue(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
        server.finish();
    }

    #[test]
    fn a_consumer_that_stops_the_stream_ends_the_call_as_cancelled() {
        let lines = [
            json!({"message": {"content": "Hi"}, "done": false}),
            json!({"message": {"content": " there"}, "done": false}),
        ];
        let server = MockServer::start(vec![exchange(ndjson(&lines))]);
        let gateway = gateway(provider(&server, |_| {}));
        let error = gateway
            .stream("r", &suite::ask(), &Cancel::new(), &mut |_| ControlFlow::Break(()))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        drop(server);
    }

    #[test]
    fn a_key_is_refused_for_a_clear_text_endpoint_on_another_host() {
        let mut config = OllamaConfig::new("http://192.0.2.10:11434");
        config.key = Some(SecretRef::parse("env:OLLAMA_KEY").unwrap());
        let error = OllamaProvider::new(config, Resolver::new(|_| None, 0)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Misconfigured);
    }
}
