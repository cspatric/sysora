use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use sysora_audit::Digest;
use sysora_policy::{Decision, Engine, RateLedger, Request};
use sysora_telemetry::Timestamp;
use sysora_tool::{Capability, Grant, Provenance, RiskClass, Scope};
use thiserror::Error;

use crate::store;

#[derive(Clone, Debug)]
pub struct AuthRequest {
    pub action: String,
    pub hash: Digest,
    pub requester: String,
    pub role: String,
    pub params: Value,
    pub risk: RiskClass,
    pub reversible: bool,
    pub provenance: Provenance,
    pub approved: bool,
    pub at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    NeedsApproval(String),
    Deny(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub verdict: Verdict,
    pub rule: Option<String>,
    pub policy: Option<Digest>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthorityError {
    #[error("the authority is unreachable: {0}")]
    Unreachable(String),
    #[error("the authority answered in a way that cannot be used: {0}")]
    Malformed(String),
}

pub trait Authority: Send + Sync {
    fn authorize(&self, request: &AuthRequest) -> Result<Answer, AuthorityError>;
}

#[derive(Debug)]
pub struct PolicyAuthority {
    engine: Arc<Engine>,
    ledger: Option<PathBuf>,
}

impl PolicyAuthority {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self { engine, ledger: None }
    }

    pub fn with_ledger(engine: Arc<Engine>, path: PathBuf) -> Result<Self, AuthorityError> {
        let entries: Option<BTreeMap<String, Vec<Timestamp>>> =
            store::load(&path).map_err(|error| AuthorityError::Unreachable(error.to_string()))?;
        if let Some(entries) = entries {
            engine.restore_ledger(RateLedger::from_entries(entries));
        }
        Ok(Self { engine, ledger: Some(path) })
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }
}

impl Authority for PolicyAuthority {
    fn authorize(&self, request: &AuthRequest) -> Result<Answer, AuthorityError> {
        let tool = format!("action.{}", request.action);
        let requirements = vec![Capability::new("remediate", Scope::names(&[&request.action]))];
        let grant = Grant::new("executor", &request.role, requirements.clone(), request.risk)
            .map_err(|error| AuthorityError::Malformed(error.to_string()))?;
        let mut policy_request = Request {
            role: request.role.clone(),
            tool,
            risk: request.risk,
            reversible: request.reversible,
            output_sensitivity: sysora_tool::Sensitivity::Aggregate,
            arguments: request.params.clone(),
            argument_provenance: BTreeMap::new(),
            default_provenance: request.provenance,
            requirements,
            grant,
            at: request.at,
            approved: false,
            canonical: BTreeMap::new(),
        };
        if request.approved {
            policy_request = policy_request.approved();
        }
        let authorization = self.engine.authorize(policy_request);
        if let Some(path) = &self.ledger {
            store::save(path, &self.engine.ledger_entries())
                .map_err(|error| AuthorityError::Unreachable(error.to_string()))?;
        }
        let decision = authorization.evaluation.decision;
        let rule = decision.rule().map(str::to_owned);
        let reason = decision.reason();
        let verdict = match decision {
            Decision::Allow { .. } => Verdict::Allow,
            Decision::NeedsApproval { .. } => Verdict::NeedsApproval(reason),
            Decision::Deny { .. } => Verdict::Deny(reason),
        };
        Ok(Answer { verdict, rule, policy: authorization.policy })
    }
}
