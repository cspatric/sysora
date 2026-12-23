#[cfg(test)]
mod behaviour {
    use std::ffi::OsString;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;
    use sysora_provider::{
        CallOptions, Cancel, DeclaredCapabilities, ErrorKind, Gateway, Provider, ResponseFormat,
        ToolChoice,
    };
    use sysora_provider_bedrock::sigv4::{self, Input};
    use sysora_provider_bedrock::{BedrockConfig, BedrockProvider};
    use sysora_provider_contract::{Exchange, Expect, MockServer, Received, Reply, suite};
    use sysora_secret::{Resolver, SecretRef};

    const KEY_ID: &str = "AKIDBEHAVIOUR0123456";
    const SECRET: &str = "behaviour-secret-access-key-0123456789";
    const TOKEN: &str = "behaviour-session-token-FQoGZXIvYXdzEJr";
    const NOW: u64 = 1_440_938_160;

    fn resolver() -> Resolver {
        Resolver::new(
            |name| match name {
                "B_KEY_ID" => Some(OsString::from(KEY_ID)),
                "B_SECRET" => Some(OsString::from(SECRET)),
                "B_TOKEN" => Some(OsString::from(TOKEN)),
                "B_BAD_ID" => Some(OsString::from("AKID/with/slashes")),
                "B_EMPTY" => Some(OsString::from("")),
                _ => None,
            },
            0,
        )
    }

    fn reference(name: &str) -> SecretRef {
        SecretRef::parse(&format!("env:{name}")).unwrap()
    }

    fn config(server: &MockServer) -> BedrockConfig {
        BedrockConfig::new("us-east-1", reference("B_KEY_ID"), reference("B_SECRET"))
            .with_endpoint(server.url())
    }

    fn provider(config: BedrockConfig) -> Arc<BedrockProvider> {
        Arc::new(BedrockProvider::new(config, resolver()).unwrap().with_clock(|| Some(NOW)))
    }

    fn gateway(provider: Arc<BedrockProvider>, model: &str) -> Gateway {
        let declared = DeclaredCapabilities { context_window: Some(8192), ..Default::default() };
        suite::gateway(provider, model, declared)
    }

    fn exchange(reply: Reply) -> Exchange {
        Exchange { expect: Expect::default(), reply }
    }

    fn answer() -> Reply {
        Reply::json(
            200,
            &json!({
                "output": {"message": {"role": "assistant", "content": [{"text": "ok"}]}},
                "stopReason": "end_turn",
                "usage": {"inputTokens": 3, "outputTokens": 2, "totalTokens": 5}
            }),
        )
    }

    fn options() -> CallOptions {
        CallOptions::new(Duration::from_secs(5), 1 << 20)
    }

    fn resign(received: &Received, secret: &str, key_id: &str) -> String {
        let authorization = received.header("authorization").expect("an authorization header");
        let signed = authorization
            .split("SignedHeaders=")
            .nth(1)
            .and_then(|rest| rest.split(',').next())
            .expect("a signed headers list");
        let headers: Vec<(&str, &str)> = signed
            .split(';')
            .filter(|name| *name != "x-amz-date")
            .map(|name| (name, received.header(name).expect("a signed header was sent")))
            .collect();
        sigv4::sign(&Input {
            method: &received.method,
            path: &received.path,
            query: "",
            headers: &headers,
            payload: &received.body,
            region: "us-east-1",
            service: "bedrock",
            access_key_id: key_id,
            secret_access_key: secret.as_bytes(),
            unix_seconds: NOW,
        })
        .expect("the request can be signed")
        .authorization
    }

    #[test]
    fn what_is_signed_is_exactly_what_was_sent() {
        let server = MockServer::start(vec![exchange(answer())]);
        let gateway = gateway(provider(config(&server)), "contract-model");
        gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        let received = server.finish();
        let sent = &received[0];
        assert_eq!(sent.header("x-amz-date"), Some("20150830T123600Z"));
        assert_eq!(sent.header("x-amz-security-token"), None);
        assert_eq!(sent.header("content-type"), Some("application/json"));
        let authorization = sent.header("authorization").unwrap();
        assert!(
            authorization.starts_with(&format!(
                "AWS4-HMAC-SHA256 Credential={KEY_ID}/20150830/us-east-1/bedrock/aws4_request, \
                 SignedHeaders=content-type;host;x-amz-date, Signature="
            )),
            "{authorization}"
        );
        assert_eq!(resign(sent, SECRET, KEY_ID), authorization);
        assert_ne!(resign(sent, "another-secret", KEY_ID), authorization);
        assert!(!authorization.contains(SECRET));
    }

    #[test]
    fn a_session_token_is_sent_and_signed() {
        let server = MockServer::start(vec![exchange(answer())]);
        let config = config(&server).with_session_token(reference("B_TOKEN"));
        let gateway = gateway(provider(config), "contract-model");
        gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        let received = server.finish();
        let sent = &received[0];
        assert_eq!(sent.header("x-amz-security-token"), Some(TOKEN));
        let authorization = sent.header("authorization").unwrap();
        assert!(
            authorization
                .contains("SignedHeaders=content-type;host;x-amz-date;x-amz-security-token,"),
            "{authorization}"
        );
        assert_eq!(resign(sent, SECRET, KEY_ID), authorization);
    }

    #[test]
    fn a_model_id_with_a_colon_is_one_encoded_path_segment_and_signed_twice_encoded() {
        let model = "anthropic.claude-3-5-sonnet-20241022-v2:0";
        let expect = Expect {
            method: Some("POST".to_owned()),
            path: Some("/model/anthropic.claude-3-5-sonnet-20241022-v2%3A0/converse".to_owned()),
            ..Expect::default()
        };
        let server = MockServer::start(vec![Exchange { expect, reply: answer() }]);
        let gateway = gateway(provider(config(&server)), model);
        gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        let received = server.finish();
        assert_eq!(
            resign(&received[0], SECRET, KEY_ID),
            received[0].header("authorization").unwrap()
        );
    }

    #[test]
    fn a_hostile_model_id_cannot_leave_its_path_segment() {
        let model = "../../x?y=1#z";
        let expect = Expect {
            path: Some("/model/..%2F..%2Fx%3Fy%3D1%23z/converse".to_owned()),
            ..Expect::default()
        };
        let server = MockServer::start(vec![Exchange { expect, reply: answer() }]);
        let gateway = gateway(provider(config(&server)), model);
        gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap();
        server.finish();
    }

    #[test]
    fn requests_the_api_cannot_express_are_refused_before_anything_is_sent() {
        let server = MockServer::start(vec![]);
        let gateway = gateway(provider(config(&server)), "m");
        let mut json_mode = suite::ask();
        json_mode.response_format = ResponseFormat::JsonObject;
        let error = gateway.complete("r", &json_mode, &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        let mut forbidden = suite::with_tool(suite::ask());
        forbidden.tool_choice = ToolChoice::None;
        let declared = DeclaredCapabilities {
            context_window: Some(8192),
            tool_calling: Some(true),
            ..Default::default()
        };
        let with_tools = suite::gateway(provider(config(&server)), "m", declared);
        let error = with_tools.complete("r", &forbidden, &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(server.received().is_empty());
        server.finish();
    }

    #[test]
    fn streaming_is_not_offered_and_asking_for_it_is_an_error_not_a_silent_fallback() {
        let server = MockServer::start(vec![]);
        let provider = provider(config(&server));
        assert!(!provider.can_stream());
        let gateway = gateway(provider, "m");
        let error =
            gateway
                .stream("r", &suite::ask(), &Cancel::new(), &mut |_| {
                    std::ops::ControlFlow::Continue(())
                })
                .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(server.received().is_empty());
        server.finish();
    }

    #[test]
    fn credentials_that_are_missing_or_malformed_fail_before_any_request_and_never_show_values() {
        let server = MockServer::start(vec![]);
        for (id, secret, expected) in [
            ("B_MISSING", "B_SECRET", "B_MISSING"),
            ("B_KEY_ID", "B_MISSING", "B_MISSING"),
            ("B_BAD_ID", "B_SECRET", "access key id"),
            ("B_KEY_ID", "B_EMPTY", "B_EMPTY"),
        ] {
            let config = BedrockConfig::new("us-east-1", reference(id), reference(secret))
                .with_endpoint(server.url());
            let gateway = gateway(provider(config), "m");
            let error = gateway.complete("r", &suite::ask(), &Cancel::new()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Credential, "{id} {secret}: {error}");
            assert!(error.to_string().contains(expected), "{error}");
            assert!(!error.to_string().contains("slashes"), "{error}");
        }
        let config = config(&server).with_session_token(reference("B_EMPTY"));
        let error = gateway(provider(config), "m")
            .complete("r", &suite::ask(), &Cancel::new())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Credential);
        assert!(server.received().is_empty());
        server.finish();
    }

    #[test]
    fn a_clock_that_does_not_know_the_time_stops_the_request() {
        let server = MockServer::start(vec![]);
        let provider = Arc::new(
            BedrockProvider::new(config(&server), resolver()).unwrap().with_clock(|| None),
        );
        let error =
            gateway(provider, "m").complete("r", &suite::ask(), &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Misconfigured);
        assert!(server.received().is_empty());
        server.finish();
    }

    #[test]
    fn an_error_that_echoes_every_credential_is_redacted() {
        let body = format!("{{\"message\": \"bad {KEY_ID} and {SECRET} and {TOKEN}\"}}");
        let reply = Reply {
            status: 400,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: sysora_provider_contract::Body::Bytes(body.into_bytes()),
        };
        let server = MockServer::start(vec![exchange(reply)]);
        let config = config(&server).with_session_token(reference("B_TOKEN"));
        let error = gateway(provider(config), "m")
            .complete("r", &suite::ask(), &Cancel::new())
            .unwrap_err();
        let shown = format!("{error} {error:?}");
        for value in [KEY_ID, SECRET, TOKEN] {
            assert!(!shown.contains(value), "{shown}");
        }
        assert!(shown.contains("[redacted]"), "{shown}");
        server.finish();
    }

    #[test]
    fn the_health_probe_reads_the_status_the_service_gives_to_an_empty_conversation() {
        let refused = || Reply::json(400, &json!({"message": "1 validation error detected"}));
        let cases = [
            (refused(), Ok(None)),
            (Reply::json(404, &json!({"message": "no such model"})), Ok(Some(false))),
            (answer(), Ok(None)),
            (Reply::json(403, &json!({"message": "denied"})), Err(ErrorKind::Unauthorized)),
            (Reply::json(503, &json!({"message": "busy"})), Err(ErrorKind::Unavailable)),
        ];
        for (reply, expected) in cases {
            let expect = Expect { json: Some(json!({"messages": []})), ..Expect::default() };
            let server = MockServer::start(vec![Exchange { expect, reply }]);
            let result = provider(config(&server)).health("m", &options());
            match expected {
                Ok(available) => assert_eq!(result.unwrap().model_available, available),
                Err(kind) => assert_eq!(result.unwrap_err().kind(), kind),
            }
            server.finish();
        }
    }

    #[test]
    fn discovery_makes_no_request_and_claims_nothing() {
        let server = MockServer::start(vec![]);
        let found = provider(config(&server)).discover("m", &options()).unwrap();
        assert!(found.context_window.is_unknown());
        assert!(found.tool_calling.is_unknown());
        assert!(server.received().is_empty());
        server.finish();
    }
}
