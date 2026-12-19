use std::path::{Path, PathBuf};

use serde_json::Value;
use sysora_audit::{
    Actor, AuditConfig, Decision, Digest, Event, Key, Receipt, RollbackOutcome, Writer,
};
use sysora_telemetry::Timestamp;
use sysora_tool::{Approval, NonceLedger, Provenance, RiskClass, action_digest};

use crate::action::{Action, Catalog, Plan, Restoration, Restored, Verification};
use crate::authority::{Answer, AuthRequest, Authority, Verdict};
use crate::error::{ExecutorError, Refusal};
use crate::record::{self, Record};
use crate::roots::Roots;
use crate::store;

const NONCES_FILE: &str = "nonces.json";
const AUDIT_DIR: &str = "audit";
const MAX_REASON_BYTES: usize = 200;

#[derive(Clone, Debug)]
pub struct ExecutorConfig {
    pub dir: PathBuf,
    pub roots: Roots,
    pub audit: AuditConfig,
}

impl ExecutorConfig {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), roots: Roots::default(), audit: AuditConfig::default() }
    }
}

#[derive(Clone, Debug)]
pub struct ActionRequest {
    pub action: String,
    pub params: Value,
    pub requester: Actor,
    pub role: String,
    pub provenance: Provenance,
    pub approval: Option<Approval>,
    pub dry_run: bool,
}

impl ActionRequest {
    pub fn new(action: &str, params: Value, requester: Actor, role: &str) -> Self {
        Self {
            action: action.to_owned(),
            params,
            requester,
            role: role.to_owned(),
            provenance: Provenance::Operator,
            approval: None,
            dry_run: false,
        }
    }

    #[must_use]
    pub fn dry_run(mut self) -> Self {
        self.dry_run = true;
        self
    }

    #[must_use]
    pub fn approved_by(mut self, approval: Approval) -> Self {
        self.approval = Some(approval);
        self
    }

    #[must_use]
    pub fn derived_from(mut self, provenance: Provenance) -> Self {
        self.provenance = provenance;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    pub hash: Digest,
    pub record: Option<String>,
    pub plan: Plan,
    pub verification: Verification,
    pub rolled_back: Option<Restoration>,
    pub audit: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    DryRun { hash: Digest, plan: Plan, audit: String },
    NeedsApproval { hash: Digest, reason: String, audit: String },
    Applied(Box<Applied>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RolledBack {
    pub record: String,
    pub restoration: Restoration,
    pub audit: String,
}

pub struct Executor {
    catalog: Catalog,
    authority: Box<dyn Authority>,
    writer: Writer,
    dir: PathBuf,
    roots: Roots,
    nonces: NonceLedger,
}

fn clip(text: &str) -> String {
    text.chars().take(MAX_REASON_BYTES).collect()
}

fn open_nonces(dir: &Path) -> Result<NonceLedger, ExecutorError> {
    store::load(&dir.join(NONCES_FILE))
        .map(Option::unwrap_or_default)
        .map_err(|error| ExecutorError::State(error.to_string()))
}

impl Executor {
    pub fn initialize(
        config: &ExecutorConfig,
        catalog: Catalog,
        authority: Box<dyn Authority>,
        now: Timestamp,
    ) -> Result<(Self, Key), ExecutorError> {
        store::private_directory(&config.dir)
            .map_err(|error| ExecutorError::State(error.to_string()))?;
        let (writer, key) = Writer::initialize(
            &config.dir.join(AUDIT_DIR),
            &config.audit,
            now,
            &Actor::system("executor"),
        )?;
        let nonces = open_nonces(&config.dir)?;
        Ok((
            Self {
                catalog,
                authority,
                writer,
                dir: config.dir.clone(),
                roots: config.roots.clone(),
                nonces,
            },
            key,
        ))
    }

    pub fn open(
        config: &ExecutorConfig,
        catalog: Catalog,
        authority: Box<dyn Authority>,
    ) -> Result<Self, ExecutorError> {
        let writer = Writer::open(&config.dir.join(AUDIT_DIR), &config.audit)?;
        let nonces = open_nonces(&config.dir)?;
        Ok(Self {
            catalog,
            authority,
            writer,
            dir: config.dir.clone(),
            roots: config.roots.clone(),
            nonces,
        })
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn records(&self) -> Result<Vec<Record>, ExecutorError> {
        record::list(&self.dir)
    }

    fn log(
        &mut self,
        at: Timestamp,
        actor: &Actor,
        event: &Event,
    ) -> Result<Receipt, ExecutorError> {
        Ok(self.writer.append(at, actor, event)?)
    }

    fn refuse(
        &mut self,
        at: Timestamp,
        actor: &Actor,
        action: &str,
        hash: Option<Digest>,
        refusal: Refusal,
    ) -> ExecutorError {
        let event =
            Event::ActionRefused { action: clip(action), hash, reason: clip(&refusal.to_string()) };
        match self.log(at, actor, &event) {
            Ok(_) => ExecutorError::Refused(refusal),
            Err(error) => error,
        }
    }

    fn ask(
        &mut self,
        request: &ActionRequest,
        action: &dyn Action,
        hash: Digest,
        risk: RiskClass,
        approved: bool,
        now: Timestamp,
    ) -> Result<Answer, ExecutorError> {
        let info = action.info();
        let question = AuthRequest {
            action: info.name.to_owned(),
            hash,
            requester: request.requester.id.clone(),
            role: request.role.clone(),
            params: request.params.clone(),
            risk,
            reversible: info.reversible,
            provenance: request.provenance,
            approved,
            at: now,
        };
        let answer = match self.authority.authorize(&question) {
            Ok(answer) => answer,
            Err(error) => {
                return Err(self.refuse(
                    now,
                    &request.requester,
                    info.name,
                    Some(hash),
                    Refusal::AuthorityUnavailable(error.to_string()),
                ));
            }
        };
        let decision = match answer.verdict {
            Verdict::Allow => Decision::Allow,
            Verdict::NeedsApproval(_) => Decision::NeedsApproval,
            Verdict::Deny(_) => Decision::Deny,
        };
        self.log(
            now,
            &request.requester,
            &Event::ActionAuthorized {
                action: info.name.to_owned(),
                requester: request.requester.id.clone(),
                hash,
                decision,
                rule: answer.rule.clone(),
                policy: answer.policy,
            },
        )?;
        Ok(answer)
    }

    pub fn run(
        &mut self,
        request: &ActionRequest,
        now: Timestamp,
    ) -> Result<Outcome, ExecutorError> {
        let actor = request.requester.clone();
        let Some(action) = self.catalog.get(&request.action) else {
            return Err(self.refuse(
                now,
                &actor,
                &request.action,
                None,
                Refusal::UnknownAction(clip(&request.action)),
            ));
        };
        let name = action.info().name;
        if let Err(error) = action.info().check(&request.params) {
            return Err(self.refuse(
                now,
                &actor,
                name,
                None,
                Refusal::Parameters(error.to_string()),
            ));
        }
        let mut normalized = request.clone();
        normalized.params = action.normalize(&request.params);
        let request = &normalized;
        let hash = action_digest("remediation", name, &request.params, None);
        if request.dry_run {
            return self.dry_run(request, action.as_ref(), hash, now);
        }
        let risk = action.info().risk;
        let mut answer = self.ask(request, action.as_ref(), hash, risk, false, now)?;
        let mut approval_id = None;
        let reason = match &answer.verdict {
            Verdict::Deny(reason) => {
                return Err(self.refuse(
                    now,
                    &actor,
                    name,
                    Some(hash),
                    Refusal::Denied(clip(reason)),
                ));
            }
            Verdict::NeedsApproval(reason) => Some(reason.clone()),
            Verdict::Allow if !action.info().reversible => {
                Some("the action cannot be undone, so a human must approve it".to_owned())
            }
            Verdict::Allow => None,
        };
        if let Some(reason) = reason {
            let Some(approval) = &request.approval else {
                let audit = self.log_pending(now, &actor, name, hash, &reason)?;
                return Ok(Outcome::NeedsApproval { hash, reason, audit });
            };
            if let Err(error) = self.nonces.consume(approval, &hash, now) {
                return Err(self.refuse(
                    now,
                    &actor,
                    name,
                    Some(hash),
                    Refusal::Approval(error.to_string()),
                ));
            }
            if let Err(error) = store::save(&self.dir.join(NONCES_FILE), &self.nonces) {
                return Err(self.refuse(
                    now,
                    &actor,
                    name,
                    Some(hash),
                    Refusal::Approval(format!("the nonce ledger cannot be saved: {error}")),
                ));
            }
            approval_id = Some(approval.id.clone());
            answer = self.ask(request, action.as_ref(), hash, risk, true, now)?;
            if let Verdict::Deny(reason) | Verdict::NeedsApproval(reason) = &answer.verdict {
                return Err(self.refuse(
                    now,
                    &actor,
                    name,
                    Some(hash),
                    Refusal::Denied(clip(reason)),
                ));
            }
        }
        self.apply(request, action.as_ref(), hash, approval_id, now)
    }

    fn log_pending(
        &mut self,
        now: Timestamp,
        actor: &Actor,
        name: &str,
        hash: Digest,
        reason: &str,
    ) -> Result<String, ExecutorError> {
        let receipt = self.log(
            now,
            actor,
            &Event::ActionRefused {
                action: name.to_owned(),
                hash: Some(hash),
                reason: clip(&format!("waiting for approval: {reason}")),
            },
        )?;
        Ok(receipt.reference())
    }

    fn dry_run(
        &mut self,
        request: &ActionRequest,
        action: &dyn Action,
        hash: Digest,
        now: Timestamp,
    ) -> Result<Outcome, ExecutorError> {
        let actor = request.requester.clone();
        let name = action.info().name;
        let answer = self.ask(request, action, hash, RiskClass::Simulate, false, now)?;
        if let Verdict::Deny(reason) | Verdict::NeedsApproval(reason) = &answer.verdict {
            return Err(self.refuse(now, &actor, name, Some(hash), Refusal::Denied(clip(reason))));
        }
        let plan = match action.plan(&request.params, &self.roots) {
            Ok(plan) => plan,
            Err(error) => {
                return Err(self.refuse(
                    now,
                    &actor,
                    name,
                    Some(hash),
                    Refusal::Action(error.to_string()),
                ));
            }
        };
        let receipt = self.log(
            now,
            &actor,
            &Event::ActionPlanned {
                action: name.to_owned(),
                hash,
                changes: u32::try_from(plan.changes.len()).unwrap_or(u32::MAX),
            },
        )?;
        Ok(Outcome::DryRun { hash, plan, audit: receipt.reference() })
    }

    fn apply(
        &mut self,
        request: &ActionRequest,
        action: &dyn Action,
        hash: Digest,
        approval: Option<String>,
        now: Timestamp,
    ) -> Result<Outcome, ExecutorError> {
        let actor = request.requester.clone();
        let name = action.info().name;
        let plan = match action.plan(&request.params, &self.roots) {
            Ok(plan) => plan,
            Err(error) => {
                return Err(self.refuse(
                    now,
                    &actor,
                    name,
                    Some(hash),
                    Refusal::Action(error.to_string()),
                ));
            }
        };
        let changes = u32::try_from(plan.changes.len()).unwrap_or(u32::MAX);
        self.log(now, &actor, &Event::ActionPlanned { action: name.to_owned(), hash, changes })?;
        if plan.is_noop() {
            let verification = self.verify(action, &plan, request);
            let receipt = self.log_verified(now, &actor, name, hash, &verification)?;
            return Ok(Outcome::Applied(Box::new(Applied {
                hash,
                record: None,
                plan,
                verification,
                rolled_back: None,
                audit: receipt.reference(),
            })));
        }
        let id = format!("{}-{}", &hash.to_hex()[..16], now.as_unix_millis());
        let record = Record {
            id: id.clone(),
            action: name.to_owned(),
            params: request.params.clone(),
            hash,
            plan: plan.clone(),
            requester: actor.id.clone(),
            role: request.role.clone(),
            applied_at: now,
            rolled_back_at: None,
        };
        if let Err(error) = record::save(&self.dir, &record) {
            return Err(self.refuse(
                now,
                &actor,
                name,
                Some(hash),
                Refusal::Action(error.to_string()),
            ));
        }
        if let Err(error) = action.apply(&plan, &request.params, &self.roots) {
            record::remove(&self.dir, &id);
            return Err(self.refuse(
                now,
                &actor,
                name,
                Some(hash),
                Refusal::Action(format!("applying failed: {error}")),
            ));
        }
        self.log(
            now,
            &actor,
            &Event::ActionApplied { action: name.to_owned(), hash, changes, approval },
        )?;
        let verification = self.verify(action, &plan, request);
        let mut receipt = self.log_verified(now, &actor, name, hash, &verification)?;
        let mut rolled_back = None;
        if !verification.verified && action.info().reversible {
            let restoration =
                action.rollback(&plan, &request.params, &self.roots).unwrap_or_else(|error| {
                    Restoration { restored: Restored::No, detail: clip(&error.to_string()) }
                });
            receipt = self.log_rollback(now, &actor, name, hash, &restoration)?;
            if restoration.restored == Restored::Yes {
                let mut stored = record;
                stored.rolled_back_at = Some(now);
                record::save(&self.dir, &stored)?;
            }
            rolled_back = Some(restoration);
        }
        Ok(Outcome::Applied(Box::new(Applied {
            hash,
            record: Some(id),
            plan,
            verification,
            rolled_back,
            audit: receipt.reference(),
        })))
    }

    fn verify(&self, action: &dyn Action, plan: &Plan, request: &ActionRequest) -> Verification {
        action.verify(plan, &request.params, &self.roots).unwrap_or_else(|error| Verification {
            verified: false,
            detail: clip(&error.to_string()),
        })
    }

    fn log_verified(
        &mut self,
        now: Timestamp,
        actor: &Actor,
        name: &str,
        hash: Digest,
        verification: &Verification,
    ) -> Result<Receipt, ExecutorError> {
        self.log(
            now,
            actor,
            &Event::ActionVerified {
                action: name.to_owned(),
                hash,
                verified: verification.verified,
                detail: clip(&verification.detail),
            },
        )
    }

    fn log_rollback(
        &mut self,
        now: Timestamp,
        actor: &Actor,
        name: &str,
        hash: Digest,
        restoration: &Restoration,
    ) -> Result<Receipt, ExecutorError> {
        let outcome = match restoration.restored {
            Restored::Yes => RollbackOutcome::Restored,
            Restored::No => RollbackOutcome::Failed,
        };
        self.log(
            now,
            actor,
            &Event::ActionRolledBack {
                action: name.to_owned(),
                hash,
                outcome,
                detail: clip(&restoration.detail),
            },
        )
    }

    pub fn rollback(
        &mut self,
        id: &str,
        requester: &Actor,
        role: &str,
        now: Timestamp,
    ) -> Result<RolledBack, ExecutorError> {
        let Some(stored) = record::load(&self.dir, id)? else {
            return Err(self.refuse(
                now,
                requester,
                "rollback",
                None,
                Refusal::UnknownRecord(clip(id)),
            ));
        };
        if stored.rolled_back_at.is_some() {
            return Err(self.refuse(
                now,
                requester,
                &stored.action,
                Some(stored.hash),
                Refusal::AlreadyRolledBack(stored.id.clone()),
            ));
        }
        let Some(action) = self.catalog.get(&stored.action) else {
            return Err(self.refuse(
                now,
                requester,
                &stored.action,
                Some(stored.hash),
                Refusal::UnknownAction(clip(&stored.action)),
            ));
        };
        if !action.info().reversible {
            return Err(self.refuse(
                now,
                requester,
                &stored.action,
                Some(stored.hash),
                Refusal::NotReversible("it is not reversible".to_owned()),
            ));
        }
        let request =
            ActionRequest::new(&stored.action, stored.params.clone(), requester.clone(), role);
        let answer =
            self.ask(&request, action.as_ref(), stored.hash, action.info().risk, true, now)?;
        if let Verdict::Deny(reason) = &answer.verdict {
            return Err(self.refuse(
                now,
                requester,
                &stored.action,
                Some(stored.hash),
                Refusal::Denied(clip(reason)),
            ));
        }
        let restoration = match action.rollback(&stored.plan, &stored.params, &self.roots) {
            Ok(restoration) => restoration,
            Err(error) => Restoration { restored: Restored::No, detail: clip(&error.to_string()) },
        };
        let receipt =
            self.log_rollback(now, requester, &stored.action, stored.hash, &restoration)?;
        if restoration.restored == Restored::Yes {
            let mut updated = stored.clone();
            updated.rolled_back_at = Some(now);
            record::save(&self.dir, &updated)?;
        }
        Ok(RolledBack { record: stored.id, restoration, audit: receipt.reference() })
    }
}

impl std::fmt::Debug for Executor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Executor").field("catalog", &self.catalog).finish_non_exhaustive()
    }
}
