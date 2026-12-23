use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sysora_secret::Redactor;
use thiserror::Error;

use crate::audit::{AuditLog, AuditRecord, DEFAULT_CAPACITY, Outcome};
use crate::budget::{Budget, SessionMeter, estimate_text_tokens, estimate_tokens};
use crate::capability::{DeclaredCapabilities, ModelCapabilities};
use crate::class::{DataClass, Sensitivity};
use crate::error::{ErrorKind, ProviderError};
use crate::fallback::{FallbackError, FallbackPlan, Target};
use crate::gate::{Gate, GateError, Refusal};
use crate::limits::Semaphore;
use crate::message::Response;
use crate::message::{PartCounts, Request, ResponseFormat, Usage};
use crate::provider::{CallOptions, Cancel, Cleared, Health, Provider, Sink, StreamEvent};
use crate::retry::{Clock, Jitter, RetryPolicy, SystemClock};

const SLICE: Duration = Duration::from_millis(25);
const DISCOVERY_TTL: Duration = Duration::from_secs(300);
const DISCOVERY_RETRY: Duration = Duration::from_secs(30);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);
const DISCOVERY_BYTES: usize = 1024 * 1024;
const DISCOVERY_MODELS: usize = 16;

pub const MAX_TIMEOUT: Duration = Duration::from_secs(600);
pub const MIN_RESPONSE_BYTES: usize = 1024;
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CONCURRENT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub timeout: Duration,
    pub max_response_bytes: usize,
    pub max_concurrent: usize,
    pub retry: RetryPolicy,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
            max_response_bytes: 4 * 1024 * 1024,
            max_concurrent: 2,
            retry: RetryPolicy::default(),
        }
    }
}

impl Limits {
    pub fn validate(&self) -> Result<(), String> {
        if self.timeout.is_zero() || self.timeout > MAX_TIMEOUT {
            return Err("the timeout must be above zero and at most ten minutes".to_owned());
        }
        if !(MIN_RESPONSE_BYTES..=MAX_RESPONSE_BYTES).contains(&self.max_response_bytes) {
            return Err(format!(
                "the response limit must be between {MIN_RESPONSE_BYTES} and {MAX_RESPONSE_BYTES} bytes"
            ));
        }
        if !(1..=MAX_CONCURRENT).contains(&self.max_concurrent) {
            return Err(format!("the concurrency must be between 1 and {MAX_CONCURRENT}"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct EndpointSpec {
    pub name: String,
    pub provider: Arc<dyn Provider>,
    pub model: String,
    pub class: DataClass,
    pub ceiling: Option<Sensitivity>,
    pub limits: Limits,
    pub declared: DeclaredCapabilities,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleSpec {
    pub name: String,
    pub provider: String,
    pub model: Option<String>,
    pub budget: Budget,
    pub fallbacks: Vec<String>,
}

#[derive(Debug, Error)]
pub enum BuildError {
    #[error("provider `{0}` is defined twice")]
    DuplicateProvider(String),
    #[error("role `{0}` is defined twice")]
    DuplicateRole(String),
    #[error("role `{role}` uses provider `{provider}`, which is not defined")]
    UnknownProvider { role: String, provider: String },
    #[error(transparent)]
    Fallback(#[from] FallbackError),
    #[error("provider `{provider}`: {source}")]
    Ceiling { provider: String, source: GateError },
    #[error("provider `{provider}`: {problem}")]
    Limits { provider: String, problem: String },
}

#[derive(Debug)]
struct Discovered {
    at: Instant,
    capabilities: ModelCapabilities,
    error: Option<ProviderError>,
}

#[derive(Debug)]
struct Endpoint {
    name: String,
    provider: Arc<dyn Provider>,
    model: String,
    gate: Gate,
    limits: Limits,
    declared: ModelCapabilities,
    semaphore: Semaphore,
    discovered: Mutex<BTreeMap<String, Discovered>>,
}

#[derive(Debug)]
struct Role {
    name: String,
    plan: FallbackPlan,
    model: Option<String>,
    budget: Budget,
    meter: SessionMeter,
}

#[derive(Debug)]
pub struct GatewayBuilder {
    endpoints: Vec<EndpointSpec>,
    roles: Vec<RoleSpec>,
    clock: Arc<dyn Clock>,
    redactor: Redactor,
    audit_capacity: usize,
    jitter: Jitter,
}

impl Default for GatewayBuilder {
    fn default() -> Self {
        Self {
            endpoints: Vec::new(),
            roles: Vec::new(),
            clock: Arc::new(SystemClock),
            redactor: Redactor::new(),
            audit_capacity: DEFAULT_CAPACITY,
            jitter: Jitter::from_clock(),
        }
    }
}

impl GatewayBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn endpoint(mut self, spec: EndpointSpec) -> Self {
        self.endpoints.push(spec);
        self
    }

    #[must_use]
    pub fn role(mut self, spec: RoleSpec) -> Self {
        self.roles.push(spec);
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub fn redactor(mut self, redactor: Redactor) -> Self {
        self.redactor = redactor;
        self
    }

    #[must_use]
    pub fn audit_capacity(mut self, capacity: usize) -> Self {
        self.audit_capacity = capacity;
        self
    }

    #[must_use]
    pub fn jitter_seed(mut self, seed: u64) -> Self {
        self.jitter = Jitter::seeded(seed);
        self
    }

    pub fn build(self) -> Result<Gateway, BuildError> {
        let mut endpoints: BTreeMap<String, Arc<Endpoint>> = BTreeMap::new();
        for spec in self.endpoints {
            if endpoints.contains_key(&spec.name) {
                return Err(BuildError::DuplicateProvider(spec.name));
            }
            spec.limits
                .validate()
                .map_err(|problem| BuildError::Limits { provider: spec.name.clone(), problem })?;
            let gate = Gate::new(spec.class, spec.ceiling)
                .map_err(|source| BuildError::Ceiling { provider: spec.name.clone(), source })?;
            let endpoint = Endpoint {
                name: spec.name.clone(),
                provider: spec.provider,
                model: spec.model,
                gate,
                limits: spec.limits,
                declared: ModelCapabilities::from_declared(spec.declared),
                semaphore: Semaphore::new(spec.limits.max_concurrent),
                discovered: Mutex::new(BTreeMap::new()),
            };
            endpoints.insert(spec.name, Arc::new(endpoint));
        }
        let mut roles: BTreeMap<String, Role> = BTreeMap::new();
        for spec in self.roles {
            if roles.contains_key(&spec.name) {
                return Err(BuildError::DuplicateRole(spec.name));
            }
            let target = |provider: &str| -> Result<Target, BuildError> {
                endpoints
                    .get(provider)
                    .map(|endpoint| Target::new(provider, endpoint.gate.class()))
                    .ok_or_else(|| BuildError::UnknownProvider {
                        role: spec.name.clone(),
                        provider: provider.to_owned(),
                    })
            };
            let primary = target(&spec.provider)?;
            let fallbacks =
                spec.fallbacks.iter().map(|name| target(name)).collect::<Result<Vec<_>, _>>()?;
            let plan = FallbackPlan::new(spec.name.clone(), primary, fallbacks)?;
            roles.insert(
                spec.name.clone(),
                Role {
                    name: spec.name,
                    plan,
                    model: spec.model,
                    budget: spec.budget,
                    meter: SessionMeter::new(spec.budget.session_tokens),
                },
            );
        }
        Ok(Gateway {
            endpoints,
            roles,
            audit: Arc::new(AuditLog::new(self.audit_capacity)),
            redactor: self.redactor,
            clock: self.clock,
            jitter: Mutex::new(self.jitter),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Completion {
    pub response: Response,
    pub provider: String,
    pub model: String,
    pub attempts: u32,
    pub fell_back_from: Option<String>,
    pub latency: Duration,
    pub usage_estimated: bool,
    pub tokens_charged: u64,
}

#[derive(Clone, Debug)]
pub struct Probe {
    pub provider: String,
    pub kind: &'static str,
    pub model: String,
    pub class: DataClass,
    pub ceiling: Sensitivity,
    pub limits: Limits,
    pub health: Result<Health, ProviderError>,
    pub capabilities: ModelCapabilities,
    pub discovery_error: Option<ProviderError>,
    pub gate: [(Sensitivity, bool); 4],
}

enum Mode<'s> {
    Complete,
    Stream { sink: Sink<'s>, delivered: bool },
}

impl Mode<'_> {
    fn delivered(&self) -> bool {
        matches!(self, Self::Stream { delivered: true, .. })
    }
}

struct Call<'a> {
    role: &'a Role,
    endpoint: &'a Endpoint,
    model: &'a str,
    fallback_from: Option<&'a str>,
    request: &'a Request,
    digest: &'a str,
    counts: PartCounts,
    bytes: u64,
    estimated: u32,
}

#[derive(Debug)]
pub struct Gateway {
    endpoints: BTreeMap<String, Arc<Endpoint>>,
    roles: BTreeMap<String, Role>,
    audit: Arc<AuditLog>,
    redactor: Redactor,
    clock: Arc<dyn Clock>,
    jitter: Mutex<Jitter>,
}

impl Gateway {
    pub fn builder() -> GatewayBuilder {
        GatewayBuilder::new()
    }

    pub fn audit(&self) -> &AuditLog {
        &self.audit
    }

    pub fn provider_names(&self) -> Vec<&str> {
        self.endpoints.keys().map(String::as_str).collect()
    }

    pub fn role_names(&self) -> Vec<&str> {
        self.roles.keys().map(String::as_str).collect()
    }

    pub fn plan(&self, role: &str) -> Option<&FallbackPlan> {
        self.roles.get(role).map(|entry| &entry.plan)
    }

    pub fn session_tokens(&self, role: &str) -> Option<u64> {
        self.roles.get(role).map(|entry| entry.meter.used())
    }

    pub fn complete(
        &self,
        role: &str,
        request: &Request,
        cancel: &Cancel,
    ) -> Result<Completion, ProviderError> {
        self.run(role, request, cancel, &mut Mode::Complete)
    }

    pub fn stream(
        &self,
        role: &str,
        request: &Request,
        cancel: &Cancel,
        sink: Sink<'_>,
    ) -> Result<Completion, ProviderError> {
        self.run(role, request, cancel, &mut Mode::Stream { sink, delivered: false })
    }

    pub fn probe(&self, provider: &str, cancel: &Cancel) -> Result<Probe, ProviderError> {
        let endpoint = self.endpoint(provider)?;
        let options = CallOptions {
            timeout: endpoint.limits.timeout.min(DISCOVERY_TIMEOUT),
            max_response_bytes: endpoint.limits.max_response_bytes.min(DISCOVERY_BYTES),
            cancel: cancel.clone(),
        };
        let health = endpoint
            .provider
            .health(&endpoint.model, &options)
            .map_err(|error| error.redacted(&self.redactor));
        let (capabilities, discovery_error) =
            self.capabilities(endpoint, &endpoint.model, cancel, true);
        Ok(Probe {
            provider: endpoint.name.clone(),
            kind: endpoint.provider.kind(),
            model: endpoint.model.clone(),
            class: endpoint.gate.class(),
            ceiling: endpoint.gate.ceiling(),
            limits: endpoint.limits,
            health,
            capabilities,
            discovery_error,
            gate: endpoint.gate.labels(),
        })
    }

    fn endpoint(&self, name: &str) -> Result<&Endpoint, ProviderError> {
        self.endpoints.get(name).map(|endpoint| &**endpoint).ok_or_else(|| {
            ProviderError::new(ErrorKind::Misconfigured, format!("no provider named `{name}`"))
        })
    }

    fn run(
        &self,
        role_name: &str,
        request: &Request,
        cancel: &Cancel,
        mode: &mut Mode<'_>,
    ) -> Result<Completion, ProviderError> {
        let role = self.roles.get(role_name).ok_or_else(|| {
            ProviderError::new(
                ErrorKind::Misconfigured,
                format!("no role named `{role_name}` is configured"),
            )
        })?;
        let digest = request.digest();
        let counts = request.counts();
        let bytes = u64::try_from(request.content_bytes()).unwrap_or(u64::MAX);
        let estimated = estimate_tokens(request);
        let targets = role.plan.targets();
        let mut previous: Option<&str> = None;
        for (index, target) in targets.iter().enumerate() {
            let endpoint = self.endpoint(&target.provider)?;
            let model = match (index, role.model.as_deref()) {
                (0, Some(model)) => model,
                _ => endpoint.model.as_str(),
            };
            let call = Call {
                role,
                endpoint,
                model,
                fallback_from: previous,
                request,
                digest: &digest,
                counts,
                bytes,
                estimated,
            };
            match self.attempt(&call, cancel, mode) {
                Ok(completion) => return Ok(completion),
                Err(error) => {
                    let is_last = index + 1 == targets.len();
                    if !is_last
                        && error.kind().falls_back()
                        && !cancel.is_cancelled()
                        && !mode.delivered()
                    {
                        previous = Some(target.provider.as_str());
                        continue;
                    }
                    return Err(error.redacted(&self.redactor));
                }
            }
        }
        Err(ProviderError::new(ErrorKind::Misconfigured, "the role has no provider"))
    }

    fn attempt(
        &self,
        call: &Call<'_>,
        cancel: &Cancel,
        mode: &mut Mode<'_>,
    ) -> Result<Completion, ProviderError> {
        let endpoint = call.endpoint;
        if let Some(refusal) = endpoint.gate.clear(call.request, call.model, &self.redactor).err() {
            self.record_refusal(call, &refusal);
            return Err(ProviderError::new(ErrorKind::EgressRefused, refusal.to_string()));
        }
        cancel.check()?;
        let (capabilities, _) = self.capabilities_for(call, cancel);
        Self::supported(call, &capabilities)?;
        let allowance = call.role.budget.check(call.request, &capabilities)?;
        let mut sized = call.request.clone();
        sized.max_output_tokens = Some(allowance.max_output);
        let cleared = endpoint
            .gate
            .clear(&sized, call.model, &self.redactor)
            .map_err(|refusal| ProviderError::new(ErrorKind::EgressRefused, refusal.to_string()))?;
        let reservation = call.role.meter.reserve(allowance.reserved())?;
        let started = self.clock.now();
        let permit = endpoint.semaphore.acquire(endpoint.limits.timeout, cancel)?;
        let outcome = self.deliver(call, &cleared, cancel, mode);
        drop(permit);
        match outcome {
            Ok((mut response, attempts)) => {
                response.relabel(call.request.highest_label().unwrap_or(Sensitivity::Aggregate));
                let reported = response.usage.total();
                let charged = reported.unwrap_or_else(|| {
                    u64::from(allowance.estimated_input)
                        + estimate_text_tokens(response_bytes(&response))
                });
                reservation.settle(charged);
                Ok(Completion {
                    provider: endpoint.name.clone(),
                    model: call.model.to_owned(),
                    attempts,
                    fell_back_from: call.fallback_from.map(str::to_owned),
                    latency: self.clock.now().saturating_duration_since(started),
                    usage_estimated: reported.is_none(),
                    tokens_charged: charged,
                    response,
                })
            }
            Err(error) => Err(error),
        }
    }

    fn deliver(
        &self,
        call: &Call<'_>,
        cleared: &Cleared<'_>,
        cancel: &Cancel,
        mode: &mut Mode<'_>,
    ) -> Result<(Response, u32), ProviderError> {
        let endpoint = call.endpoint;
        let limits = endpoint.limits;
        let deadline = self.clock.now() + limits.retry.worst_case(limits.timeout);
        let options = CallOptions {
            timeout: limits.timeout,
            max_response_bytes: limits.max_response_bytes,
            cancel: cancel.clone(),
        };
        let mut attempt = 0_u32;
        loop {
            attempt += 1;
            cancel.check()?;
            let began = self.clock.now();
            let result = match mode {
                Mode::Complete => endpoint.provider.complete(cleared, &options),
                Mode::Stream { sink, delivered } => {
                    let mut forward = |event: &StreamEvent| -> ControlFlow<()> {
                        *delivered = true;
                        (**sink)(event)
                    };
                    endpoint.provider.stream(cleared, &options, &mut forward)
                }
            };
            let latency = self.clock.now().saturating_duration_since(began);
            match result {
                Ok(response) => {
                    self.record(call, attempt, Outcome::Succeeded, response.usage, Some(latency));
                    return Ok((response, attempt));
                }
                Err(error) => {
                    let error = error.redacted(&self.redactor);
                    self.record(
                        call,
                        attempt,
                        Outcome::Failed { kind: error.kind() },
                        Usage::default(),
                        Some(latency),
                    );
                    let again = error.kind().retryable()
                        && attempt < limits.retry.max_attempts()
                        && !mode.delivered();
                    if !again {
                        return Err(error);
                    }
                    let wait = {
                        let mut jitter = self.jitter.lock().unwrap_or_else(PoisonError::into_inner);
                        limits.retry.backoff(attempt, &mut jitter, error.retry_after())
                    };
                    if self.clock.now() + wait >= deadline {
                        return Err(error);
                    }
                    self.pause(wait, cancel)?;
                }
            }
        }
    }

    fn pause(&self, wait: Duration, cancel: &Cancel) -> Result<(), ProviderError> {
        let end = self.clock.now() + wait;
        loop {
            cancel.check()?;
            let now = self.clock.now();
            if now >= end {
                return Ok(());
            }
            self.clock.sleep((end - now).min(SLICE));
        }
    }

    fn supported(call: &Call<'_>, capabilities: &ModelCapabilities) -> Result<(), ProviderError> {
        let name = &call.endpoint.name;
        if !call.request.tools.is_empty() && !capabilities.supports_tools() {
            return Err(ProviderError::new(
                ErrorKind::Unsupported,
                format!(
                    "provider `{name}` is not known to support tool calling, declare `tool_calling = true` in its capabilities if the model does"
                ),
            ));
        }
        if call.request.response_format != ResponseFormat::Text
            && !capabilities.supports_structured_output()
        {
            return Err(ProviderError::new(
                ErrorKind::Unsupported,
                format!(
                    "provider `{name}` is not known to support structured output, declare `structured_output = true` in its capabilities if the model does"
                ),
            ));
        }
        Ok(())
    }

    fn capabilities_for(
        &self,
        call: &Call<'_>,
        cancel: &Cancel,
    ) -> (ModelCapabilities, Option<ProviderError>) {
        let declared = &call.endpoint.declared;
        let settled = !declared.context_window.is_unknown()
            && (call.request.tools.is_empty() || !declared.tool_calling.is_unknown())
            && (call.request.response_format == ResponseFormat::Text
                || !declared.structured_output.is_unknown());
        if settled {
            return (*declared, None);
        }
        self.capabilities(call.endpoint, call.model, cancel, false)
    }

    fn capabilities(
        &self,
        endpoint: &Endpoint,
        model: &str,
        cancel: &Cancel,
        refresh: bool,
    ) -> (ModelCapabilities, Option<ProviderError>) {
        let now = self.clock.now();
        {
            let cache = endpoint.discovered.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(found) = cache.get(model) {
                let ttl = if found.error.is_some() { DISCOVERY_RETRY } else { DISCOVERY_TTL };
                if !refresh && now.saturating_duration_since(found.at) < ttl {
                    return (
                        ModelCapabilities::resolve(&endpoint.declared, &found.capabilities),
                        found.error.clone(),
                    );
                }
            }
        }
        let options = CallOptions {
            timeout: endpoint.limits.timeout.min(DISCOVERY_TIMEOUT),
            max_response_bytes: endpoint.limits.max_response_bytes.min(DISCOVERY_BYTES),
            cancel: cancel.clone(),
        };
        let (found, error) = match endpoint.provider.discover(model, &options) {
            Ok(capabilities) => (capabilities, None),
            Err(error) => (ModelCapabilities::default(), Some(error.redacted(&self.redactor))),
        };
        let mut cache = endpoint.discovered.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.len() >= DISCOVERY_MODELS {
            cache.clear();
        }
        cache.insert(
            model.to_owned(),
            Discovered { at: now, capabilities: found, error: error.clone() },
        );
        (ModelCapabilities::resolve(&endpoint.declared, &found), error)
    }

    fn record_refusal(&self, call: &Call<'_>, refusal: &Refusal) {
        let blocked = u32::try_from(refusal.blocked().len()).unwrap_or(u32::MAX);
        let outcome = Outcome::Refused { blocked, reasons: refusal.reasons() };
        self.record(call, 0, outcome, Usage::default(), None);
    }

    fn record(
        &self,
        call: &Call<'_>,
        attempt: u32,
        outcome: Outcome,
        usage: Usage,
        latency: Option<Duration>,
    ) {
        self.audit.record(AuditRecord {
            sequence: 0,
            at: self.clock.wall(),
            role: Some(call.role.name.clone()),
            provider: call.endpoint.name.clone(),
            model: call.model.to_owned(),
            class: call.endpoint.gate.class(),
            ceiling: call.endpoint.gate.ceiling(),
            attempt,
            fallback_from: call.fallback_from.map(str::to_owned),
            outcome,
            parts: call.counts,
            request_bytes: call.bytes,
            estimated_input_tokens: call.estimated,
            request_digest: call.digest.to_owned(),
            usage,
            latency_millis: latency
                .map(|value| u64::try_from(value.as_millis()).unwrap_or(u64::MAX)),
        });
    }
}

fn response_bytes(response: &Response) -> usize {
    let mut total = 0_usize;
    for part in &response.message.parts {
        part.for_each_text(|text| total = total.saturating_add(text.len()));
    }
    total
}
