use std::ffi::OsString;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;
use sysora_provider::{
    Cancel, Completion, DataClass, DeclaredCapabilities, EndpointSpec, ErrorKind, Fact,
    FinishReason, Gateway, Limits, Message, Outcome, Part, Provider, ProviderError, Request,
    RetryPolicy, RoleSpec, Sensitivity, StreamEvent, ToolSpec, Usage,
};
use sysora_secret::{Redactor, Resolver, Secret, SecretRef};

use crate::server::{Body, Exchange, Expect, MockServer, Received, Reply};
use crate::transcript::Transcripts;

pub const ENV_KEY: &str = "SYSORA_CONTRACT_KEY";
pub const ENV_KEY_ID: &str = "SYSORA_CONTRACT_KEY_ID";
pub const ENV_SECRET_KEY: &str = "SYSORA_CONTRACT_SECRET_KEY";
pub const ENV_SESSION_TOKEN: &str = "SYSORA_CONTRACT_SESSION_TOKEN";
pub const KEY: &str = "sk-contract-0123456789abcdefABCDEF";
pub const KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";
pub const SECRET_KEY: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
pub const SESSION_TOKEN: &str = "IQoJb3JpZ2luX2VjEXAMPLEtokenFRAGMENT0123456789";
pub const ROTATED_KEY: &str = "sk-rotated-9876543210zyxwvuTSRQPO";
pub const ANSWER: &str = "The disk is 91% full.";
pub const DISCOVERED_CONTEXT: u32 = 8192;

#[derive(Clone, Debug)]
pub struct Credentials {
    resolver: Resolver,
    current: Arc<Mutex<String>>,
}

impl Credentials {
    pub fn new() -> Self {
        let current = Arc::new(Mutex::new(KEY.to_owned()));
        let seen = Arc::clone(&current);
        let resolver = Resolver::new(
            move |name| {
                let key = seen.lock().unwrap_or_else(PoisonError::into_inner).clone();
                match name {
                    ENV_KEY | ENV_KEY_ID => {
                        Some(OsString::from(if name == ENV_KEY_ID && key == KEY {
                            KEY_ID.to_owned()
                        } else {
                            key
                        }))
                    }
                    ENV_SECRET_KEY => Some(OsString::from(SECRET_KEY)),
                    ENV_SESSION_TOKEN => Some(OsString::from(SESSION_TOKEN)),
                    _ => None,
                }
            },
            0,
        );
        Self { resolver, current }
    }

    pub fn resolver(&self) -> Resolver {
        self.resolver.clone()
    }

    pub fn key(&self) -> SecretRef {
        reference(ENV_KEY)
    }

    pub fn key_id(&self) -> SecretRef {
        reference(ENV_KEY_ID)
    }

    pub fn secret_key(&self) -> SecretRef {
        reference(ENV_SECRET_KEY)
    }

    pub fn session_token(&self) -> SecretRef {
        reference(ENV_SESSION_TOKEN)
    }

    pub fn rotate(&self) {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        ROTATED_KEY.clone_into(&mut current);
    }

    pub fn values() -> [&'static str; 5] {
        [KEY, KEY_ID, SECRET_KEY, SESSION_TOKEN, ROTATED_KEY]
    }
}

impl Default for Credentials {
    fn default() -> Self {
        Self::new()
    }
}

fn reference(name: &str) -> SecretRef {
    SecretRef::parse(&format!("env:{name}")).expect("a valid environment reference")
}

#[derive(Clone, Copy, Debug)]
pub struct Support {
    pub streaming: bool,
    pub tools: bool,
    pub discovery: bool,
}

pub trait Harness {
    fn name(&self) -> &'static str;
    fn transcripts(&self) -> &'static str;
    fn support(&self) -> Support;
    fn build(&self, endpoint: &str, credentials: &Credentials) -> Arc<dyn Provider>;
    fn carries_credentials(&self, request: &Received, key: &str) -> bool;
    fn model(&self) -> &'static str {
        "contract-model"
    }
    fn health_proves_availability(&self) -> bool {
        true
    }
}

fn transcripts(harness: &dyn Harness) -> Transcripts {
    Transcripts::parse(
        harness.transcripts(),
        &[
            ("KEY", KEY),
            ("KEY_ID", KEY_ID),
            ("ROTATED_KEY", ROTATED_KEY),
            ("MODEL", harness.model()),
        ],
    )
}

fn script(harness: &dyn Harness, names: &[&str]) -> Vec<Exchange> {
    let all = transcripts(harness);
    names.iter().flat_map(|name| all.script(name)).collect()
}

#[derive(Clone, Copy, Debug)]
struct Options {
    attempts: u32,
    timeout: Duration,
    max_response: usize,
    declare_context: bool,
    tools: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            attempts: 1,
            timeout: Duration::from_secs(5),
            max_response: 1 << 20,
            declare_context: true,
            tools: false,
        }
    }
}

struct Rig {
    server: Option<MockServer>,
    gateway: Gateway,
    provider: Arc<dyn Provider>,
    credentials: Credentials,
}

impl Rig {
    fn new(harness: &dyn Harness, script: Vec<Exchange>, options: Options) -> Self {
        let server = MockServer::start(script);
        let url = server.url();
        Self::at(harness, Some(server), &url, options)
    }

    fn at(harness: &dyn Harness, server: Option<MockServer>, url: &str, options: Options) -> Self {
        let credentials = Credentials::new();
        let provider = harness.build(url, &credentials);
        let support = harness.support();
        let declared = DeclaredCapabilities {
            context_window: options.declare_context.then_some(DISCOVERED_CONTEXT),
            tool_calling: (options.tools && support.tools).then_some(true),
            ..DeclaredCapabilities::default()
        };
        let retry =
            RetryPolicy::new(options.attempts, Duration::from_millis(1), Duration::from_millis(4))
                .expect("a valid retry policy");
        let gateway = Gateway::builder()
            .jitter_seed(3)
            .endpoint(EndpointSpec {
                name: "p".to_owned(),
                provider: Arc::clone(&provider),
                model: harness.model().to_owned(),
                class: DataClass::Local,
                ceiling: None,
                limits: Limits {
                    timeout: options.timeout,
                    max_response_bytes: options.max_response,
                    max_concurrent: 2,
                    retry,
                },
                declared,
            })
            .role(RoleSpec {
                name: "r".to_owned(),
                provider: "p".to_owned(),
                model: None,
                budget: sysora_provider::Budget::default(),
                fallbacks: Vec::new(),
            })
            .build()
            .expect("the gateway builds");
        Self { server, gateway, provider, credentials }
    }

    fn complete(&self, request: &Request) -> Result<Completion, ProviderError> {
        self.gateway.complete("r", request, &Cancel::new())
    }

    fn finish(&mut self) -> Vec<Received> {
        self.server.take().map(MockServer::finish).unwrap_or_default()
    }
}

pub fn ask() -> Request {
    Request::new(vec![
        Message::system("You observe hosts."),
        Message::user("How full is the disk?", Sensitivity::Aggregate),
    ])
}

pub fn with_tool(mut request: Request) -> Request {
    request.tools.push(ToolSpec {
        name: "lookup_usage".to_owned(),
        description: "Return the disk usage of a path".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"]
        }),
    });
    request
}

fn silent() -> impl FnMut(&StreamEvent) -> ControlFlow<()> {
    |_| ControlFlow::Continue(())
}

pub fn gateway(
    provider: Arc<dyn Provider>,
    model: &str,
    declared: DeclaredCapabilities,
) -> Gateway {
    let retry = RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(4))
        .expect("a valid retry policy");
    Gateway::builder()
        .jitter_seed(3)
        .endpoint(EndpointSpec {
            name: "p".to_owned(),
            provider,
            model: model.to_owned(),
            class: DataClass::Local,
            ceiling: None,
            limits: Limits {
                timeout: Duration::from_secs(5),
                max_response_bytes: 1 << 20,
                max_concurrent: 2,
                retry,
            },
            declared,
        })
        .role(RoleSpec {
            name: "r".to_owned(),
            provider: "p".to_owned(),
            model: None,
            budget: sysora_provider::Budget::default(),
            fallbacks: Vec::new(),
        })
        .build()
        .expect("the gateway builds")
}

pub fn chat_round_trip(harness: &dyn Harness) {
    let mut rig = Rig::new(harness, script(harness, &["chat"]), Options::default());
    let done = rig.complete(&ask()).expect("the chat succeeds");
    assert_eq!(done.response.text(), ANSWER);
    assert_eq!(done.response.finish, FinishReason::Stop);
    assert_eq!(done.response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
    assert_eq!(done.attempts, 1);
    assert!(!done.usage_estimated);
    let received = rig.finish();
    assert_eq!(received.len(), 1);
    assert!(
        harness.carries_credentials(&received[0], KEY),
        "{}: no credential was sent",
        harness.name()
    );
    let records = rig.gateway.audit().snapshot();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, Outcome::Succeeded);
    assert_eq!(records[0].provider, "p");
}

pub fn tool_call_round_trip(harness: &dyn Harness) {
    if !harness.support().tools {
        return;
    }
    let options = Options { tools: true, ..Options::default() };
    let mut rig = Rig::new(harness, script(harness, &["tool_call", "tool_result"]), options);
    let first_request = with_tool(ask());
    let first = rig.complete(&first_request).expect("the tool call is returned");
    assert_eq!(first.response.finish, FinishReason::ToolCalls);
    let calls: Vec<_> = first.response.tool_calls().collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "lookup_usage");
    assert_eq!(calls[0].arguments, json!({"path": "/var"}));
    assert_ne!(calls[0].id, "");
    let call_id = calls[0].id.clone();
    let mut second_request = first_request.clone();
    second_request.messages.push(first.response.message.clone());
    second_request.messages.push(Message::tool_result(call_id, "91% used", Sensitivity::Aggregate));
    let second = rig.complete(&second_request).expect("the answer follows the tool result");
    assert_eq!(second.response.text(), ANSWER);
    assert_eq!(second.response.finish, FinishReason::Stop);
    assert_eq!(rig.finish().len(), 2);
}

pub fn streaming_text(harness: &dyn Harness) {
    if !harness.support().streaming {
        return;
    }
    let mut rig = Rig::new(harness, script(harness, &["stream_text"]), Options::default());
    let mut deltas = Vec::new();
    let done = rig
        .gateway
        .stream("r", &ask(), &Cancel::new(), &mut |event| {
            if let StreamEvent::Text(text) = event {
                deltas.push(text.clone());
            }
            ControlFlow::Continue(())
        })
        .expect("the stream succeeds");
    assert!(deltas.len() >= 2, "{deltas:?}");
    assert_eq!(deltas.concat(), ANSWER);
    assert_eq!(done.response.text(), ANSWER);
    assert_eq!(done.response.finish, FinishReason::Stop);
    assert_eq!(done.response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
    let received = rig.finish();
    assert!(harness.carries_credentials(&received[0], KEY));
}

pub fn streaming_tool_call(harness: &dyn Harness) {
    let support = harness.support();
    if !support.streaming || !support.tools {
        return;
    }
    let options = Options { tools: true, ..Options::default() };
    let mut rig = Rig::new(harness, script(harness, &["stream_tool_call"]), options);
    let done = rig
        .gateway
        .stream("r", &with_tool(ask()), &Cancel::new(), &mut silent())
        .expect("the stream succeeds");
    let calls: Vec<_> = done.response.tool_calls().collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "lookup_usage");
    assert_eq!(calls[0].arguments, json!({"path": "/var"}));
    assert_eq!(done.response.finish, FinishReason::ToolCalls);
    rig.finish();
}

pub fn a_stream_that_the_endpoint_cuts_short_is_an_error(harness: &dyn Harness) {
    if !harness.support().streaming {
        return;
    }
    let cut = vec![Exchange {
        expect: Expect::default(),
        reply: Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
            body: Body::Stall {
                after: b"data: {\"partial\":".to_vec(),
                pause: Duration::from_millis(1500),
            },
        },
    }];
    let options = Options { timeout: Duration::from_millis(300), ..Options::default() };
    let rig = Rig::new(harness, cut, options);
    let started = Instant::now();
    let error = rig
        .gateway
        .stream("r", &ask(), &Cancel::new(), &mut silent())
        .expect_err("a stalled stream fails");
    assert_eq!(error.kind(), ErrorKind::Timeout, "{error}");
    assert!(started.elapsed() < Duration::from_millis(1400));
}

pub fn errors_map_to_the_closed_taxonomy(harness: &dyn Harness) {
    let cases = [
        ("err_401", ErrorKind::Unauthorized, None),
        ("err_404", ErrorKind::NotFound, None),
        ("err_429", ErrorKind::RateLimited, Some(Duration::from_secs(2))),
        ("err_400_context", ErrorKind::ContextExceeded, None),
        ("err_500", ErrorKind::Unavailable, None),
    ];
    for (name, kind, retry_after) in cases {
        let mut rig = Rig::new(harness, script(harness, &[name]), Options::default());
        let error = rig.complete(&ask()).expect_err(name);
        assert_eq!(error.kind(), kind, "{}: {name}: {error}", harness.name());
        assert_eq!(error.retry_after(), retry_after, "{name}");
        rig.finish();
    }
}

pub fn an_error_that_echoes_the_key_is_redacted(harness: &dyn Harness) {
    let mut rig = Rig::new(harness, script(harness, &["err_400_echo"]), Options::default());
    let error = rig.complete(&ask()).expect_err("the endpoint refuses");
    assert_eq!(error.kind(), ErrorKind::BadRequest, "{error}");
    for value in Credentials::values() {
        assert!(!error.to_string().contains(value), "{}: {error}", harness.name());
        assert!(!format!("{error:?}").contains(value));
    }
    let received = rig.finish();
    assert!(harness.carries_credentials(&received[0], KEY));
}

pub fn a_transient_failure_is_retried_and_audited(harness: &dyn Harness) {
    let options = Options { attempts: 2, ..Options::default() };
    let mut rig = Rig::new(harness, script(harness, &["err_500", "chat"]), options);
    let done = rig.complete(&ask()).expect("the second attempt succeeds");
    assert_eq!(done.attempts, 2);
    assert_eq!(done.response.text(), ANSWER);
    let outcomes: Vec<Outcome> =
        rig.gateway.audit().snapshot().into_iter().map(|record| record.outcome).collect();
    assert_eq!(outcomes, [Outcome::Failed { kind: ErrorKind::Unavailable }, Outcome::Succeeded]);
    assert_eq!(rig.finish().len(), 2);
}

fn raw(status: u16, body: Body) -> Vec<Exchange> {
    vec![Exchange {
        expect: Expect::default(),
        reply: Reply {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body,
        },
    }]
}

pub fn a_reply_that_is_not_what_the_vendor_documents_is_invalid(harness: &dyn Harness) {
    let replies = [
        Body::Bytes(b"{this is not json".to_vec()),
        Body::Bytes(br#"{"unexpected": true}"#.to_vec()),
        Body::Bytes(b"[]".to_vec()),
        Body::Empty,
        Body::Garbage(b"this is not http\r\n\r\n".to_vec()),
    ];
    for body in replies {
        let rig = Rig::new(harness, raw(200, body.clone()), Options::default());
        let error = rig.complete(&ask()).expect_err("an invalid reply fails");
        assert_eq!(
            error.kind(),
            ErrorKind::InvalidResponse,
            "{}: {body:?}: {error}",
            harness.name()
        );
    }
}

pub fn a_reply_that_is_too_large_is_refused(harness: &dyn Harness) {
    let options = Options { max_response: 64 * 1024, ..Options::default() };
    let rig = Rig::new(harness, raw(200, Body::Oversized(2 * 1024 * 1024)), options);
    let error = rig.complete(&ask()).expect_err("an oversized reply fails");
    assert_eq!(error.kind(), ErrorKind::ResponseTooLarge, "{error}");
}

pub fn a_reply_that_never_ends_times_out(harness: &dyn Harness) {
    let stalled = raw(
        200,
        Body::Stall { after: b"{\"partial\":".to_vec(), pause: Duration::from_millis(1500) },
    );
    let options = Options { timeout: Duration::from_millis(300), ..Options::default() };
    let rig = Rig::new(harness, stalled, options);
    let started = Instant::now();
    let error = rig.complete(&ask()).expect_err("a stalled reply fails");
    assert_eq!(error.kind(), ErrorKind::Timeout, "{error}");
    assert!(started.elapsed() < Duration::from_millis(1400), "{:?}", started.elapsed());
}

pub fn an_endpoint_that_is_not_there_is_reported_as_unreachable(harness: &dyn Harness) {
    let rig = Rig::at(harness, None, &MockServer::closed(), Options::default());
    let error = rig.complete(&ask()).expect_err("nothing listens there");
    assert_eq!(error.kind(), ErrorKind::Unreachable, "{error}");
    let probe = rig.gateway.probe("p", &Cancel::new()).expect("the provider is known");
    assert_eq!(probe.health.expect_err("the endpoint is down").kind(), ErrorKind::Unreachable);
    let hangup = Rig::new(harness, raw(200, Body::Hangup), Options::default());
    assert_eq!(hangup.complete(&ask()).expect_err("no reply").kind(), ErrorKind::Unreachable);
}

pub fn health_and_discovery_report_what_was_measured(harness: &dyn Harness) {
    let support = harness.support();
    let names: Vec<&str> =
        if support.discovery { vec!["health", "discovery"] } else { vec!["health"] };
    let options = Options { declare_context: false, ..Options::default() };
    let mut rig = Rig::new(harness, script(harness, &names), options);
    let probe = rig.gateway.probe("p", &Cancel::new()).expect("the provider is known");
    let health = probe.health.expect("the endpoint is healthy");
    assert!(health.latency_millis < 5000);
    assert_eq!(
        health.model_available,
        harness.health_proves_availability().then_some(true),
        "{}",
        harness.name()
    );
    if support.discovery {
        assert_eq!(probe.capabilities.context_window, Fact::Discovered(DISCOVERED_CONTEXT));
        assert!(probe.discovery_error.is_none());
    } else {
        assert!(probe.capabilities.context_window.is_unknown());
    }
    assert_eq!(probe.class, DataClass::Local);
    assert_eq!(probe.gate.map(|(_, allowed)| allowed), [true, true, true, false]);
    assert!(!rig.finish().is_empty());
}

pub fn the_key_is_resolved_when_it_is_used(harness: &dyn Harness) {
    let mut rig = Rig::new(harness, script(harness, &["chat", "chat"]), Options::default());
    rig.complete(&ask()).expect("the first request succeeds");
    rig.credentials.rotate();
    rig.complete(&ask()).expect("the second request succeeds");
    let received = rig.finish();
    assert!(harness.carries_credentials(&received[0], KEY), "the first request used the old key");
    assert!(
        harness.carries_credentials(&received[1], ROTATED_KEY),
        "the second request did not use the rotated key"
    );
    assert!(!harness.carries_credentials(&received[1], KEY));
}

pub fn no_secret_reaches_any_output(harness: &dyn Harness) {
    let mut redactor = Redactor::new();
    for value in Credentials::values() {
        redactor.watch(&Secret::from_text(value));
    }
    let mut outputs: Vec<String> = Vec::new();
    let mut names = vec!["chat", "err_401", "err_400_echo", "health"];
    if harness.support().discovery {
        names.push("discovery");
    }
    let mut rig = Rig::new(harness, script(harness, &names), Options::default());
    let done = rig.complete(&ask()).expect("the chat succeeds");
    outputs.push(format!("{done:?} {:?}", done.response));
    for _ in 0..2 {
        let error = rig.complete(&ask()).expect_err("the endpoint refuses");
        outputs.push(format!("{error} {error:?}"));
    }
    let probe = rig.gateway.probe("p", &Cancel::new()).expect("the provider is known");
    outputs.push(format!("{probe:?}"));
    outputs.push(serde_json::to_string(&rig.gateway.audit().snapshot()).expect("serializable"));
    outputs.push(format!("{:?} {:?}", rig.gateway, rig.provider));
    let received = rig.finish();
    assert!(
        harness.carries_credentials(&received[0], KEY),
        "the credential was never sent, so the check proves nothing"
    );
    for (index, output) in outputs.iter().enumerate() {
        assert!(
            !redactor.contains(output),
            "{}: output {index} shows a secret: {output}",
            harness.name()
        );
    }
}

pub fn every_scenario(harness: &dyn Harness) {
    chat_round_trip(harness);
    tool_call_round_trip(harness);
    streaming_text(harness);
    streaming_tool_call(harness);
    a_stream_that_the_endpoint_cuts_short_is_an_error(harness);
    errors_map_to_the_closed_taxonomy(harness);
    an_error_that_echoes_the_key_is_redacted(harness);
    a_transient_failure_is_retried_and_audited(harness);
    a_reply_that_is_not_what_the_vendor_documents_is_invalid(harness);
    a_reply_that_is_too_large_is_refused(harness);
    a_reply_that_never_ends_times_out(harness);
    an_endpoint_that_is_not_there_is_reported_as_unreachable(harness);
    health_and_discovery_report_what_was_measured(harness);
    the_key_is_resolved_when_it_is_used(harness);
    no_secret_reaches_any_output(harness);
}

pub fn text_of(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            Part::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}
