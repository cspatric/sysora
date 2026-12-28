use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysora_telemetry::Timestamp;

use crate::digest::Digest;
use crate::redact::{Excerpt, clean_text};

pub const ACTOR_ID_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Operator,
    Agent,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: String,
}

impl Actor {
    pub fn new(kind: ActorKind, id: &str) -> Self {
        Self { kind, id: clean_text(id, ACTOR_ID_BYTES) }
    }

    pub fn operator(id: &str) -> Self {
        Self::new(ActorKind::Operator, id)
    }

    pub fn agent(id: &str) -> Self {
        Self::new(ActorKind::Agent, id)
    }

    pub fn system(id: &str) -> Self {
        Self::new(ActorKind::System, id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Deny,
    NeedsApproval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOutcome {
    Granted,
    Denied,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyOutcome {
    Loaded,
    Reloaded,
    Rejected,
    Missing,
    KeptPrevious,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackOutcome {
    Restored,
    NotPossible,
    Failed,
    NotNeeded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetRecord {
    pub steps: u32,
    pub tool_calls: u32,
    pub tokens: u64,
    pub wall_ms: u64,
    pub tool_cost: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRecord {
    pub name: String,
    pub outcome: String,
    pub detail: String,
}

impl CheckRecord {
    pub fn new(name: &str, outcome: &str, detail: &str) -> Self {
        Self {
            name: clean_text(name, 64),
            outcome: clean_text(outcome, 32),
            detail: clean_text(detail, 200),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    ChainStarted {
        created_by: String,
    },
    ChainRecovered {
        discarded_bytes: u64,
        replayed_entries: u64,
    },
    PolicyLoaded {
        policy: Option<Digest>,
        outcome: PolicyOutcome,
        rules: u32,
        reason: Option<String>,
    },
    SessionStarted {
        session: String,
        role: String,
        task: Digest,
        tool_catalog: Digest,
        policy: Option<Digest>,
        grant: String,
        ceiling: String,
        budget: BudgetRecord,
    },
    StateChanged {
        session: String,
        from: String,
        to: String,
        reason: String,
    },
    ModelRequested {
        session: String,
        step: u32,
        request: Digest,
        tools_offered: u32,
        estimated_input_tokens: u64,
    },
    ModelResponded {
        session: String,
        step: u32,
        response: Digest,
        input_tokens: u64,
        output_tokens: u64,
        stop: String,
    },
    ModelFailed {
        session: String,
        step: u32,
        error: Excerpt,
    },
    ToolRequested {
        session: String,
        step: u32,
        call: String,
        tool: String,
        risk: String,
        arguments: Digest,
        argument_names: Vec<String>,
        weakest_provenance: String,
        grant: String,
    },
    PolicyDecided {
        session: String,
        call: String,
        tool: String,
        decision: Decision,
        rule: Option<String>,
        reason: String,
        policy: Option<Digest>,
    },
    ApprovalRequested {
        session: String,
        call: String,
        approval: String,
        action: Digest,
        expires_at: Timestamp,
    },
    ApprovalResolved {
        session: String,
        call: String,
        approval: String,
        action: Digest,
        outcome: ApprovalOutcome,
        approver: Option<String>,
    },
    ToolExecuted {
        session: String,
        call: String,
        tool: String,
        outcome: ToolOutcome,
        result: Option<Digest>,
        evidence: Vec<String>,
        duration_ms: u64,
        excerpt: Option<Excerpt>,
    },
    Verification {
        session: String,
        verdict: String,
        checks: Vec<CheckRecord>,
    },
    Escalated {
        session: String,
        reason: String,
        steps: u32,
        tool_calls: u32,
        tokens: u64,
    },
    SessionFinished {
        session: String,
        state: String,
        steps: u32,
        tool_calls: u32,
        tokens: u64,
    },
    ActionAuthorized {
        action: String,
        requester: String,
        hash: Digest,
        decision: Decision,
        rule: Option<String>,
        policy: Option<Digest>,
    },
    ActionPlanned {
        action: String,
        hash: Digest,
        changes: u32,
    },
    ActionApplied {
        action: String,
        hash: Digest,
        changes: u32,
        approval: Option<String>,
    },
    ActionVerified {
        action: String,
        hash: Digest,
        verified: bool,
        detail: String,
    },
    ActionRolledBack {
        action: String,
        hash: Digest,
        outcome: RollbackOutcome,
        detail: String,
    },
    ActionRefused {
        action: String,
        hash: Option<Digest>,
        reason: String,
    },
}

impl Event {
    pub fn kind(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|value| value.get("kind").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default()
    }

    pub fn session(&self) -> Option<&str> {
        match self {
            Self::SessionStarted { session, .. }
            | Self::StateChanged { session, .. }
            | Self::ModelRequested { session, .. }
            | Self::ModelResponded { session, .. }
            | Self::ModelFailed { session, .. }
            | Self::ToolRequested { session, .. }
            | Self::PolicyDecided { session, .. }
            | Self::ApprovalRequested { session, .. }
            | Self::ApprovalResolved { session, .. }
            | Self::ToolExecuted { session, .. }
            | Self::Verification { session, .. }
            | Self::Escalated { session, .. }
            | Self::SessionFinished { session, .. } => Some(session),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Actor, ActorKind, Decision, Event};
    use crate::digest::Digest;

    #[test]
    fn events_are_tagged_by_kind_in_snake_case() {
        let event = Event::PolicyDecided {
            session: "s1".to_owned(),
            call: "c1".to_owned(),
            tool: "evidence.series".to_owned(),
            decision: Decision::NeedsApproval,
            rule: Some("r1".to_owned()),
            reason: "approval is required".to_owned(),
            policy: Some(Digest::of(b"policy")),
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["kind"], "policy_decided");
        assert_eq!(value["decision"], "needs_approval");
        assert_eq!(event.kind(), "policy_decided");
        assert_eq!(event.session(), Some("s1"));
        let back: Event = serde_json::from_value(value).unwrap();
        assert_eq!(back, event);
    }

    #[test]
    fn an_event_without_a_session_says_so() {
        let event = Event::ChainStarted { created_by: "test".to_owned() };
        assert_eq!(event.session(), None);
    }

    #[test]
    fn an_actor_id_is_cleaned_and_bounded() {
        let actor = Actor::new(ActorKind::Operator, &format!("a\nb{}", "x".repeat(500)));
        assert!(actor.id.len() <= 128);
        assert!(!actor.id.contains('\n'));
    }

    #[test]
    fn readers_ignore_fields_they_do_not_know() {
        let newer = r#"{"kind":"chain_started","created_by":"x","added_later":1}"#;
        let parsed: Event = serde_json::from_str(newer).unwrap();
        assert_eq!(parsed, Event::ChainStarted { created_by: "x".to_owned() });
    }
}
