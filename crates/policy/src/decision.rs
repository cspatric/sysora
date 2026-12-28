use std::fmt;

use sysora_audit::Decision as AuditDecision;
use sysora_tool::{Provenance, RiskClass, Sensitivity};

use crate::autonomy::Autonomy;
use crate::rule::{Effect, Miss};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    NeedsApproval,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalReason {
    RuleRequires,
    WritesNeedApproval,
    AutonomyRequiresIt(Autonomy),
    NotReversible,
    PrivilegedAlwaysAsks,
}

impl fmt::Display for ApprovalReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RuleRequires => formatter.write_str("the rule requires approval for every call"),
            Self::WritesNeedApproval => formatter
                .write_str("a call that changes state needs approval unless a rule says never"),
            Self::AutonomyRequiresIt(autonomy) => {
                write!(formatter, "the role is at {autonomy}, which cannot act without approval")
            }
            Self::NotReversible => {
                formatter.write_str("the tool cannot be reversed, so approval cannot be skipped")
            }
            Self::PrivilegedAlwaysAsks => {
                formatter.write_str("a privileged tool always needs approval")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DenyReason {
    NoPolicy,
    UnknownRole,
    AutonomyOff,
    AutonomyTooLow { autonomy: Autonomy, risk: RiskClass },
    MalformedArguments,
    GrantExpired,
    AboveGrantCeiling { risk: RiskClass, ceiling: RiskClass },
    NotGranted(String),
    AboveRoleCeiling { risk: RiskClass, ceiling: RiskClass },
    SensitivityAboveRole { output: Sensitivity, limit: Sensitivity },
    DeniedByRule,
    NoAllowRule,
    RuleExpired,
    ArgumentNotAllowed(String),
    ArgumentNotListed(String),
    ProvenanceTooLow { argument: String, have: Provenance },
    SensitivityAboveRule,
    OutsideWindow,
    RateLimited,
}

impl fmt::Display for DenyReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPolicy => {
                formatter.write_str("there is no valid policy, so nothing is allowed")
            }
            Self::UnknownRole => formatter.write_str("the role is not defined in the policy"),
            Self::AutonomyOff => formatter.write_str("the role is switched off"),
            Self::AutonomyTooLow { autonomy, risk } => {
                write!(formatter, "the role is at {autonomy}, which does not reach {risk} tools")
            }
            Self::MalformedArguments => formatter.write_str("the arguments are not an object"),
            Self::GrantExpired => formatter.write_str("the grant expired"),
            Self::AboveGrantCeiling { risk, ceiling } => {
                write!(formatter, "the tool is {risk} and the grant stops at {ceiling}")
            }
            Self::NotGranted(kind) => write!(formatter, "the grant does not cover `{kind}`"),
            Self::AboveRoleCeiling { risk, ceiling } => {
                write!(formatter, "the tool is {risk} and the role stops at {ceiling}")
            }
            Self::SensitivityAboveRole { output, limit } => {
                write!(formatter, "the tool returns {output} data and the role stops at {limit}")
            }
            Self::DeniedByRule => formatter.write_str("a deny rule applies"),
            Self::NoAllowRule => formatter.write_str("no allow rule covers this call"),
            Self::RuleExpired => formatter.write_str("the only rule that covers this tool expired"),
            Self::ArgumentNotAllowed(name) => {
                write!(formatter, "the argument `{name}` is outside what the closest rule allows")
            }
            Self::ArgumentNotListed(name) => {
                write!(formatter, "the argument `{name}` is not listed in the closest rule")
            }
            Self::ProvenanceTooLow { argument, have } => write!(
                formatter,
                "the argument `{argument}` comes from {have} content and the closest rule needs more"
            ),
            Self::SensitivityAboveRule => {
                formatter.write_str("the tool returns data above what the closest rule allows")
            }
            Self::OutsideWindow => {
                formatter.write_str("the call is outside the window of the closest rule")
            }
            Self::RateLimited => {
                formatter.write_str("the rate limit of the closest rule is used up")
            }
        }
    }
}

impl DenyReason {
    pub(crate) fn from_miss(miss: Miss) -> Self {
        match miss {
            Miss::Role | Miss::Tool => Self::NoAllowRule,
            Miss::Expired => Self::RuleExpired,
            Miss::Argument(name) => Self::ArgumentNotAllowed(name),
            Miss::Unlisted(name) => Self::ArgumentNotListed(name),
            Miss::Provenance { argument, have } => Self::ProvenanceTooLow { argument, have },
            Miss::Sensitivity => Self::SensitivityAboveRule,
            Miss::Window => Self::OutsideWindow,
            Miss::Rate => Self::RateLimited,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow { rule: String, approved: bool },
    NeedsApproval { rule: String, why: ApprovalReason },
    Deny { reason: DenyReason, rule: Option<String> },
}

impl Decision {
    pub fn verdict(&self) -> Verdict {
        match self {
            Self::Allow { .. } => Verdict::Allow,
            Self::NeedsApproval { .. } => Verdict::NeedsApproval,
            Self::Deny { .. } => Verdict::Deny,
        }
    }

    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }

    pub fn rule(&self) -> Option<&str> {
        match self {
            Self::Allow { rule, .. } | Self::NeedsApproval { rule, .. } => Some(rule),
            Self::Deny { rule, .. } => rule.as_deref(),
        }
    }

    pub fn reason(&self) -> String {
        match self {
            Self::Allow { approved: true, .. } => {
                "allowed after a human approved the call".to_owned()
            }
            Self::Allow { approved: false, .. } => "an allow rule covers the call".to_owned(),
            Self::NeedsApproval { why, .. } => why.to_string(),
            Self::Deny { reason, .. } => reason.to_string(),
        }
    }

    pub fn audit(&self) -> (AuditDecision, Option<String>, String) {
        let kind = match self.verdict() {
            Verdict::Allow => AuditDecision::Allow,
            Verdict::NeedsApproval => AuditDecision::NeedsApproval,
            Verdict::Deny => AuditDecision::Deny,
        };
        (kind, self.rule().map(str::to_owned), self.reason())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepResult {
    Applied,
    Missed(Miss),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub rule: String,
    pub effect: Effect,
    pub result: StepResult,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub decision: Decision,
    pub trail: Vec<Step>,
}
