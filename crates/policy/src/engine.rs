use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use sysora_audit::{Digest, Event, PolicyOutcome};
use sysora_telemetry::Timestamp;

use crate::decide::evaluate;
use crate::decision::{Decision, Evaluation};
use crate::error::{MAX_POLICY_BYTES, PolicyError};
use crate::policy::{Policy, Warning};
use crate::rate::RateLedger;
use crate::request::Request;
use crate::resolve::PathResolver;
use crate::trust::{Trust, read_trusted};

#[derive(Clone, Debug)]
pub struct LoadReport {
    pub outcome: PolicyOutcome,
    pub policy: Option<Digest>,
    pub rules: u32,
    pub reason: Option<String>,
    pub warnings: Vec<Warning>,
}

impl LoadReport {
    pub fn into_event(self) -> Event {
        Event::PolicyLoaded {
            policy: self.policy,
            outcome: self.outcome,
            rules: self.rules,
            reason: self.reason,
        }
    }
}

pub fn load_policy(
    path: &Path,
    trust: &Trust,
    resolver: &dyn PathResolver,
    now: Timestamp,
) -> Result<Policy, PolicyError> {
    let bytes = read_trusted(path, trust, MAX_POLICY_BYTES)?;
    let text = String::from_utf8(bytes)
        .map_err(|_| PolicyError::Syntax("the file is not valid UTF-8".to_owned()))?;
    Policy::parse(&text, now, resolver)
}

enum Source {
    File { path: PathBuf, trust: Trust },
    Fixed,
}

pub struct PolicyStore {
    source: Source,
    resolver: Arc<dyn PathResolver>,
    current: RwLock<Arc<Policy>>,
}

impl std::fmt::Debug for PolicyStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("PolicyStore").field("path", &self.path()).finish_non_exhaustive()
    }
}

fn rule_count(policy: &Policy) -> u32 {
    u32::try_from(policy.rules().len()).unwrap_or(u32::MAX)
}

impl PolicyStore {
    pub fn new(path: PathBuf, trust: Trust, resolver: Arc<dyn PathResolver>) -> Self {
        Self {
            source: Source::File { path, trust },
            resolver,
            current: RwLock::new(Arc::new(Policy::deny_all())),
        }
    }

    pub fn fixed(policy: Policy, resolver: Arc<dyn PathResolver>) -> Self {
        Self { source: Source::Fixed, resolver, current: RwLock::new(Arc::new(policy)) }
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.source {
            Source::File { path, .. } => Some(path),
            Source::Fixed => None,
        }
    }

    pub fn resolver(&self) -> &dyn PathResolver {
        self.resolver.as_ref()
    }

    pub fn current(&self) -> Arc<Policy> {
        Arc::clone(&self.current.read().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn reload(&self, now: Timestamp) -> LoadReport {
        let previous = self.current();
        let Source::File { path, trust } = &self.source else {
            return LoadReport {
                outcome: PolicyOutcome::Reloaded,
                policy: previous.hash(),
                rules: rule_count(&previous),
                reason: None,
                warnings: previous.warnings().to_vec(),
            };
        };
        match load_policy(path, trust, self.resolver.as_ref(), now) {
            Ok(policy) => {
                let outcome = if previous.is_deny_all() {
                    PolicyOutcome::Loaded
                } else {
                    PolicyOutcome::Reloaded
                };
                let report = LoadReport {
                    outcome,
                    policy: policy.hash(),
                    rules: rule_count(&policy),
                    reason: None,
                    warnings: policy.warnings().to_vec(),
                };
                *self.current.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(policy);
                report
            }
            Err(error) if error.is_missing() => {
                *self.current.write().unwrap_or_else(PoisonError::into_inner) =
                    Arc::new(Policy::deny_all());
                LoadReport {
                    outcome: PolicyOutcome::Missing,
                    policy: None,
                    rules: 0,
                    reason: Some(error.to_string()),
                    warnings: Vec::new(),
                }
            }
            Err(error) if previous.is_deny_all() => LoadReport {
                outcome: PolicyOutcome::Rejected,
                policy: None,
                rules: 0,
                reason: Some(error.to_string()),
                warnings: Vec::new(),
            },
            Err(error) => LoadReport {
                outcome: PolicyOutcome::KeptPrevious,
                policy: previous.hash(),
                rules: rule_count(&previous),
                reason: Some(error.to_string()),
                warnings: Vec::new(),
            },
        }
    }
}

pub(crate) fn authorize_with(
    policy: &Policy,
    ledger: &mut RateLedger,
    resolver: &dyn PathResolver,
    mut request: Request,
) -> Evaluation {
    request.resolve_paths(policy.path_arguments(), resolver);
    let rates = ledger.snapshot(policy.rate_limits(), request.at);
    let evaluation = evaluate(policy, &request, &rates);
    if let Decision::Allow { rule, .. } = &evaluation.decision
        && let Some(limit) = policy.rule(rule).and_then(|found| found.rate.as_ref())
    {
        ledger.record(rule, limit, request.at);
    }
    evaluation
}

#[derive(Clone, Debug)]
pub struct Authorization {
    pub evaluation: Evaluation,
    pub policy: Option<Digest>,
}

#[derive(Debug)]
pub struct Engine {
    store: Arc<PolicyStore>,
    ledger: Mutex<RateLedger>,
}

impl Engine {
    pub fn new(store: Arc<PolicyStore>) -> Self {
        Self { store, ledger: Mutex::new(RateLedger::new()) }
    }

    pub fn fixed(policy: Policy, resolver: Arc<dyn PathResolver>) -> Self {
        Self::new(Arc::new(PolicyStore::fixed(policy, resolver)))
    }

    pub fn store(&self) -> &PolicyStore {
        &self.store
    }

    pub fn authorize(&self, request: Request) -> Authorization {
        let policy = self.store.current();
        let mut ledger = self.ledger.lock().unwrap_or_else(PoisonError::into_inner);
        let evaluation = authorize_with(&policy, &mut ledger, self.store.resolver(), request);
        Authorization { evaluation, policy: policy.hash() }
    }

    pub fn reload(&self, now: Timestamp) -> LoadReport {
        let report = self.store.reload(now);
        let policy = self.store.current();
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner).retain(policy.rate_limits());
        report
    }

    pub fn restore_ledger(&self, restored: RateLedger) {
        let policy = self.store.current();
        let mut ledger = self.ledger.lock().unwrap_or_else(PoisonError::into_inner);
        *ledger = restored;
        ledger.retain(policy.rate_limits());
    }

    pub fn ledger_entries(&self) -> std::collections::BTreeMap<String, Vec<Timestamp>> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner).entries()
    }
}
