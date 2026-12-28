use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value as Json;
use sysora_provider::{Cancel, ErrorKind, ProviderError};
use sysora_provider_http::{HttpClient, Request, resolve_optional};
use sysora_redact::{EgressPolicy, Redactor};
use sysora_secret::Resolver;

use crate::error::OtelError;
use crate::model::{Item, LogEntry, MetricPoint, Severity, Value};
use crate::otlp::{Resource, logs_request, metrics_request};
use crate::settings::{OtelSettings, Signal, check_destination, policy_of};

const MAX_REPLY_BYTES: usize = 64 * 1024;
const ERROR_CHARS: usize = 300;
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const STOP_WAIT: Duration = Duration::from_secs(3);
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counters {
    pub queued: u64,
    pub exported: u64,
    pub failed: u64,
    pub rejected: u64,
    pub dropped: u64,
    pub retried: u64,
    pub requests: u64,
    pub rehearsed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExportStats {
    pub endpoint: String,
    pub dry_run: bool,
    pub queue_depth: usize,
    #[serde(flatten)]
    pub counters: Counters,
    pub last_error: Option<String>,
    pub last_export_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestReport {
    pub delivered: bool,
    pub dry_run: bool,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub rendered: String,
}

struct State {
    queue: VecDeque<Item>,
    counters: Counters,
    last_error: Option<String>,
    last_export_ms: Option<u64>,
    stopped: bool,
}

struct Shared {
    settings: OtelSettings,
    policy: EgressPolicy,
    resolver: Resolver,
    client: HttpClient,
    redactor: Redactor,
    cancel: Cancel,
    resource: Resource,
    state: Mutex<State>,
    wake: Condvar,
}

pub struct Exporter {
    shared: Arc<Shared>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for Exporter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Exporter")
            .field("endpoint", &self.shared.settings.endpoint)
            .finish_non_exhaustive()
    }
}

fn kind_of(path: &str) -> &'static str {
    if path.ends_with("logs") { "logs" } else { "metrics" }
}

impl Exporter {
    pub fn start(settings: &OtelSettings, resolver: Resolver) -> Result<Self, OtelError> {
        settings.validate(&resolver)?;
        let policy = policy_of(&settings.allow).map_err(OtelError::Settings)?;
        let mut attributes = vec![("service.name".to_owned(), settings.service_name.clone())];
        attributes.push(("service.version".to_owned(), VERSION.to_owned()));
        attributes
            .extend(settings.resource.iter().map(|(key, value)| (key.clone(), value.clone())));
        let shared = Arc::new(Shared {
            settings: settings.clone(),
            policy,
            resolver,
            client: HttpClient::new(),
            redactor: Redactor::default(),
            cancel: Cancel::new(),
            resource: Resource { attributes },
            state: Mutex::new(State {
                queue: VecDeque::new(),
                counters: Counters::default(),
                last_error: None,
                last_export_ms: None,
                stopped: false,
            }),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("sysora-otel".to_owned())
            .spawn(move || worker.run())?;
        Ok(Self { shared, handle: Mutex::new(Some(handle)) })
    }

    #[must_use]
    pub fn wants_findings(&self) -> bool {
        self.shared.settings.signals.contains(&Signal::Findings)
    }

    #[must_use]
    pub fn wants_incidents(&self) -> bool {
        self.shared.settings.signals.contains(&Signal::Incidents)
    }

    #[must_use]
    pub fn wants_metrics(&self) -> bool {
        self.shared.settings.signals.contains(&Signal::Metrics)
    }

    pub fn log(&self, entry: LogEntry) {
        self.push(Item::Log(entry));
    }

    pub fn metric(&self, point: MetricPoint) {
        self.push(Item::Metric(point));
    }

    fn push(&self, item: Item) {
        let mut state = self.shared.lock();
        if state.queue.len() >= self.shared.settings.queue {
            state.queue.pop_front();
            state.counters.dropped += 1;
        }
        state.queue.push_back(item);
        state.counters.queued += 1;
        let ready = state.queue.len() >= self.shared.settings.batch;
        drop(state);
        if ready {
            self.shared.wake.notify_all();
        }
    }

    #[must_use]
    pub fn stats(&self) -> ExportStats {
        let state = self.shared.lock();
        ExportStats {
            endpoint: self.shared.settings.endpoint.clone(),
            dry_run: self.shared.settings.dry_run,
            queue_depth: state.queue.len(),
            counters: state.counters,
            last_error: state.last_error.clone(),
            last_export_ms: state.last_export_ms,
        }
    }

    pub fn test(&self, dry_run: bool) -> TestReport {
        let rehearse = dry_run || self.shared.settings.dry_run;
        let entry = LogEntry {
            at_ms: now_ms(),
            severity: Severity::Info,
            event: "sysora.test".to_owned(),
            body: "Sysora OpenTelemetry export test".to_owned(),
            attributes: vec![("sysora.test".to_owned(), Value::Bool(true))],
        };
        let body = self.shared.logs_body(&[entry]);
        let rendered = serde_json::to_string(&body).unwrap_or_default();
        let mut report =
            TestReport { delivered: false, dry_run: rehearse, status: None, error: None, rendered };
        if rehearse {
            return report;
        }
        match self.shared.post("/v1/logs", &body) {
            Ok(response) => {
                report.delivered = true;
                report.status = Some(response.status);
            }
            Err(error) => report.error = Some(self.shared.describe(&error)),
        }
        report
    }

    pub fn stop(&self) {
        self.shared.lock().stopped = true;
        self.shared.wake.notify_all();
        self.shared.cancel.cancel();
        let handle = self.handle.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(handle) = handle else { return };
        let deadline = Instant::now() + STOP_WAIT;
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

impl Drop for Exporter {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn logs_body(&self, entries: &[LogEntry]) -> Json {
        logs_request(&self.resource, VERSION, entries, now_ms(), &self.redactor)
    }

    fn run(&self) {
        loop {
            let items = {
                let mut state = self.lock();
                if !state.stopped && state.queue.len() < self.settings.batch {
                    state = self
                        .wake
                        .wait_timeout(state, self.settings.flush_interval)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
                if state.stopped {
                    return;
                }
                let take = state.queue.len().min(self.settings.batch);
                state.queue.drain(..take).collect::<Vec<_>>()
            };
            if !items.is_empty() {
                self.export(&items);
            }
        }
    }

    fn export(&self, items: &[Item]) {
        let (mut logs, mut points) = (Vec::new(), Vec::new());
        for item in items {
            match item {
                Item::Log(entry) => logs.push(entry.clone()),
                Item::Metric(point) => points.push(point.clone()),
            }
        }
        if !logs.is_empty() {
            let body = self.logs_body(&logs);
            self.deliver("/v1/logs", &body, logs.len());
        }
        if !points.is_empty() {
            let body = metrics_request(&self.resource, VERSION, &points, &self.redactor);
            self.deliver("/v1/metrics", &body, points.len());
        }
    }

    fn deliver(&self, path: &str, body: &Json, count: usize) {
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        if self.settings.dry_run {
            tracing::info!(
                signal = kind_of(path),
                items = count,
                "dry run: the OpenTelemetry batch was rendered and not sent"
            );
            self.lock().counters.rehearsed += count;
            return;
        }
        let mut attempt = 0;
        loop {
            self.lock().counters.requests += 1;
            match self.post(path, body) {
                Ok(response) => return self.accepted(&response.body, count),
                Err(error) if error.kind() == ErrorKind::Cancelled => return,
                Err(error) => {
                    if !(error.kind().retryable() && attempt < self.settings.retries) {
                        return self.rejected(&error, count);
                    }
                    self.lock().counters.retried += 1;
                    let wait = backoff(self.settings.retry_backoff, attempt, error.retry_after());
                    if !self.pause(wait) {
                        return;
                    }
                    attempt += 1;
                }
            }
        }
    }

    fn accepted(&self, reply: &[u8], count: u64) {
        let partial = serde_json::from_slice::<Json>(reply)
            .ok()
            .and_then(|value| value.get("partialSuccess").cloned());
        let refused = partial
            .as_ref()
            .and_then(|part| {
                ["rejectedLogRecords", "rejectedDataPoints"].iter().find_map(|name| {
                    let number = part.get(*name)?;
                    number.as_u64().or_else(|| number.as_str()?.parse().ok())
                })
            })
            .unwrap_or(0)
            .min(count);
        let message = partial
            .as_ref()
            .and_then(|part| part.get("errorMessage"))
            .and_then(Json::as_str)
            .filter(|text| !text.is_empty())
            .map(|text| self.clean(text));
        let mut state = self.lock();
        state.counters.exported += count - refused;
        state.counters.rejected += refused;
        state.last_export_ms = Some(now_ms());
        if refused > 0 {
            state.last_error = Some(format!("partial_success: {}", message.unwrap_or_default()));
        }
    }

    fn rejected(&self, error: &ProviderError, count: u64) {
        let line = self.describe(error);
        tracing::warn!(error = %line, items = count, "an OpenTelemetry batch was not exported");
        let mut state = self.lock();
        state.counters.failed += count;
        state.last_error = Some(line);
    }

    fn clean(&self, text: &str) -> String {
        let redacted = self.redactor.redact(text);
        let mut out: String =
            redacted.text.chars().filter(|c| !c.is_control()).take(ERROR_CHARS).collect();
        if redacted.text.chars().count() > ERROR_CHARS {
            out.push('\u{2026}');
        }
        out
    }

    fn describe(&self, error: &ProviderError) -> String {
        format!("{}: {}", error.kind(), self.clean(error.message()))
    }

    fn pause(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let mut state = self.lock();
        loop {
            if state.stopped {
                return false;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            state = self.wake.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn post(
        &self,
        path: &str,
        body: &Json,
    ) -> Result<sysora_provider_http::Response, ProviderError> {
        let url = self.settings.signal_url(path);
        check_destination(&url, &self.policy)
            .map_err(|reason| ProviderError::new(ErrorKind::EgressRefused, reason))?;
        let token = resolve_optional(&self.resolver, self.settings.token_ref.as_ref())?;
        let bytes = serde_json::to_vec(body).map_err(|_| {
            ProviderError::new(ErrorKind::Misconfigured, "the batch cannot be encoded")
        })?;
        let mut request =
            Request::post_json(&url, &bytes, self.settings.timeout, MAX_REPLY_BYTES, &self.cancel);
        if let Some(secret) = &token {
            request = match &self.settings.token_header {
                Some(name) => request.secret_header(name, secret),
                None => request.bearer(secret),
            };
        }
        self.client.send(&request)
    }
}

fn backoff(initial: Duration, attempt: u32, hint: Option<Duration>) -> Duration {
    let doubled = initial.saturating_mul(1_u32 << attempt.min(10)).min(MAX_BACKOFF);
    hint.map_or(doubled, |wait| doubled.max(wait.min(MAX_BACKOFF)))
}
