#[cfg(test)]
mod double {
    use std::collections::VecDeque;
    use std::fmt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use sysora_provider::{
        CallOptions, Cleared, Clock, Fact, FinishReason, Health, Limits, Message,
        ModelCapabilities, Part, Provider, ProviderError, Request, Response, RetryPolicy, Role,
        Sink, StreamEvent, Usage,
    };
    use sysora_telemetry::Timestamp;

    pub enum Step {
        Answer(Response),
        Fail(ProviderError),
        Stream(Vec<StreamEvent>, Option<ProviderError>),
        Slow(Duration, Response),
    }

    pub struct Scripted {
        steps: Mutex<VecDeque<Step>>,
        received: Mutex<Vec<Request>>,
        pub completes: AtomicUsize,
        pub discoveries: AtomicUsize,
        discovery: Mutex<Option<ModelCapabilities>>,
        streaming: bool,
        in_flight: AtomicUsize,
        pub peak: AtomicUsize,
    }

    impl fmt::Debug for Scripted {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("Scripted")
        }
    }

    impl Scripted {
        pub fn new(steps: Vec<Step>) -> Arc<Self> {
            Arc::new(Self {
                steps: Mutex::new(steps.into()),
                received: Mutex::new(Vec::new()),
                completes: AtomicUsize::new(0),
                discoveries: AtomicUsize::new(0),
                discovery: Mutex::new(None),
                streaming: true,
                in_flight: AtomicUsize::new(0),
                peak: AtomicUsize::new(0),
            })
        }

        pub fn discovering(steps: Vec<Step>, capabilities: ModelCapabilities) -> Arc<Self> {
            let provider = Self::new(steps);
            *provider.discovery.lock().unwrap() = Some(capabilities);
            provider
        }

        pub fn received(&self) -> Vec<Request> {
            self.received.lock().unwrap_or_else(PoisonError::into_inner).clone()
        }

        fn next(&self, request: &Request) -> Step {
            self.received.lock().unwrap_or_else(PoisonError::into_inner).push(request.clone());
            self.completes.fetch_add(1, Ordering::SeqCst);
            self.steps.lock().unwrap_or_else(PoisonError::into_inner).pop_front().unwrap_or_else(
                || {
                    Step::Fail(ProviderError::new(
                        sysora_provider::ErrorKind::InvalidResponse,
                        "the script is exhausted",
                    ))
                },
            )
        }
    }

    pub fn answer(text: &str) -> Response {
        Response {
            message: Message::new(
                Role::Assistant,
                vec![Part::Text {
                    text: text.to_owned(),
                    label: sysora_provider::Sensitivity::Aggregate,
                }],
            ),
            finish: FinishReason::Stop,
            usage: Usage { input_tokens: Some(11), output_tokens: Some(4) },
            model: Some("served-model".to_owned()),
        }
    }

    impl Provider for Scripted {
        fn kind(&self) -> &'static str {
            "scripted"
        }

        fn health(&self, _model: &str, _options: &CallOptions) -> Result<Health, ProviderError> {
            Ok(Health { latency_millis: 3, model_available: Some(true) })
        }

        fn discover(
            &self,
            _model: &str,
            _options: &CallOptions,
        ) -> Result<ModelCapabilities, ProviderError> {
            self.discoveries.fetch_add(1, Ordering::SeqCst);
            self.discovery.lock().unwrap_or_else(PoisonError::into_inner).ok_or_else(|| {
                ProviderError::new(sysora_provider::ErrorKind::Unsupported, "nothing to discover")
            })
        }

        fn complete(
            &self,
            call: &Cleared<'_>,
            _options: &CallOptions,
        ) -> Result<Response, ProviderError> {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            let step = self.next(call.request());
            let result = match step {
                Step::Answer(response) => Ok(response),
                Step::Fail(error) => Err(error),
                Step::Slow(pause, response) => {
                    std::thread::sleep(pause);
                    Ok(response)
                }
                Step::Stream(..) => Err(ProviderError::new(
                    sysora_provider::ErrorKind::Unsupported,
                    "scripted for streaming",
                )),
            };
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            result
        }

        fn can_stream(&self) -> bool {
            self.streaming
        }

        fn stream(
            &self,
            call: &Cleared<'_>,
            _options: &CallOptions,
            sink: Sink<'_>,
        ) -> Result<Response, ProviderError> {
            match self.next(call.request()) {
                Step::Stream(events, failure) => {
                    let mut assembler = sysora_provider::StreamAssembler::new(1 << 20);
                    for event in &events {
                        assembler.push(event)?;
                        if sink(event).is_break() {
                            break;
                        }
                    }
                    match failure {
                        Some(error) => Err(error),
                        None => assembler.finish(Some("served-model".to_owned())),
                    }
                }
                Step::Fail(error) => Err(error),
                Step::Answer(response) | Step::Slow(_, response) => Ok(response),
            }
        }
    }

    #[derive(Debug)]
    pub struct ManualClock {
        base: Instant,
        elapsed: Mutex<Duration>,
        pub sleeps: Mutex<Vec<Duration>>,
        cancel_on_sleep: Mutex<Option<sysora_provider::Cancel>>,
    }

    impl ManualClock {
        pub fn new() -> Arc<Self> {
            Arc::new(Self {
                base: Instant::now(),
                elapsed: Mutex::new(Duration::ZERO),
                sleeps: Mutex::new(Vec::new()),
                cancel_on_sleep: Mutex::new(None),
            })
        }

        pub fn cancel_on_first_sleep(&self, cancel: &sysora_provider::Cancel) {
            *self.cancel_on_sleep.lock().unwrap() = Some(cancel.clone());
        }

        pub fn total_slept(&self) -> Duration {
            self.sleeps.lock().unwrap().iter().sum()
        }
    }

    impl Clock for ManualClock {
        fn now(&self) -> Instant {
            self.base + *self.elapsed.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn sleep(&self, duration: Duration) {
            *self.elapsed.lock().unwrap_or_else(PoisonError::into_inner) += duration;
            self.sleeps.lock().unwrap_or_else(PoisonError::into_inner).push(duration);
            if let Some(cancel) = self.cancel_on_sleep.lock().unwrap().take() {
                cancel.cancel();
            }
        }

        fn wall(&self) -> Timestamp {
            let elapsed = *self.elapsed.lock().unwrap_or_else(PoisonError::into_inner);
            Timestamp::from_unix_millis(1_700_000_000_000).saturating_add(elapsed)
        }
    }

    pub fn limits(attempts: u32) -> Limits {
        Limits {
            timeout: Duration::from_secs(10),
            max_response_bytes: 1 << 20,
            max_concurrent: 2,
            retry: RetryPolicy::new(attempts, Duration::from_millis(100), Duration::from_secs(2))
                .unwrap(),
        }
    }

    pub fn known(context: u32) -> ModelCapabilities {
        ModelCapabilities {
            context_window: Fact::Discovered(context),
            ..ModelCapabilities::default()
        }
    }
}

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use double::{ManualClock, Scripted, Step, answer, known, limits};
use sysora_provider::{
    AuditRecord, Budget, BuildError, Cancel, DataClass, DeclaredCapabilities, EndpointSpec,
    ErrorKind, Gateway, GatewayBuilder, Message, Outcome, Reason, Request, RetryPolicy, RoleSpec,
    Sensitivity, StreamEvent, ToolSpec,
};
use sysora_secret::{Redactor, Secret};

fn spec(name: &str, provider: &Arc<Scripted>, class: DataClass, attempts: u32) -> EndpointSpec {
    EndpointSpec {
        name: name.to_owned(),
        provider: provider.clone(),
        model: format!("{name}-model"),
        class,
        ceiling: None,
        limits: limits(attempts),
        declared: DeclaredCapabilities {
            context_window: Some(8192),
            ..DeclaredCapabilities::default()
        },
    }
}

fn role(name: &str, provider: &str, fallbacks: &[&str]) -> RoleSpec {
    RoleSpec {
        name: name.to_owned(),
        provider: provider.to_owned(),
        model: None,
        budget: Budget::default(),
        fallbacks: fallbacks.iter().map(|entry| (*entry).to_owned()).collect(),
    }
}

fn builder(clock: &Arc<ManualClock>) -> GatewayBuilder {
    Gateway::builder().clock(clock.clone()).jitter_seed(5)
}

fn question(label: Sensitivity) -> Request {
    Request::new(vec![
        Message::system("You observe hosts."),
        Message::user("Why is it slow?", label),
    ])
}

fn kinds(records: &[AuditRecord]) -> Vec<String> {
    records
        .iter()
        .map(|record| match &record.outcome {
            Outcome::Succeeded => format!("{}:ok", record.provider),
            Outcome::Failed { kind } => format!("{}:{kind}", record.provider),
            Outcome::Refused { .. } => format!("{}:refused", record.provider),
        })
        .collect()
}

#[test]
fn a_cleared_request_is_answered_charged_and_audited() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Answer(answer("The disk is full."))]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("reasoner", "box", &[]))
        .build()
        .unwrap();
    let done =
        gateway.complete("reasoner", &question(Sensitivity::Restricted), &Cancel::new()).unwrap();
    assert_eq!(done.response.text(), "The disk is full.");
    assert_eq!(done.provider, "box");
    assert_eq!(done.model, "box-model");
    assert_eq!(done.attempts, 1);
    assert!(!done.usage_estimated);
    assert_eq!(done.tokens_charged, 15);
    assert_eq!(gateway.session_tokens("reasoner"), Some(15));
    assert!(done.response.message.parts.iter().all(|part| part.label() == Sensitivity::Restricted));
    let records = gateway.audit().snapshot();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, Outcome::Succeeded);
    assert_eq!(records[0].request_digest.len(), 64);
    assert_eq!(records[0].usage.input_tokens, Some(11));
    assert_eq!(records[0].parts.restricted, 1);
    assert_eq!(records[0].role.as_deref(), Some("reasoner"));
    let received = local.received();
    assert_eq!(received[0].max_output_tokens, Some(1024));
}

#[test]
fn a_request_above_the_ceiling_is_refused_before_it_is_sent_and_recorded() {
    let clock = ManualClock::new();
    let cloud = Scripted::new(vec![Step::Answer(answer("never"))]);
    let local = Scripted::new(vec![Step::Answer(answer("never either"))]);
    let gateway = builder(&clock)
        .endpoint(spec("cloud", &cloud, DataClass::External, 3))
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("coder", "cloud", &["box"]))
        .build()
        .unwrap();
    let error =
        gateway.complete("coder", &question(Sensitivity::Restricted), &Cancel::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::EgressRefused);
    assert!(!error.message().contains("Why is it slow"), "{error}");
    assert_eq!(cloud.completes.load(Ordering::SeqCst), 0);
    assert_eq!(local.completes.load(Ordering::SeqCst), 0);
    let records = gateway.audit().snapshot();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].outcome,
        Outcome::Refused { blocked: 1, reasons: vec![Reason::AboveCeiling] }
    );
    assert_eq!(records[0].attempt, 0);
    assert_eq!(gateway.session_tokens("coder"), Some(0));
}

#[test]
fn a_secret_value_in_a_request_is_refused_whatever_its_label() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Answer(answer("never"))]);
    let mut redactor = Redactor::new();
    redactor.watch(&Secret::from_text("sk-live-0123456789"));
    let gateway = builder(&clock)
        .redactor(redactor)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("reasoner", "box", &[]))
        .build()
        .unwrap();
    let request = Request::new(vec![Message::user(
        "the log says key=sk-live-0123456789",
        Sensitivity::Aggregate,
    )]);
    let error = gateway.complete("reasoner", &request, &Cancel::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::EgressRefused);
    assert!(!error.to_string().contains("0123456789"));
    assert_eq!(local.completes.load(Ordering::SeqCst), 0);
    let records = gateway.audit().snapshot();
    assert_eq!(
        records[0].outcome,
        Outcome::Refused { blocked: 1, reasons: vec![Reason::KnownSecret] }
    );
    assert!(!serde_json::to_string(&records).unwrap().contains("0123456789"));
}

#[test]
fn a_failing_primary_falls_back_to_a_provider_that_is_not_more_external() {
    let clock = ManualClock::new();
    let lab = Scripted::new(vec![
        Step::Fail(sysora_provider::ProviderError::new(ErrorKind::Unavailable, "down")),
        Step::Fail(sysora_provider::ProviderError::new(ErrorKind::Unavailable, "down")),
    ]);
    let local = Scripted::new(vec![Step::Answer(answer("from the box"))]);
    let gateway = builder(&clock)
        .endpoint(spec("lab", &lab, DataClass::Private, 2))
        .endpoint(spec("box", &local, DataClass::Local, 2))
        .role(role("verifier", "lab", &["box"]))
        .build()
        .unwrap();
    let done =
        gateway.complete("verifier", &question(Sensitivity::Identifying), &Cancel::new()).unwrap();
    assert_eq!(done.provider, "box");
    assert_eq!(done.fell_back_from.as_deref(), Some("lab"));
    assert_eq!(
        kinds(&gateway.audit().snapshot()),
        ["lab:unavailable", "lab:unavailable", "box:ok"]
    );
    let records = gateway.audit().snapshot();
    assert_eq!(records[2].fallback_from.as_deref(), Some("lab"));
}

#[test]
fn a_role_with_a_fallback_that_is_more_external_cannot_be_built() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![]);
    let cloud = Scripted::new(vec![]);
    let outcome = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 2))
        .endpoint(spec("cloud", &cloud, DataClass::External, 2))
        .role(role("reasoner", "box", &["cloud"]))
        .build();
    let error = outcome.unwrap_err();
    assert!(matches!(error, BuildError::Fallback(_)), "{error}");
    assert!(error.to_string().contains("more external"), "{error}");
}

#[test]
fn building_rejects_unknown_duplicate_and_unreasonable_settings() {
    let clock = ManualClock::new();
    let one = Scripted::new(vec![]);
    let two = Scripted::new(vec![]);
    let unknown = builder(&clock)
        .endpoint(spec("a", &one, DataClass::Local, 2))
        .role(role("r", "zzz", &[]))
        .build();
    assert!(matches!(unknown, Err(BuildError::UnknownProvider { .. })));
    let twice = builder(&clock)
        .endpoint(spec("a", &one, DataClass::Local, 2))
        .endpoint(spec("a", &two, DataClass::Local, 2))
        .build();
    assert!(matches!(twice, Err(BuildError::DuplicateProvider(_))));
    let roles = builder(&clock)
        .endpoint(spec("a", &one, DataClass::Local, 2))
        .role(role("r", "a", &[]))
        .role(role("r", "a", &[]))
        .build();
    assert!(matches!(roles, Err(BuildError::DuplicateRole(_))));
    let mut bad = spec("a", &one, DataClass::Local, 2);
    bad.limits.max_concurrent = 0;
    assert!(matches!(builder(&clock).endpoint(bad).build(), Err(BuildError::Limits { .. })));
    let mut high = spec("a", &one, DataClass::Local, 2);
    high.ceiling = Some(Sensitivity::Secret);
    assert!(matches!(builder(&clock).endpoint(high).build(), Err(BuildError::Ceiling { .. })));
}

#[test]
fn transient_failures_are_retried_with_waits_that_honour_retry_after() {
    let clock = ManualClock::new();
    let limited = sysora_provider::ProviderError::new(ErrorKind::RateLimited, "slow down")
        .with_retry_after(Some(Duration::from_secs(1)));
    let local = Scripted::new(vec![
        Step::Fail(limited.clone()),
        Step::Fail(sysora_provider::ProviderError::new(ErrorKind::Timeout, "late")),
        Step::Answer(answer("third time")),
    ]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("reasoner", "box", &[]))
        .build()
        .unwrap();
    let done =
        gateway.complete("reasoner", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap();
    assert_eq!(done.attempts, 3);
    assert_eq!(done.response.text(), "third time");
    assert_eq!(kinds(&gateway.audit().snapshot()), ["box:rate_limited", "box:timeout", "box:ok"]);
    let slept = clock.total_slept();
    assert!(slept >= Duration::from_secs(1) + Duration::from_millis(100), "{slept:?}");
    assert!(
        slept <= Duration::from_secs(1) + Duration::from_secs(2) + Duration::from_millis(50),
        "{slept:?}"
    );
}

#[test]
fn permanent_failures_are_not_retried_and_do_not_fall_back() {
    for kind in [
        ErrorKind::Unauthorized,
        ErrorKind::BadRequest,
        ErrorKind::InvalidResponse,
        ErrorKind::Filtered,
    ] {
        let clock = ManualClock::new();
        let first =
            Scripted::new(vec![Step::Fail(sysora_provider::ProviderError::new(kind, "no"))]);
        let second = Scripted::new(vec![Step::Answer(answer("unused"))]);
        let gateway = builder(&clock)
            .endpoint(spec("a", &first, DataClass::Private, 3))
            .endpoint(spec("b", &second, DataClass::Local, 3))
            .role(role("r", "a", &["b"]))
            .build()
            .unwrap();
        let error =
            gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(first.completes.load(Ordering::SeqCst), 1, "{kind}");
        assert_eq!(second.completes.load(Ordering::SeqCst), 0, "{kind}");
        assert!(clock.sleeps.lock().unwrap().is_empty());
        assert_eq!(gateway.session_tokens("r"), Some(0));
    }
}

#[test]
fn a_wait_that_would_pass_the_deadline_ends_the_retries() {
    let clock = ManualClock::new();
    let limited = sysora_provider::ProviderError::new(ErrorKind::RateLimited, "later")
        .with_retry_after(Some(Duration::from_secs(120)));
    let local = Scripted::new(vec![Step::Fail(limited), Step::Answer(answer("unused"))]);
    let mut endpoint = spec("box", &local, DataClass::Local, 2);
    endpoint.limits.timeout = Duration::from_secs(5);
    endpoint.limits.retry =
        RetryPolicy::new(2, Duration::from_millis(100), Duration::from_secs(2)).unwrap();
    let gateway = builder(&clock).endpoint(endpoint).role(role("r", "box", &[])).build().unwrap();
    let error =
        gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(local.completes.load(Ordering::SeqCst), 1);
    assert!(clock.sleeps.lock().unwrap().is_empty());
}

#[test]
fn a_cancelled_call_stops_before_sending_and_between_retries() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Answer(answer("unused"))]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("r", "box", &[]))
        .build()
        .unwrap();
    let cancel = Cancel::new();
    cancel.cancel();
    let error = gateway.complete("r", &question(Sensitivity::Aggregate), &cancel).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_eq!(local.completes.load(Ordering::SeqCst), 0);
}

#[test]
fn a_call_cancelled_while_it_waits_to_retry_stops_without_another_send() {
    let clock = ManualClock::new();
    let cancel = Cancel::new();
    clock.cancel_on_first_sleep(&cancel);
    let local = Scripted::new(vec![
        Step::Fail(sysora_provider::ProviderError::new(ErrorKind::Unavailable, "down")),
        Step::Answer(answer("unused")),
    ]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("r", "box", &[]))
        .build()
        .unwrap();
    let error = gateway.complete("r", &question(Sensitivity::Aggregate), &cancel).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_eq!(local.completes.load(Ordering::SeqCst), 1);
    assert_eq!(gateway.session_tokens("r"), Some(0));
}

#[test]
fn the_session_budget_stops_a_role_that_spent_it() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Answer(answer("one")), Step::Answer(answer("two"))]);
    let mut worker = role("r", "box", &[]);
    worker.budget =
        Budget { session_tokens: Some(1200), max_output_tokens: Some(300), ..Budget::default() };
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(worker)
        .build()
        .unwrap();
    gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap();
    assert_eq!(gateway.session_tokens("r"), Some(15));
    let mut big = question(Sensitivity::Aggregate);
    big.messages.push(Message::user("x".repeat(3000), Sensitivity::Aggregate));
    let error = gateway.complete("r", &big, &Cancel::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BudgetExceeded);
    assert_eq!(local.completes.load(Ordering::SeqCst), 1);
}

#[test]
fn the_input_budget_and_the_context_window_are_checked_before_sending() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![]);
    let mut worker = role("r", "box", &[]);
    worker.budget = Budget { max_input_tokens: Some(50), ..Budget::default() };
    let mut endpoint = spec("box", &local, DataClass::Local, 3);
    endpoint.declared.context_window = Some(500);
    let gateway = builder(&clock).endpoint(endpoint).role(worker).build().unwrap();
    let mut big = question(Sensitivity::Aggregate);
    big.messages.push(Message::user("x".repeat(600), Sensitivity::Aggregate));
    assert_eq!(
        gateway.complete("r", &big, &Cancel::new()).unwrap_err().kind(),
        ErrorKind::BudgetExceeded
    );
    let clock = ManualClock::new();
    let mut endpoint = spec("box", &local, DataClass::Local, 3);
    endpoint.declared.context_window = Some(500);
    let gateway = builder(&clock).endpoint(endpoint).role(role("r", "box", &[])).build().unwrap();
    let mut huge = question(Sensitivity::Aggregate);
    huge.messages.push(Message::user("x".repeat(1800), Sensitivity::Aggregate));
    assert_eq!(
        gateway.complete("r", &huge, &Cancel::new()).unwrap_err().kind(),
        ErrorKind::ContextExceeded
    );
    assert_eq!(local.completes.load(Ordering::SeqCst), 0);
}

#[test]
fn an_unknown_context_window_is_asked_of_the_endpoint_once_and_then_cached() {
    let clock = ManualClock::new();
    let local = Scripted::discovering(
        vec![Step::Answer(answer("one")), Step::Answer(answer("two"))],
        known(4096),
    );
    let mut endpoint = spec("box", &local, DataClass::Local, 3);
    endpoint.declared = DeclaredCapabilities::default();
    let gateway = builder(&clock).endpoint(endpoint).role(role("r", "box", &[])).build().unwrap();
    gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap();
    gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap();
    assert_eq!(local.discoveries.load(Ordering::SeqCst), 1);
    let probe = gateway.probe("box", &Cancel::new()).unwrap();
    assert_eq!(probe.capabilities.context_window.source(), "discovered");
    assert_eq!(local.discoveries.load(Ordering::SeqCst), 2);
}

#[test]
fn a_context_window_nobody_knows_refuses_the_request_and_names_the_setting() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Answer(answer("unused"))]);
    let mut endpoint = spec("box", &local, DataClass::Local, 3);
    endpoint.declared = DeclaredCapabilities::default();
    let gateway = builder(&clock).endpoint(endpoint).role(role("r", "box", &[])).build().unwrap();
    let error =
        gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Misconfigured);
    assert!(error.message().contains("context_window"), "{error}");
    assert_eq!(local.completes.load(Ordering::SeqCst), 0);
}

#[test]
fn what_the_operator_declares_beats_what_the_endpoint_reports_and_skips_asking() {
    let clock = ManualClock::new();
    let local = Scripted::discovering(vec![Step::Answer(answer("ok"))], known(100_000));
    let mut endpoint = spec("box", &local, DataClass::Local, 3);
    endpoint.declared.context_window = Some(2048);
    let gateway = builder(&clock).endpoint(endpoint).role(role("r", "box", &[])).build().unwrap();
    gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap();
    assert_eq!(local.discoveries.load(Ordering::SeqCst), 0);
    let probe = gateway.probe("box", &Cancel::new()).unwrap();
    assert_eq!(probe.capabilities.context_window.value(), Some(2048));
    assert_eq!(probe.capabilities.context_window.source(), "declared");
}

#[test]
fn tools_and_structured_output_need_a_capability_that_is_known_to_be_present() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Answer(answer("ok"))]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("r", "box", &[]))
        .build()
        .unwrap();
    let mut with_tools = question(Sensitivity::Aggregate);
    with_tools.tools.push(ToolSpec {
        name: "lookup".to_owned(),
        description: "look up".to_owned(),
        parameters: serde_json::json!({}),
    });
    let error = gateway.complete("r", &with_tools, &Cancel::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
    assert!(error.message().contains("tool_calling"), "{error}");
    let mut structured = question(Sensitivity::Aggregate);
    structured.response_format = sysora_provider::ResponseFormat::JsonObject;
    assert_eq!(
        gateway.complete("r", &structured, &Cancel::new()).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    let mut capable = spec("capable", &local, DataClass::Local, 3);
    capable.declared.tool_calling = Some(true);
    let clock = ManualClock::new();
    let allowed =
        builder(&clock).endpoint(capable).role(role("r", "capable", &[])).build().unwrap();
    assert!(allowed.complete("r", &with_tools, &Cancel::new()).is_ok());
}

#[test]
fn a_stream_delivers_events_and_is_not_retried_once_part_of_it_was_delivered() {
    let clock = ManualClock::new();
    let flaky = Scripted::new(vec![
        Step::Stream(
            vec![StreamEvent::Text("The ".to_owned()), StreamEvent::Text("disk".to_owned())],
            Some(sysora_provider::ProviderError::new(ErrorKind::Unavailable, "cut off")),
        ),
        Step::Answer(answer("unused")),
    ]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &flaky, DataClass::Local, 3))
        .role(role("r", "box", &[]))
        .build()
        .unwrap();
    let mut seen = Vec::new();
    let error = gateway
        .stream("r", &question(Sensitivity::Aggregate), &Cancel::new(), &mut |event| {
            seen.push(event.clone());
            std::ops::ControlFlow::Continue(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unavailable);
    assert_eq!(seen.len(), 2);
    assert_eq!(flaky.completes.load(Ordering::SeqCst), 1);
}

#[test]
fn a_clean_stream_returns_the_assembled_answer() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Stream(
        vec![StreamEvent::Text("Hel".to_owned()), StreamEvent::Text("lo".to_owned())],
        None,
    )]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("r", "box", &[]))
        .build()
        .unwrap();
    let mut texts = Vec::new();
    let done = gateway
        .stream("r", &question(Sensitivity::Aggregate), &Cancel::new(), &mut |event| {
            if let StreamEvent::Text(text) = event {
                texts.push(text.clone());
            }
            std::ops::ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(texts, ["Hel", "lo"]);
    assert_eq!(done.response.text(), "Hello");
    assert!(done.usage_estimated);
}

#[test]
fn concurrent_calls_never_pass_the_limit_of_the_provider() {
    let clock = ManualClock::new();
    let steps = (0..8).map(|_| Step::Slow(Duration::from_millis(15), answer("ok"))).collect();
    let local = Scripted::new(steps);
    let mut endpoint = spec("box", &local, DataClass::Local, 1);
    endpoint.limits.max_concurrent = 2;
    let gateway =
        Arc::new(builder(&clock).endpoint(endpoint).role(role("r", "box", &[])).build().unwrap());
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let gateway = Arc::clone(&gateway);
            std::thread::spawn(move || {
                gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).is_ok()
            })
        })
        .collect();
    assert!(handles.into_iter().all(|handle| handle.join().unwrap()));
    assert!(local.peak.load(Ordering::SeqCst) <= 2);
    assert_eq!(local.completes.load(Ordering::SeqCst), 8);
}

#[test]
fn an_unknown_role_or_provider_is_a_clear_error() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![]);
    let gateway = builder(&clock)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("r", "box", &[]))
        .build()
        .unwrap();
    let error =
        gateway.complete("nobody", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Misconfigured);
    assert!(error.message().contains("nobody"));
    assert_eq!(
        gateway.probe("nobody", &Cancel::new()).unwrap_err().kind(),
        ErrorKind::Misconfigured
    );
    assert_eq!(gateway.provider_names(), ["box"]);
    assert_eq!(gateway.role_names(), ["r"]);
    assert_eq!(gateway.plan("r").unwrap().primary().provider, "box");
}

#[test]
fn an_error_that_echoes_a_secret_reaches_the_caller_redacted() {
    let clock = ManualClock::new();
    let local = Scripted::new(vec![Step::Fail(sysora_provider::ProviderError::new(
        ErrorKind::BadRequest,
        "bad key sk-live-0123456789 in header",
    ))]);
    let mut redactor = Redactor::new();
    redactor.watch(&Secret::from_text("sk-live-0123456789"));
    let gateway = builder(&clock)
        .redactor(redactor)
        .endpoint(spec("box", &local, DataClass::Local, 3))
        .role(role("r", "box", &[]))
        .build()
        .unwrap();
    let error =
        gateway.complete("r", &question(Sensitivity::Aggregate), &Cancel::new()).unwrap_err();
    assert!(!error.to_string().contains("0123456789"), "{error}");
    assert!(error.message().contains("[redacted]"));
}

#[test]
fn a_probe_reports_the_gate_by_running_it_and_the_health_it_measured() {
    let clock = ManualClock::new();
    let cloud = Scripted::new(vec![]);
    let gateway = builder(&clock)
        .endpoint(spec("cloud", &cloud, DataClass::External, 3))
        .role(role("r", "cloud", &[]))
        .build()
        .unwrap();
    let probe = gateway.probe("cloud", &Cancel::new()).unwrap();
    assert_eq!(probe.health.unwrap().latency_millis, 3);
    assert_eq!(probe.kind, "scripted");
    assert_eq!(probe.class, DataClass::External);
    assert_eq!(probe.ceiling, Sensitivity::Aggregate);
    assert_eq!(probe.gate.map(|(_, allowed)| allowed), [true, false, false, false]);
    assert!(probe.discovery_error.is_some());
}

#[test]
fn whatever_the_failures_no_provider_receives_more_than_its_ceiling_and_no_fallback_is_more_external()
 {
    let mut state = 0xdead_beef_cafe_f00d_u64;
    let mut next = move |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(bound).unwrap()).unwrap()
    };
    let mut delivered_any = 0;
    let mut refused_any = 0;
    let mut chains_built = 0;
    for round in 0..300 {
        let clock = ManualClock::new();
        let count = 1 + next(4);
        let providers: Vec<Arc<Scripted>> = (0..count)
            .map(|_| {
                let steps = (0..4)
                    .map(|_| match next(3) {
                        0 => Step::Fail(sysora_provider::ProviderError::new(
                            ErrorKind::Unavailable,
                            "down",
                        )),
                        1 => Step::Fail(sysora_provider::ProviderError::new(
                            ErrorKind::Unauthorized,
                            "no",
                        )),
                        _ => Step::Answer(answer("ok")),
                    })
                    .collect();
                Scripted::new(steps)
            })
            .collect();
        let classes: Vec<DataClass> = (0..count).map(|_| DataClass::ALL[next(3)]).collect();
        let ceilings: Vec<Option<Sensitivity>> = (0..count)
            .map(|_| match next(4) {
                0 => None,
                1 => Some(Sensitivity::Aggregate),
                2 => Some(Sensitivity::Identifying),
                _ => Some(Sensitivity::Restricted),
            })
            .collect();
        let mut gateway = Gateway::builder().clock(clock.clone()).jitter_seed(round);
        for index in 0..count {
            let mut endpoint = spec(&format!("p{index}"), &providers[index], classes[index], 2);
            endpoint.ceiling = ceilings[index];
            gateway = gateway.endpoint(endpoint);
        }
        let fallbacks: Vec<String> = (1..count).map(|index| format!("p{index}")).collect();
        let fallback_refs: Vec<&str> = fallbacks.iter().map(String::as_str).collect();
        let built = gateway.role(role("r", "p0", &fallback_refs)).build();
        let weakens = classes[1..].iter().any(|class| *class > classes[0]);
        let gateway = match built {
            Ok(gateway) => {
                assert!(!weakens, "a plan that lowers the class was built");
                chains_built += 1;
                gateway
            }
            Err(error) => {
                assert!(weakens, "{error}");
                assert!(matches!(error, BuildError::Fallback(_)));
                continue;
            }
        };
        for label in Sensitivity::ALL {
            let outcome = gateway.complete("r", &question(label), &Cancel::new());
            match &outcome {
                Ok(_) => delivered_any += 1,
                Err(error) if error.kind() == ErrorKind::EgressRefused => refused_any += 1,
                Err(_) => {}
            }
        }
        for (index, provider) in providers.iter().enumerate() {
            let ceiling = ceilings[index].unwrap_or_else(|| classes[index].default_ceiling());
            for request in provider.received() {
                let highest = request.highest_label().unwrap();
                assert!(highest <= ceiling, "provider {index} received {highest} above {ceiling}");
                assert_ne!(highest, Sensitivity::Secret);
                assert!(classes[index] <= classes[0]);
            }
        }
    }
    assert!(
        chains_built > 50 && delivered_any > 50 && refused_any > 20,
        "{chains_built} {delivered_any} {refused_any}"
    );
}
