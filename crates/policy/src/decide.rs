use crate::decision::{ApprovalReason, Decision, DenyReason, Evaluation, Step, StepResult};
use crate::policy::Policy;
use crate::rate::RateSnapshot;
use crate::request::Request;
use crate::role::Role;
use crate::rule::{ApprovalMode, Effect, Miss, Rule};
use sysora_tool::RiskClass;

pub fn decide(policy: &Policy, request: &Request, rates: &RateSnapshot) -> Decision {
    evaluate(policy, request, rates).decision
}

pub fn evaluate(policy: &Policy, request: &Request, rates: &RateSnapshot) -> Evaluation {
    let mut trail = Vec::new();
    let decision = run(policy, request, rates, &mut trail);
    Evaluation { decision, trail }
}

fn refuse(reason: DenyReason) -> Decision {
    Decision::Deny { reason, rule: None }
}

fn run(
    policy: &Policy,
    request: &Request,
    rates: &RateSnapshot,
    trail: &mut Vec<Step>,
) -> Decision {
    if policy.is_deny_all() {
        return refuse(DenyReason::NoPolicy);
    }
    let Some(role) = policy.role(&request.role) else {
        return refuse(DenyReason::UnknownRole);
    };
    if let Some(reason) = structural_denial(role, request) {
        return refuse(reason);
    }
    for rule in policy.deny_rules() {
        if rule.applies_as_deny(request) {
            trail.push(Step {
                rule: rule.id.clone(),
                effect: Effect::Deny,
                result: StepResult::Applied,
            });
            return Decision::Deny {
                reason: DenyReason::DeniedByRule,
                rule: Some(rule.id.clone()),
            };
        }
    }
    let mut closest: Option<(Miss, String)> = None;
    for rule in policy.allow_rules() {
        match rule.check_allow(request, rates) {
            Ok(()) => {
                trail.push(Step {
                    rule: rule.id.clone(),
                    effect: Effect::Allow,
                    result: StepResult::Applied,
                });
                return conclude(rule, role, request);
            }
            Err(miss) => {
                trail.push(Step {
                    rule: rule.id.clone(),
                    effect: Effect::Allow,
                    result: StepResult::Missed(miss.clone()),
                });
                let nearer = miss.concerns_the_call()
                    && closest.as_ref().is_none_or(|(held, _)| miss.depth() > held.depth());
                if nearer {
                    closest = Some((miss, rule.id.clone()));
                }
            }
        }
    }
    match closest {
        Some((miss, id)) => Decision::Deny { reason: DenyReason::from_miss(miss), rule: Some(id) },
        None => refuse(DenyReason::NoAllowRule),
    }
}

fn structural_denial(role: &Role, request: &Request) -> Option<DenyReason> {
    if !role.autonomy.allows_risk(RiskClass::Read) {
        return Some(DenyReason::AutonomyOff);
    }
    if request.argument_names().is_none() {
        return Some(DenyReason::MalformedArguments);
    }
    if request.grant.is_expired(request.at) {
        return Some(DenyReason::GrantExpired);
    }
    if !request.grant.allows_risk(request.risk) {
        return Some(DenyReason::AboveGrantCeiling {
            risk: request.risk,
            ceiling: request.grant.ceiling,
        });
    }
    if let Some(missing) = request.grant.first_uncovered(&request.requirements) {
        return Some(DenyReason::NotGranted(missing.kind.clone()));
    }
    if request.risk > role.ceiling {
        return Some(DenyReason::AboveRoleCeiling { risk: request.risk, ceiling: role.ceiling });
    }
    if !role.autonomy.allows_risk(request.risk) {
        return Some(DenyReason::AutonomyTooLow { autonomy: role.autonomy, risk: request.risk });
    }
    if request.output_sensitivity > role.max_sensitivity {
        return Some(DenyReason::SensitivityAboveRole {
            output: request.output_sensitivity,
            limit: role.max_sensitivity,
        });
    }
    None
}

fn conclude(matched: &Rule, holder: &Role, request: &Request) -> Decision {
    let ask = |why: ApprovalReason| {
        if request.approved {
            Decision::Allow { rule: matched.id.clone(), approved: true }
        } else {
            Decision::NeedsApproval { rule: matched.id.clone(), why }
        }
    };
    let allow = || Decision::Allow { rule: matched.id.clone(), approved: false };
    let changes_state = request.risk.changes_state();
    match matched.approval {
        ApprovalMode::Always => ask(ApprovalReason::RuleRequires),
        ApprovalMode::Inherit if changes_state => ask(ApprovalReason::WritesNeedApproval),
        ApprovalMode::Never if !changes_state => allow(),
        ApprovalMode::Never if !holder.autonomy.may_skip_approval() => {
            ask(ApprovalReason::AutonomyRequiresIt(holder.autonomy))
        }
        ApprovalMode::Never if request.risk == RiskClass::Privileged => {
            ask(ApprovalReason::PrivilegedAlwaysAsks)
        }
        ApprovalMode::Never if !request.reversible => ask(ApprovalReason::NotReversible),
        ApprovalMode::Inherit | ApprovalMode::Never => allow(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::json;
    use sysora_audit::Digest;
    use sysora_telemetry::Timestamp;
    use sysora_tool::{Grant, Provenance, RiskClass, Sensitivity};

    use super::decide;
    use crate::autonomy::Autonomy;
    use crate::decision::{ApprovalReason, Decision};
    use crate::policy::Policy;
    use crate::rate::RateSnapshot;
    use crate::request::Request;
    use crate::role::Role;
    use crate::rule::{ApprovalMode, Effect, Roles, Rule, ToolPattern, Unlisted};

    #[test]
    fn a_never_rule_is_not_honoured_for_a_role_below_autonomous_even_if_loaded_by_hand() {
        let role = Role {
            name: "a".to_owned(),
            ceiling: RiskClass::WriteHost,
            autonomy: Autonomy::Approve,
            max_sensitivity: Sensitivity::Aggregate,
        };
        let allow_rule = Rule {
            id: "r".to_owned(),
            effect: Effect::Allow,
            roles: Roles::Only(BTreeSet::from(["a".to_owned()])),
            tool: ToolPattern::Exact("x.act".to_owned()),
            expires: None,
            arguments: BTreeMap::new(),
            unlisted: Unlisted::Allow,
            min_provenance: Provenance::ModelGenerated,
            max_sensitivity: None,
            approval: ApprovalMode::Never,
            rate: None,
            windows: Vec::new(),
            note: None,
        };
        let policy = Policy::assemble(
            Digest::of(b"x"),
            BTreeMap::from([("a".to_owned(), role)]),
            vec![allow_rule],
            Vec::new(),
        );
        let request = Request {
            role: "a".to_owned(),
            tool: "x.act".to_owned(),
            risk: RiskClass::WriteHost,
            reversible: true,
            output_sensitivity: Sensitivity::Aggregate,
            arguments: json!({}),
            argument_provenance: BTreeMap::new(),
            default_provenance: Provenance::ModelGenerated,
            requirements: Vec::new(),
            grant: Grant::new("g", "h", Vec::new(), RiskClass::Privileged).unwrap(),
            at: Timestamp::from_unix_millis(0),
            approved: false,
            canonical: BTreeMap::new(),
        };
        assert_eq!(
            decide(&policy, &request, &RateSnapshot::new()),
            Decision::NeedsApproval {
                rule: "r".to_owned(),
                why: ApprovalReason::AutonomyRequiresIt(Autonomy::Approve)
            }
        );
    }
}
