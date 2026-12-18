#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use serde_json::json;
use sysora_audit::Decision as AuditDecision;
use sysora_policy::{
    ApprovalReason, Decision, DenyReason, Effect, Miss, Policy, RateSnapshot, Request, StepResult,
    Verdict, decide, evaluate,
};
use sysora_tool::{Capability, Provenance, RiskClass, Scope, Sensitivity};

use common::{FRIDAY_NOON, SATURDAY_NIGHT, at, parse, request, resolved, sample, series};

fn verdict(policy: &Policy, call: Request) -> Decision {
    decide(policy, &resolved(call, policy), &RateSnapshot::new())
}

fn deny(reason: DenyReason, rule: Option<&str>) -> Decision {
    Decision::Deny { reason, rule: rule.map(str::to_owned) }
}

fn memory(role: &str, bytes: u64) -> Request {
    let mut call = request(
        role,
        "action.memory_high",
        RiskClass::WriteHost,
        json!({ "bytes": bytes, "cgroup": "/sys/fs/cgroup/system.slice" }),
    );
    call.reversible = true;
    call
}

const SMALL: &str = "version = 1\n\
[roles.low]\nceiling = \"write-host\"\nautonomy = \"observe\"\n\
[roles.mid]\nceiling = \"write-host\"\nautonomy = \"propose\"\n\
[roles.top]\nceiling = \"privileged\"\nautonomy = \"autonomous-within-policy\"\nmax_sensitivity = \"secret\"\n\
[[allow]]\nid = \"any-low\"\nroles = [\"low\", \"mid\"]\ntool = \"x.*\"\nexpires = 2027-06-30T00:00:00Z\nunlisted_arguments = \"allow\"\n\
[[allow]]\nid = \"auto\"\nroles = [\"top\"]\ntool = \"x.act\"\nexpires = 2027-06-30T00:00:00Z\napproval = \"never\"\nwindows = [{ from = \"00:00\", to = \"24:00\" }]\nunlisted_arguments = \"allow\"\n";

#[test]
fn a_call_that_matches_an_allow_rule_is_allowed_and_names_the_rule() {
    let policy = sample();
    let decision = verdict(&policy, series("diagnoser", "mem.used_percent"));
    assert_eq!(decision, Decision::Allow { rule: "read-series".to_owned(), approved: false });
    assert_eq!(decision.verdict(), Verdict::Allow);
    assert_eq!(decision.rule(), Some("read-series"));
    assert!(decision.is_allow());
}

#[test]
fn what_no_rule_covers_is_denied_with_the_closest_reason() {
    let policy = sample();
    let wrong_series = series("diagnoser", "disk.used_percent");
    assert_eq!(
        verdict(&policy, wrong_series),
        deny(DenyReason::ArgumentNotAllowed("series".to_owned()), Some("read-series"))
    );
    let mut too_long = series("diagnoser", "mem.used_percent");
    too_long.arguments = json!({ "series": "mem.used_percent", "seconds": 3601 });
    assert_eq!(
        verdict(&policy, too_long),
        deny(DenyReason::ArgumentNotAllowed("seconds".to_owned()), Some("read-series"))
    );
    let mut missing = series("diagnoser", "mem.used_percent");
    missing.arguments = json!({ "series": "mem.used_percent" });
    assert_eq!(
        verdict(&policy, missing),
        deny(DenyReason::ArgumentNotAllowed("seconds".to_owned()), Some("read-series"))
    );
    let mut extra = series("diagnoser", "mem.used_percent");
    extra.arguments = json!({ "series": "mem.used_percent", "seconds": 60, "limit": 5 });
    assert_eq!(
        verdict(&policy, extra),
        deny(DenyReason::ArgumentNotListed("limit".to_owned()), Some("read-series"))
    );
    let other_tool = request("diagnoser", "evidence.unknown", RiskClass::Read, json!({}));
    assert_eq!(verdict(&policy, other_tool), deny(DenyReason::NoAllowRule, None));
}

#[test]
fn a_missing_or_unusable_policy_denies_everything() {
    let call = series("diagnoser", "mem.used_percent");
    assert_eq!(
        decide(&Policy::deny_all(), &call, &RateSnapshot::new()),
        deny(DenyReason::NoPolicy, None)
    );
    let empty = parse("version = 1\n");
    assert_eq!(verdict(&empty, call.clone()), deny(DenyReason::UnknownRole, None));
    let mut approved = call;
    approved.approved = true;
    assert!(verdict(&Policy::deny_all(), approved).is_deny());
}

#[test]
fn an_unknown_role_and_a_switched_off_role_are_denied() {
    let policy = sample();
    assert_eq!(
        verdict(&policy, series("stranger", "mem.used_percent")),
        deny(DenyReason::UnknownRole, None)
    );
    assert_eq!(
        verdict(&policy, series("dormant", "mem.used_percent")),
        deny(DenyReason::AutonomyOff, None)
    );
}

#[test]
fn the_role_ceiling_stops_a_tool_above_it_before_any_rule_is_read() {
    let policy = sample();
    let write = memory("planner", 1 << 30);
    assert_eq!(
        verdict(&policy, write),
        deny(
            DenyReason::AboveRoleCeiling {
                risk: RiskClass::WriteHost,
                ceiling: RiskClass::Simulate
            },
            None
        )
    );
    let simulate = request("diagnoser", "plan.memory", RiskClass::Simulate, json!({}));
    assert_eq!(
        verdict(&policy, simulate),
        deny(
            DenyReason::AboveRoleCeiling { risk: RiskClass::Simulate, ceiling: RiskClass::Read },
            None
        )
    );
}

#[test]
fn the_autonomy_level_limits_what_a_role_may_do_inside_its_ceiling() {
    let policy = parse(SMALL);
    let read = request("low", "x.read", RiskClass::Read, json!({}));
    assert!(verdict(&policy, read).is_allow());
    let simulate = request("low", "x.plan", RiskClass::Simulate, json!({}));
    assert_eq!(
        verdict(&policy, simulate),
        deny(
            DenyReason::AutonomyTooLow {
                autonomy: sysora_policy::Autonomy::Observe,
                risk: RiskClass::Simulate
            },
            None
        )
    );
    let plan = request("mid", "x.plan", RiskClass::Simulate, json!({}));
    assert!(verdict(&policy, plan).is_allow());
    let write = request("mid", "x.act", RiskClass::WriteHost, json!({}));
    assert_eq!(
        verdict(&policy, write),
        deny(
            DenyReason::AutonomyTooLow {
                autonomy: sysora_policy::Autonomy::Propose,
                risk: RiskClass::WriteHost
            },
            None
        )
    );
}

#[test]
fn a_role_at_approve_always_needs_a_human_for_a_call_that_changes_state() {
    let policy = sample();
    let decision = verdict(&policy, memory("operator", 1 << 30));
    assert_eq!(
        decision,
        Decision::NeedsApproval {
            rule: "approved-memory-high".to_owned(),
            why: ApprovalReason::WritesNeedApproval
        }
    );
    let mut approved = memory("operator", 1 << 30);
    approved.approved = true;
    assert_eq!(
        verdict(&policy, approved),
        Decision::Allow { rule: "approved-memory-high".to_owned(), approved: true }
    );
}

#[test]
fn approval_never_turns_a_denial_into_an_allow() {
    let policy = sample();
    let mut wrong = memory("operator", 1);
    wrong.approved = true;
    assert!(verdict(&policy, wrong).is_deny());
    let mut ceiling = memory("planner", 1 << 30);
    ceiling.approved = true;
    assert!(verdict(&policy, ceiling).is_deny());
    let mut unknown = series("stranger", "mem.used_percent");
    unknown.approved = true;
    assert!(verdict(&policy, unknown).is_deny());
}

#[test]
fn an_autonomous_role_skips_approval_only_inside_the_window_for_a_reversible_tool() {
    let policy = sample();
    let mut inside = memory("steward", 1 << 30);
    inside.at = at(SATURDAY_NIGHT);
    assert_eq!(
        verdict(&policy, inside.clone()),
        Decision::Allow { rule: "auto-memory-high".to_owned(), approved: false }
    );
    inside.reversible = false;
    assert_eq!(
        verdict(&policy, inside),
        Decision::NeedsApproval {
            rule: "auto-memory-high".to_owned(),
            why: ApprovalReason::NotReversible
        }
    );
}

#[test]
fn outside_the_window_the_next_rule_decides_and_needs_a_human() {
    let policy = sample();
    let outside = memory("steward", 1 << 30);
    let evaluation = evaluate(&policy, &resolved(outside, &policy), &RateSnapshot::new());
    assert_eq!(
        evaluation.decision,
        Decision::NeedsApproval {
            rule: "approved-memory-high".to_owned(),
            why: ApprovalReason::WritesNeedApproval
        }
    );
    let trail: Vec<(&str, &StepResult)> =
        evaluation.trail.iter().map(|step| (step.rule.as_str(), &step.result)).collect();
    assert_eq!(
        trail,
        [
            ("read-series", &StepResult::Missed(Miss::Tool)),
            ("read-incidents", &StepResult::Missed(Miss::Role)),
            ("read-files", &StepResult::Missed(Miss::Role)),
            ("auto-memory-high", &StepResult::Missed(Miss::Window)),
            ("approved-memory-high", &StepResult::Applied)
        ]
    );
    assert!(evaluation.trail.iter().all(|step| step.effect == Effect::Allow));
}

#[test]
fn first_match_decides_so_order_in_the_file_matters_among_allow_rules() {
    let reordered = {
        let text = common::SAMPLE;
        let auto = text.find("[[allow]]\nid = \"auto-memory-high\"").unwrap();
        let approved = text.find("[[allow]]\nid = \"approved-memory-high\"").unwrap();
        let dry = text.find("[[allow]]\nid = \"dry-run-actions\"").unwrap();
        format!(
            "{}{}{}{}",
            &text[..auto],
            &text[approved..dry],
            &text[auto..approved],
            &text[dry..]
        )
    };
    let policy = parse(&reordered);
    let mut inside = memory("steward", 1 << 30);
    inside.at = at(SATURDAY_NIGHT);
    assert_eq!(
        verdict(&policy, inside),
        Decision::NeedsApproval {
            rule: "approved-memory-high".to_owned(),
            why: ApprovalReason::WritesNeedApproval
        }
    );
}

#[test]
fn a_rule_can_require_approval_for_every_call_even_a_read() {
    let text = "version = 1\n[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\n[[allow]]\nid = \"ask\"\nroles = [\"a\"]\ntool = \"x.read\"\nexpires = 2027-06-30T00:00:00Z\napproval = \"always\"\n";
    let policy = parse(text);
    let call = request("a", "x.read", RiskClass::Read, json!({}));
    assert_eq!(
        verdict(&policy, call),
        Decision::NeedsApproval { rule: "ask".to_owned(), why: ApprovalReason::RuleRequires }
    );
}

#[test]
fn never_is_honoured_only_for_the_autonomous_role_and_never_for_privileged_tools() {
    let policy = parse(SMALL);
    let mut act = request("top", "x.act", RiskClass::WriteHost, json!({}));
    act.reversible = true;
    assert_eq!(
        verdict(&policy, act.clone()),
        Decision::Allow { rule: "auto".to_owned(), approved: false }
    );
    act.risk = RiskClass::Privileged;
    assert_eq!(
        verdict(&policy, act.clone()),
        Decision::NeedsApproval {
            rule: "auto".to_owned(),
            why: ApprovalReason::PrivilegedAlwaysAsks
        }
    );
    act.risk = RiskClass::WriteWorkspace;
    act.reversible = false;
    assert_eq!(
        verdict(&policy, act),
        Decision::NeedsApproval { rule: "auto".to_owned(), why: ApprovalReason::NotReversible }
    );
}

#[test]
fn a_read_is_not_held_up_by_a_never_rule() {
    let policy = parse(SMALL);
    let read = request("top", "x.act", RiskClass::Read, json!({}));
    assert_eq!(
        verdict(&policy, read),
        Decision::Allow { rule: "auto".to_owned(), approved: false }
    );
}

#[test]
fn a_deny_rule_beats_every_allow_rule() {
    let policy = sample();
    let mut files =
        request("diagnoser", "files.read", RiskClass::Read, json!({ "path": "/etc/shadow" }));
    files = resolved(files, &policy);
    assert_eq!(
        decide(&policy, &files, &RateSnapshot::new()),
        deny(DenyReason::DeniedByRule, Some("no-system-secrets"))
    );
    let incidents =
        request("operator", "incidents.get", RiskClass::Read, json!({ "path": "/root/notes" }));
    let mut incidents = resolved(incidents, &policy);
    incidents.canonical.insert(
        "/root/notes".to_owned(),
        sysora_policy::ResolvedPath::Canonical("/root/notes".to_owned()),
    );
    assert_eq!(
        decide(&policy, &incidents, &RateSnapshot::new()),
        deny(DenyReason::DeniedByRule, Some("no-system-secrets"))
    );
}

#[test]
fn a_path_that_cannot_be_resolved_is_treated_as_possibly_inside_a_denied_tree() {
    let policy = sample();
    let call = request(
        "diagnoser",
        "files.read",
        RiskClass::Read,
        json!({ "path": "/var/log/../../etc/shadow" }),
    );
    assert_eq!(verdict(&policy, call), deny(DenyReason::DeniedByRule, Some("no-system-secrets")));
}

#[test]
fn a_path_outside_the_allowed_roots_is_not_allowed_even_when_it_resolves() {
    let policy = sample();
    let mut outside =
        request("diagnoser", "files.read", RiskClass::Read, json!({ "path": "/var/log/link" }));
    outside = resolved(outside, &policy);
    outside.canonical.insert(
        "/var/log/link".to_owned(),
        sysora_policy::ResolvedPath::Canonical("/srv/other/file".to_owned()),
    );
    assert_eq!(
        decide(&policy, &outside, &RateSnapshot::new()),
        deny(DenyReason::ArgumentNotAllowed("path".to_owned()), Some("read-files"))
    );
    let mut inside =
        request("diagnoser", "files.read", RiskClass::Read, json!({ "path": "/var/log/syslog" }));
    inside = resolved(inside, &policy);
    inside.canonical.insert(
        "/var/log/syslog".to_owned(),
        sysora_policy::ResolvedPath::Canonical("/var/log/syslog".to_owned()),
    );
    assert!(decide(&policy, &inside, &RateSnapshot::new()).is_allow());
}

#[test]
fn a_deny_rule_with_a_window_applies_only_inside_it() {
    let policy = sample();
    let mut steward =
        request("steward", "action.terminate_process", RiskClass::WriteHost, json!({ "pid": 1 }));
    steward.at = at(FRIDAY_NOON);
    assert_eq!(
        verdict(&policy, steward.clone()),
        deny(DenyReason::DeniedByRule, Some("no-terminate-at-noon"))
    );
    steward.at = at("2026-12-18T14:00:00Z");
    assert_eq!(verdict(&policy, steward.clone()), deny(DenyReason::NoAllowRule, None));
    let mut operator =
        request("operator", "action.terminate_process", RiskClass::WriteHost, json!({ "pid": 1 }));
    operator.at = at(FRIDAY_NOON);
    assert_eq!(
        verdict(&policy, operator),
        Decision::NeedsApproval {
            rule: "terminate-with-approval".to_owned(),
            why: ApprovalReason::RuleRequires
        }
    );
}

#[test]
fn the_data_class_of_the_output_is_limited_by_the_role_and_by_the_rule() {
    let policy = sample();
    let mut restricted = series("diagnoser", "mem.used_percent");
    restricted.output_sensitivity = Sensitivity::Restricted;
    assert_eq!(
        verdict(&policy, restricted),
        deny(
            DenyReason::SensitivityAboveRole {
                output: Sensitivity::Restricted,
                limit: Sensitivity::Identifying
            },
            None
        )
    );
    let mut identifying = series("diagnoser", "mem.used_percent");
    identifying.output_sensitivity = Sensitivity::Identifying;
    assert!(verdict(&policy, identifying).is_allow());
    let narrow = "version = 1\n[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\nmax_sensitivity = \"restricted\"\n[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"x.read\"\nexpires = 2027-06-30T00:00:00Z\nmax_sensitivity = \"identifying\"\n";
    let policy = parse(narrow);
    let mut call = request("a", "x.read", RiskClass::Read, json!({}));
    call.output_sensitivity = Sensitivity::Restricted;
    assert_eq!(verdict(&policy, call), deny(DenyReason::SensitivityAboveRule, Some("r")));
}

#[test]
fn arguments_that_came_from_outside_text_are_refused_unless_a_matcher_validates_them() {
    let policy = sample();
    let mut validated = series("diagnoser", "mem.used_percent");
    validated.argument_provenance.insert("series".to_owned(), Provenance::Untrusted);
    validated.argument_provenance.insert("seconds".to_owned(), Provenance::Untrusted);
    assert!(verdict(&policy, validated).is_allow());
    let mut free = request("diagnoser", "incidents.get", RiskClass::Read, json!({ "id": "inc-1" }));
    free.argument_provenance.insert("id".to_owned(), Provenance::Untrusted);
    assert_eq!(
        verdict(&policy, free.clone()),
        deny(
            DenyReason::ProvenanceTooLow { argument: "id".to_owned(), have: Provenance::Untrusted },
            Some("read-incidents")
        )
    );
    free.argument_provenance.insert("id".to_owned(), Provenance::ModelGenerated);
    assert!(verdict(&policy, free).is_allow());
}

#[test]
fn a_rule_can_demand_operator_provenance() {
    let text = "version = 1\n[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\n[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"x.read\"\nexpires = 2027-06-30T00:00:00Z\nunlisted_arguments = \"allow\"\nmin_provenance = \"operator\"\n";
    let policy = parse(text);
    let call = request("a", "x.read", RiskClass::Read, json!({ "id": "x" }));
    assert!(matches!(
        verdict(&policy, call.clone()),
        Decision::Deny { reason: DenyReason::ProvenanceTooLow { .. }, .. }
    ));
    let mut trusted = call;
    trusted.default_provenance = Provenance::Operator;
    assert!(verdict(&policy, trusted).is_allow());
}

#[test]
fn the_rate_limit_comes_from_the_snapshot_and_denies_at_the_limit() {
    let policy = sample();
    let call = resolved(series("diagnoser", "mem.used_percent"), &policy);
    assert!(decide(&policy, &call, &RateSnapshot::new().with("read-series", 4)).is_allow());
    assert_eq!(
        decide(&policy, &call, &RateSnapshot::new().with("read-series", 5)),
        deny(DenyReason::RateLimited, Some("read-series"))
    );
    assert!(decide(&policy, &call, &RateSnapshot::new().with("other-rule", 99)).is_allow());
}

#[test]
fn a_rule_stops_granting_when_it_expires() {
    let policy = sample();
    let mut late = series("diagnoser", "mem.used_percent");
    late.at = at("2027-06-30T00:00:00Z");
    assert_eq!(verdict(&policy, late.clone()), deny(DenyReason::RuleExpired, Some("read-series")));
    late.at = at("2027-06-29T23:59:59Z");
    assert!(verdict(&policy, late).is_allow());
}

#[test]
fn the_grant_is_checked_again_inside_the_policy() {
    let policy = sample();
    let mut expired = series("diagnoser", "mem.used_percent");
    expired.grant = expired.grant.until(at("2026-12-18T10:00:00Z"));
    assert_eq!(verdict(&policy, expired), deny(DenyReason::GrantExpired, None));
    let mut low = series("diagnoser", "mem.used_percent");
    low.risk = RiskClass::Simulate;
    low.grant.ceiling = RiskClass::Read;
    assert_eq!(
        verdict(&policy, low),
        deny(
            DenyReason::AboveGrantCeiling { risk: RiskClass::Simulate, ceiling: RiskClass::Read },
            None
        )
    );
    let mut uncovered = series("diagnoser", "mem.used_percent");
    uncovered.requirements =
        vec![Capability::new("series.read", Scope::names(&["mem.used_percent"]))];
    assert_eq!(
        verdict(&policy, uncovered.clone()),
        deny(DenyReason::NotGranted("series.read".to_owned()), None)
    );
    uncovered.grant.capabilities = vec![Capability::any("series.read")];
    assert!(verdict(&policy, uncovered).is_allow());
}

#[test]
fn arguments_that_are_not_an_object_are_refused() {
    let policy = sample();
    let mut call = series("diagnoser", "mem.used_percent");
    call.arguments = json!(["mem.used_percent"]);
    assert_eq!(verdict(&policy, call), deny(DenyReason::MalformedArguments, None));
}

#[test]
fn the_rule_that_came_closest_explains_the_denial() {
    let text = "version = 1\n[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\n\
[[allow]]\nid = \"far\"\nroles = [\"a\"]\ntool = \"x.read\"\nexpires = 2027-06-30T00:00:00Z\narguments.n = { min = 5 }\n\
[[allow]]\nid = \"near\"\nroles = [\"a\"]\ntool = \"x.read\"\nexpires = 2027-06-30T00:00:00Z\nunlisted_arguments = \"allow\"\nwindows = [{ from = \"20:00\", to = \"21:00\" }]\n\
[[allow]]\nid = \"other\"\nroles = [\"a\"]\ntool = \"y.read\"\nexpires = 2027-06-30T00:00:00Z\nunlisted_arguments = \"allow\"\nwindows = [{ from = \"20:00\", to = \"21:00\" }]\n";
    let policy = parse(text);
    let call = request("a", "x.read", RiskClass::Read, json!({ "n": 1 }));
    assert_eq!(verdict(&policy, call), deny(DenyReason::OutsideWindow, Some("near")));
}

#[test]
fn the_decision_explains_itself_for_the_audit_trail() {
    let policy = sample();
    let allowed = verdict(&policy, series("diagnoser", "mem.used_percent"));
    let (kind, rule, reason) = allowed.audit();
    assert_eq!(kind, AuditDecision::Allow);
    assert_eq!(rule.as_deref(), Some("read-series"));
    assert_ne!(reason, "");
    let asked = verdict(&policy, memory("operator", 1 << 30));
    assert_eq!(asked.audit().0, AuditDecision::NeedsApproval);
    let refused = verdict(&policy, series("stranger", "x"));
    let (kind, rule, reason) = refused.audit();
    assert_eq!(kind, AuditDecision::Deny);
    assert_eq!(rule, None);
    assert_eq!(reason, "the role is not defined in the policy");
    assert!(!reason.contains("stranger"));
}

#[test]
fn denial_reasons_name_arguments_and_classes_but_never_values() {
    let policy = sample();
    let secret_value = "sk-live-123456";
    let call = request(
        "diagnoser",
        "evidence.series",
        RiskClass::Read,
        json!({ "series": secret_value, "seconds": 60 }),
    );
    let decision = verdict(&policy, call);
    assert!(!decision.reason().contains(secret_value));
    let (_, _, reason) = decision.audit();
    assert!(!reason.contains(secret_value));
    assert!(!format!("{decision:?}").contains(secret_value));
}

#[test]
fn decide_and_evaluate_agree_and_do_not_depend_on_hidden_state() {
    let policy = sample();
    let call = resolved(series("diagnoser", "mem.used_percent"), &policy);
    let rates = RateSnapshot::new();
    let first = evaluate(&policy, &call, &rates);
    let second = evaluate(&policy, &call, &rates);
    assert_eq!(first, second);
    assert_eq!(decide(&policy, &call, &rates), first.decision);
}
