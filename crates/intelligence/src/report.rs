use std::time::Instant;

use serde::Serialize;
use sysora_provider::{Cancel, Message, ModelCapabilities, Request, Sensitivity};
use sysora_secret::Resolver;

use crate::factory::{BuildFailure, PROBE_ROLE};
use crate::schema::ProvidersFile;

pub const ANSWER_PREVIEW: usize = 80;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub ok: bool,
    pub latency_millis: Option<u64>,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GateLine {
    pub label: &'static str,
    pub allowed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TestReport {
    pub provider: String,
    pub kind: &'static str,
    pub model: String,
    pub class: String,
    pub ceiling: String,
    pub timeout_seconds: u64,
    pub health: Check,
    pub model_available: Option<bool>,
    pub capabilities: ModelCapabilities,
    pub discovery: Option<String>,
    pub gate: Vec<GateLine>,
    pub request: Option<Check>,
}

impl TestReport {
    pub fn passed(&self) -> bool {
        self.health.ok && self.request.as_ref().is_none_or(|check| check.ok)
    }
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub fn run(
    file: &ProvidersFile,
    name: &str,
    resolver: &Resolver,
    cancel: &Cancel,
    send_request: bool,
) -> Result<TestReport, BuildFailure> {
    let gateway = file.build(resolver, Some(name))?;
    let probe = gateway.probe(name, cancel).map_err(|_| BuildFailure::Unknown(name.to_owned()))?;
    let (health, model_available) = match &probe.health {
        Ok(found) => (
            Check {
                ok: true,
                latency_millis: Some(found.latency_millis),
                detail: "reachable".into(),
            },
            found.model_available,
        ),
        Err(error) => (
            Check { ok: false, latency_millis: None, detail: format!("{}: {error}", error.kind()) },
            None,
        ),
    };
    let request = send_request.then(|| {
        let ask = Request::new(vec![
            Message::system("Reply with the single word ok."),
            Message::user("ping", Sensitivity::Aggregate),
        ]);
        let started = Instant::now();
        match gateway.complete(PROBE_ROLE, &ask, cancel) {
            Ok(done) => {
                let text: String = done.response.text().chars().take(ANSWER_PREVIEW).collect();
                Check { ok: true, latency_millis: Some(millis(started)), detail: text }
            }
            Err(error) => Check {
                ok: false,
                latency_millis: Some(millis(started)),
                detail: format!("{}: {error}", error.kind()),
            },
        }
    });
    Ok(TestReport {
        provider: probe.provider,
        kind: probe.kind,
        model: probe.model,
        class: probe.class.to_string(),
        ceiling: probe.ceiling.to_string(),
        timeout_seconds: probe.limits.timeout.as_secs(),
        health,
        model_available,
        capabilities: probe.capabilities,
        discovery: probe.discovery_error.map(|error| format!("{}: {error}", error.kind())),
        gate: probe
            .gate
            .iter()
            .map(|(label, allowed)| GateLine { label: label.as_str(), allowed: *allowed })
            .collect(),
        request,
    })
}
