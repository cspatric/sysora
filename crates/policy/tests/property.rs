#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;

use serde_json::{Value, json};
use sysora_audit::Digest;
use sysora_policy::{
    Autonomy, Effect, Engine, Policy, RateSnapshot, Request, Roles, ToolPattern, Verdict, decide,
    evaluate,
};
use sysora_telemetry::Timestamp;
use sysora_tool::{
    Admission, Call, CancelToken, Capability, Grant, ManualClock, Narrowing, Provenance, Registry,
    RiskClass, Scope, Sensitivity,
};

use common::{Probe, Rng, SAMPLE, now, request, resolver, sample, seeds, try_parse};

const TARGETS: [&str; 4] = ["a", "b", "c", "d"];
const TOOLS: usize = 6;
const ROLES: usize = 4;
const AUTONOMIES: [Autonomy; 5] = [
    Autonomy::Off,
    Autonomy::Observe,
    Autonomy::Propose,
    Autonomy::Approve,
    Autonomy::AutonomousWithinPolicy,
];

struct RoleSpec {
    ceiling: RiskClass,
    autonomy: Autonomy,
    max: Sensitivity,
}

struct RuleSpec {
    effect: Effect,
    roles: Option<Vec<usize>>,
    tool: ToolChoice,
    targets: Option<Vec<&'static str>>,
    always_ask: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolChoice {
    One(usize),
    Namespace,
    Every,
}

struct ToolSpec {
    risk: RiskClass,
    sensitivity: Sensitivity,
    reversible: bool,
}

struct Universe {
    roles: Vec<RoleSpec>,
    tools: Vec<ToolSpec>,
    rules: Vec<RuleSpec>,
}

fn role_name(index: usize) -> String {
    format!("r{index}")
}

fn tool_name(index: usize) -> String {
    format!("probe.t{index}")
}

fn pick_risk(rng: &mut Rng) -> RiskClass {
    *rng.pick(RiskClass::ALL)
}

fn pick_sensitivity(rng: &mut Rng) -> Sensitivity {
    *rng.pick(Sensitivity::ALL)
}

fn subset(rng: &mut Rng, limit: usize) -> Vec<usize> {
    let mut chosen: Vec<usize> = (0..limit).filter(|_| rng.chance(50)).collect();
    if chosen.is_empty() {
        chosen.push(rng.below(limit));
    }
    chosen
}

fn universe(rng: &mut Rng) -> Universe {
    let holders = (0..ROLES)
        .map(|_| RoleSpec {
            ceiling: pick_risk(rng),
            autonomy: *rng.pick(&AUTONOMIES),
            max: pick_sensitivity(rng),
        })
        .collect();
    let tools = (0..TOOLS)
        .map(|_| ToolSpec {
            risk: pick_risk(rng),
            sensitivity: pick_sensitivity(rng),
            reversible: rng.chance(50),
        })
        .collect();
    let mut rules = Vec::new();
    for _ in 0..rng.below(4) {
        rules.push(RuleSpec {
            effect: Effect::Deny,
            roles: rng.chance(50).then(|| subset(rng, ROLES)),
            tool: match rng.below(3) {
                0 => ToolChoice::One(rng.below(TOOLS)),
                1 => ToolChoice::Namespace,
                _ => ToolChoice::Every,
            },
            targets: rng
                .chance(50)
                .then(|| subset(rng, TARGETS.len()).iter().map(|index| TARGETS[*index]).collect()),
            always_ask: false,
        });
    }
    for _ in 0..=rng.below(8) {
        rules.push(RuleSpec {
            effect: Effect::Allow,
            roles: Some(subset(rng, ROLES)),
            tool: if rng.chance(25) {
                ToolChoice::Namespace
            } else {
                ToolChoice::One(rng.below(TOOLS))
            },
            targets: rng
                .chance(50)
                .then(|| subset(rng, TARGETS.len()).iter().map(|index| TARGETS[*index]).collect()),
            always_ask: rng.chance(30),
        });
    }
    Universe { roles: holders, tools, rules }
}

fn policy_text(universe: &Universe) -> String {
    let mut text = String::from("version = 1\n");
    for (index, role) in universe.roles.iter().enumerate() {
        let _ = write!(
            text,
            "[roles.{}]\nceiling = \"{}\"\nautonomy = \"{}\"\nmax_sensitivity = \"{}\"\n",
            role_name(index),
            role.ceiling,
            role.autonomy,
            role.max
        );
    }
    let mut denies = String::new();
    let mut allows = String::new();
    for (index, rule) in universe.rules.iter().enumerate() {
        let tool = match rule.tool {
            ToolChoice::One(tool) => tool_name(tool),
            ToolChoice::Namespace => "probe.*".to_owned(),
            ToolChoice::Every => "*".to_owned(),
        };
        let roles = rule.roles.as_ref().map(|list| {
            let names: Vec<String> =
                list.iter().map(|role| format!("\"{}\"", role_name(*role))).collect();
            format!("roles = [{}]\n", names.join(", "))
        });
        let targets = rule.targets.as_ref().map(|list| {
            let values: Vec<String> = list.iter().map(|value| format!("\"{value}\"")).collect();
            format!("arguments.target = {{ one_of = [{}] }}\n", values.join(", "))
        });
        match rule.effect {
            Effect::Deny => {
                let _ = write!(denies, "[[deny]]\nid = \"d{index}\"\ntool = \"{tool}\"\n");
                denies.push_str(roles.as_deref().unwrap_or(""));
                denies.push_str(targets.as_deref().unwrap_or(""));
            }
            Effect::Allow => {
                let _ = write!(
                    allows,
                    "[[allow]]\nid = \"a{index}\"\ntool = \"{tool}\"\nexpires = 2027-06-30T00:00:00Z\nunlisted_arguments = \"allow\"\n"
                );
                allows.push_str(roles.as_deref().unwrap_or(""));
                allows.push_str(targets.as_deref().unwrap_or(""));
                if rule.always_ask {
                    allows.push_str("approval = \"always\"\n");
                }
            }
        }
    }
    text.push_str(&denies);
    text.push_str(&allows);
    text
}

fn tool_matches(choice: ToolChoice, tool: usize) -> bool {
    match choice {
        ToolChoice::One(only) => only == tool,
        ToolChoice::Namespace | ToolChoice::Every => true,
    }
}

fn rule_applies(spec: &RuleSpec, who: usize, tool: usize, target: &str) -> bool {
    spec.roles.as_ref().is_none_or(|listed| listed.contains(&who))
        && tool_matches(spec.tool, tool)
        && spec.targets.as_ref().is_none_or(|targets| targets.contains(&target))
}

struct World {
    registry: Registry,
    probes: Vec<Arc<Probe>>,
}

fn world(universe: &Universe) -> World {
    let registry = Registry::new();
    let mut probes = Vec::new();
    for (index, tool) in universe.tools.iter().enumerate() {
        let probe = Probe::new(&tool_name(index), tool.risk, tool.sensitivity, tool.reversible);
        registry.register(probe.clone(), Admission::Builtin).unwrap();
        probes.push(probe);
    }
    World { registry, probes }
}

fn random_grant(rng: &mut Rng, id: &str) -> Grant {
    let mut capabilities = Vec::new();
    for _ in 0..rng.below(3) {
        capabilities.push(match rng.below(4) {
            0 => Capability::any("probe.use"),
            1 => Capability::any("other.kind"),
            _ => {
                let chosen: Vec<&str> =
                    subset(rng, TARGETS.len()).iter().map(|index| TARGETS[*index]).collect();
                Capability::new("probe.use", Scope::names(&chosen))
            }
        });
    }
    let mut grant = Grant::new(id, "tests", capabilities, pick_risk(rng)).unwrap();
    match rng.below(4) {
        0 => grant = grant.until(Timestamp::from_unix_millis(now().as_unix_millis() - 1_000)),
        1 => grant = grant.until(Timestamp::from_unix_millis(now().as_unix_millis() + 3_600_000)),
        _ => {}
    }
    grant
}

fn grant_covers(grant: &Grant, target: &str) -> bool {
    grant.capabilities.iter().any(|held| {
        held.kind == "probe.use"
            && match &held.scope {
                Scope::Any => true,
                Scope::Names { names } => names.iter().any(|name| name == target),
                Scope::PathPrefix { .. } => false,
            }
    })
}

struct Outcome {
    ran: bool,
    verdict: Option<Verdict>,
}

fn pipeline(world: &World, engine: &Engine, call: &Call, at: Timestamp) -> Outcome {
    let before: u32 = world.probes.iter().map(|probe| probe.runs()).sum();
    let Ok(prepared) = world.registry.prepare(call, at) else {
        return Outcome { ran: false, verdict: None };
    };
    let authorization = engine.authorize(Request::from_prepared(&prepared, at));
    let verdict = authorization.evaluation.decision.verdict();
    if verdict == Verdict::Allow {
        let clock = ManualClock::new(at.as_unix_millis());
        let _ = world.registry.execute(&prepared, &CancelToken::new(), &clock);
    }
    let after: u32 = world.probes.iter().map(|probe| probe.runs()).sum();
    Outcome { ran: after > before, verdict: Some(verdict) }
}

#[test]
fn a_call_outside_its_grant_or_above_the_role_ceiling_never_runs() {
    let mut ran_at_least_once = 0;
    let mut checked = 0;
    for seed in 1..=seeds() {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let universe = universe(&mut rng);
        let text = policy_text(&universe);
        let policy =
            try_parse(&text).unwrap_or_else(|error| panic!("seed {seed}: {error}\n{text}"));
        let engine = Engine::fixed(policy, Arc::new(resolver()));
        let world = world(&universe);
        for _ in 0..25 {
            let role = rng.below(ROLES + 1);
            let tool = rng.below(TOOLS);
            let target = if rng.chance(10) { "A b" } else { *rng.pick(&TARGETS) };
            let grant = random_grant(&mut rng, "g");
            let call = Call::new(
                "c1",
                &tool_name(tool),
                json!({ "target": target, "seconds": 60 }),
                &role_name(role),
                grant.clone(),
            );
            let outcome = pipeline(&world, &engine, &call, now());
            checked += 1;
            let spec = &universe.tools[tool];
            let target_valid = TARGETS.contains(&target);
            let grant_ok = !grant.is_expired(now())
                && spec.risk <= grant.ceiling
                && target_valid
                && grant_covers(&grant, target);
            let role_spec = universe.roles.get(role);
            let role_ok = role_spec.is_some_and(|spec_role| {
                spec.risk <= spec_role.ceiling
                    && spec_role.autonomy.allows_risk(spec.risk)
                    && spec.sensitivity <= spec_role.max
            });
            let denied = universe
                .rules
                .iter()
                .any(|rule| rule.effect == Effect::Deny && rule_applies(rule, role, tool, target));
            let first_allow = universe.rules.iter().find(|rule| {
                rule.effect == Effect::Allow && rule_applies(rule, role, tool, target)
            });
            let context = format!("seed {seed} role {role} tool {tool} target {target}\n{text}");
            if !grant_ok {
                assert!(!outcome.ran, "outside the grant but ran: {context}");
                assert_eq!(outcome.verdict, None, "{context}");
                continue;
            }
            if !role_ok {
                assert!(!outcome.ran, "above the role but ran: {context}");
                assert_eq!(outcome.verdict, Some(Verdict::Deny), "{context}");
                continue;
            }
            if denied {
                assert!(!outcome.ran, "denied by a rule but ran: {context}");
                assert_eq!(outcome.verdict, Some(Verdict::Deny), "{context}");
                continue;
            }
            let Some(chosen) = first_allow else {
                assert!(!outcome.ran, "no allow rule but ran: {context}");
                assert_eq!(outcome.verdict, Some(Verdict::Deny), "{context}");
                continue;
            };
            let asks = chosen.always_ask || spec.risk.changes_state();
            let expected = if asks { Verdict::NeedsApproval } else { Verdict::Allow };
            assert_eq!(outcome.verdict, Some(expected), "{context}");
            assert_eq!(outcome.ran, !asks, "{context}");
            if outcome.ran {
                ran_at_least_once += 1;
            }
        }
    }
    assert!(checked > 0);
    assert!(ran_at_least_once > 0, "the generator never produced a call that runs");
}

fn permitted(world: &World, engine: &Engine, call: &Call) -> bool {
    let Ok(prepared) = world.registry.prepare(call, now()) else {
        return false;
    };
    let decision = engine.authorize(Request::from_prepared(&prepared, now())).evaluation.decision;
    !decision.is_deny()
}

#[test]
fn delegation_never_widens_what_a_grant_lets_through_the_whole_pipeline() {
    let mut delegations = 0;
    for seed in 1..=seeds() {
        let mut rng = Rng(seed.wrapping_mul(0xd6e8_feb8_6659_fd93) | 1);
        let universe = universe(&mut rng);
        let policy = try_parse(&policy_text(&universe)).unwrap();
        let engine = Engine::fixed(policy, Arc::new(resolver()));
        let world = world(&universe);
        let parent = random_grant(&mut rng, "parent");
        for _ in 0..10 {
            let narrowing = Narrowing {
                capabilities: rng.chance(60).then(|| {
                    (0..rng.below(4))
                        .map(|_| {
                            if rng.chance(25) {
                                Capability::any("probe.use")
                            } else {
                                let chosen: Vec<&str> = subset(&mut rng, TARGETS.len())
                                    .iter()
                                    .map(|index| TARGETS[*index])
                                    .collect();
                                Capability::new("probe.use", Scope::names(&chosen))
                            }
                        })
                        .collect()
                }),
                ceiling: rng.chance(60).then(|| pick_risk(&mut rng)),
                expires_at: rng.chance(40).then(|| {
                    Timestamp::from_unix_millis(
                        now().as_unix_millis() + 1_000 + rng.next() % 7_200_000,
                    )
                }),
            };
            let Ok(child) = parent.delegate("child", "sub", &narrowing) else {
                continue;
            };
            delegations += 1;
            assert!(child.ceiling <= parent.ceiling);
            assert_eq!(child.depth, parent.depth + 1);
            for held in &child.capabilities {
                assert!(
                    parent.covers(held),
                    "seed {seed}: the child holds {held:?} which the parent does not cover"
                );
            }
            if let Some(parent_end) = parent.expires_at {
                assert!(child.expires_at.is_some_and(|end| end <= parent_end), "seed {seed}");
            }
            for _ in 0..10 {
                let role = rng.below(ROLES);
                let tool = rng.below(TOOLS);
                let target = *rng.pick(&TARGETS);
                let arguments = json!({ "target": target });
                let under_child = Call::new(
                    "c",
                    &tool_name(tool),
                    arguments.clone(),
                    &role_name(role),
                    child.clone(),
                );
                let under_parent =
                    Call::new("c", &tool_name(tool), arguments, &role_name(role), parent.clone());
                if permitted(&world, &engine, &under_child) {
                    assert!(
                        permitted(&world, &engine, &under_parent),
                        "seed {seed}: the child may call {tool} on {target} but its parent may not"
                    );
                }
            }
        }
    }
    assert!(delegations > 0);
}

#[test]
fn a_delegation_that_asks_for_more_is_always_refused() {
    for seed in 1..=seeds() {
        let mut rng = Rng(seed.wrapping_mul(0xa076_1d64_78bd_642f) | 1);
        let parent = random_grant(&mut rng, "parent");
        let wider_ceiling = RiskClass::ALL.iter().find(|risk| **risk > parent.ceiling).copied();
        if let Some(higher) = wider_ceiling {
            let narrowing = Narrowing { ceiling: Some(higher), ..Narrowing::default() };
            assert!(parent.delegate("c", "s", &narrowing).is_err(), "seed {seed}");
        }
        let foreign = Narrowing {
            capabilities: Some(vec![Capability::any("never.granted")]),
            ..Narrowing::default()
        };
        assert!(parent.delegate("c", "s", &foreign).is_err(), "seed {seed}");
        if let Some(end) = parent.expires_at {
            let later = Narrowing {
                expires_at: Some(Timestamp::from_unix_millis(end.as_unix_millis() + 1)),
                ..Narrowing::default()
            };
            assert!(parent.delegate("c", "s", &later).is_err(), "seed {seed}");
        }
        let mut deeper = parent.clone();
        let mut hops = 0;
        while let Ok(next) = deeper.delegate("c", "s", &Narrowing::default()) {
            deeper = next;
            hops += 1;
            assert!(hops <= 8, "delegation depth is not bounded");
        }
    }
}

fn random_value(rng: &mut Rng, depth: usize) -> Value {
    match rng.below(if depth == 0 { 6 } else { 8 }) {
        0 => Value::Null,
        1 => json!(rng.chance(50)),
        2 => json!(i64::try_from(rng.next() % 1_000_000).unwrap() - 500_000),
        3 => json!(f64::from(u32::try_from(rng.next() % 1_000).unwrap()) / 7.0),
        4 => json!(u64::MAX - rng.next() % 5),
        5 => Value::String(
            [
                "",
                "mem.used_percent",
                "a\nb",
                "/etc/shadow",
                "../../root",
                "\u{0}",
                "\u{202e}x",
                "x".repeat(300).as_str(),
            ][rng.below(8)]
            .to_owned(),
        ),
        6 => Value::Array((0..rng.below(4)).map(|_| random_value(rng, depth - 1)).collect()),
        _ => Value::Object(
            (0..rng.below(4))
                .map(|index| (format!("k{index}"), random_value(rng, depth - 1)))
                .collect(),
        ),
    }
}

#[test]
fn the_decision_is_total_deterministic_and_never_exceeds_the_role() {
    let policy = sample();
    let roles = ["diagnoser", "planner", "operator", "steward", "dormant", "ghost", ""];
    let tools =
        ["evidence.series", "files.read", "action.memory_high", "plan.x", "incidents.get", "weird"];
    let names = ["series", "seconds", "path", "bytes", "cgroup", "id", "extra"];
    for seed in 1..=seeds() * 5 {
        let mut rng = Rng(seed.wrapping_mul(0xe703_7ed1_a0b4_28db) | 1);
        let mut arguments = serde_json::Map::new();
        for _ in 0..rng.below(5) {
            arguments.insert((*rng.pick(&names)).to_owned(), random_value(&mut rng, 2));
        }
        let arguments =
            if rng.chance(5) { random_value(&mut rng, 2) } else { Value::Object(arguments) };
        let mut call = request(rng.pick(&roles), rng.pick(&tools), pick_risk(&mut rng), arguments);
        call.output_sensitivity = pick_sensitivity(&mut rng);
        call.reversible = rng.chance(50);
        call.approved = rng.chance(30);
        call.at = Timestamp::from_unix_millis(rng.next() % 4_000_000_000_000);
        for name in names {
            if rng.chance(30) {
                call.argument_provenance.insert(name.to_owned(), *rng.pick(Provenance::ALL));
            }
        }
        call.resolve_paths(policy.path_arguments(), &resolver());
        let rates = RateSnapshot::new().with("read-series", u32::try_from(rng.next() % 8).unwrap());
        let first = evaluate(&policy, &call, &rates);
        let second = evaluate(&policy, &call, &rates);
        assert_eq!(first, second, "seed {seed}");
        assert_eq!(decide(&policy, &call, &rates), first.decision);
        if !first.decision.is_deny() {
            let role = policy.role(&call.role).expect("a role that is not defined was not denied");
            assert!(call.risk <= role.ceiling, "seed {seed}: {call:?}");
            assert!(role.autonomy.allows_risk(call.risk), "seed {seed}");
            assert!(call.output_sensitivity <= role.max_sensitivity, "seed {seed}");
            let name = first.decision.rule().unwrap();
            assert!(
                policy.rule(name).is_some_and(|rule| rule.effect == Effect::Allow),
                "seed {seed}"
            );
        }
        let mut asked = call.clone();
        asked.approved = true;
        let mut unasked = call.clone();
        unasked.approved = false;
        let with = decide(&policy, &asked, &rates);
        let without = decide(&policy, &unasked, &rates);
        assert_eq!(with.is_deny(), without.is_deny(), "seed {seed}: approval changed a denial");
        if without.is_allow() {
            assert!(with.is_allow());
        }
    }
}

#[test]
fn an_empty_policy_or_one_without_allow_rules_allows_nothing() {
    let none = Policy::deny_all();
    let only_roles = common::parse(
        "version = 1\n[roles.diagnoser]\nceiling = \"privileged\"\nautonomy = \"autonomous-within-policy\"\nmax_sensitivity = \"secret\"\n",
    );
    let only_deny = common::parse(
        "version = 1\n[roles.diagnoser]\nceiling = \"privileged\"\nautonomy = \"autonomous-within-policy\"\n[[deny]]\nid = \"d\"\ntool = \"x.y\"\n",
    );
    for seed in 1..=seeds() {
        let mut rng = Rng(seed.wrapping_mul(0x8ebc_6af0_9c88_c6e3) | 1);
        let mut call = request(
            "diagnoser",
            &format!("x.t{}", rng.below(5)),
            pick_risk(&mut rng),
            json!({ "a": random_value(&mut rng, 2) }),
        );
        call.approved = rng.chance(50);
        call.output_sensitivity = pick_sensitivity(&mut rng);
        for policy in [&none, &only_roles, &only_deny] {
            assert!(decide(policy, &call, &RateSnapshot::new()).is_deny(), "seed {seed}");
        }
    }
}

fn mutate(rng: &mut Rng, text: &str) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for _ in 0..=rng.below(4) {
        if bytes.is_empty() {
            break;
        }
        let at = rng.below(bytes.len());
        match rng.below(6) {
            0 => bytes[at] = u8::try_from(rng.next() % 128).unwrap(),
            1 => {
                bytes.remove(at);
            }
            2 => bytes.insert(at, b"\"[]{}=.,\n #"[rng.below(11)]),
            3 => bytes.truncate(at),
            4 => {
                let end = (at + rng.below(60)).min(bytes.len());
                let chunk = bytes[at..end].to_vec();
                let place = rng.below(bytes.len());
                bytes.splice(place..place, chunk);
            }
            _ => bytes[at] = bytes[at].wrapping_add(1),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn a_mutated_policy_never_panics_and_what_parses_keeps_the_invariants() {
    let mut parsed = 0;
    for seed in 1..=seeds() * 5 {
        let mut rng = Rng(seed.wrapping_mul(0x589_965c_c759_6c23) | 1);
        let text = mutate(&mut rng, SAMPLE);
        let Ok(policy) = try_parse(&text) else {
            continue;
        };
        parsed += 1;
        assert_eq!(policy.hash(), Some(Digest::of(text.as_bytes())));
        let mut ids = BTreeSet::new();
        for rule in policy.rules() {
            assert!(ids.insert(rule.id.clone()), "seed {seed}: duplicate id {}", rule.id);
            if rule.effect == Effect::Allow {
                assert!(rule.expires.is_some(), "seed {seed}: an allow rule without expiry");
                assert!(matches!(rule.roles, Roles::Only(_)), "seed {seed}");
                assert!(
                    !matches!(rule.tool, ToolPattern::Any),
                    "seed {seed}: an allow rule for every tool"
                );
            }
            if rule.approval == sysora_policy::ApprovalMode::Never {
                assert!(matches!(rule.tool, ToolPattern::Exact(_)), "seed {seed}");
                assert!(!rule.windows.is_empty(), "seed {seed}");
                if let Roles::Only(names) = &rule.roles {
                    for name in names {
                        assert_eq!(
                            policy.role(name).map(|role| role.autonomy),
                            Some(Autonomy::AutonomousWithinPolicy),
                            "seed {seed}"
                        );
                    }
                }
            }
            if let Roles::Only(names) = &rule.roles {
                assert!(names.iter().all(|name| policy.role(name).is_some()), "seed {seed}");
            }
        }
    }
    assert!(parsed > 0, "no mutation survived parsing, so the invariants were never checked");
}

#[test]
fn random_bytes_and_truncations_are_refused_without_panicking() {
    for seed in 1..=seeds() * 5 {
        let mut rng = Rng(seed.wrapping_mul(0x1d8e_4e27_c47d_124f) | 1);
        let length = rng.below(400);
        let bytes: Vec<u8> = (0..length).map(|_| u8::try_from(rng.next() % 256).unwrap()).collect();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(try_parse(&text).is_err(), "seed {seed}");
        let _ = try_parse(truncated(SAMPLE, rng.below(SAMPLE.len())));
    }
}

fn truncated(text: &str, length: usize) -> &str {
    let mut end = length.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[test]
fn ranges_agree_with_exact_integer_arithmetic() {
    use std::collections::BTreeMap;
    use sysora_policy::{Match, Matcher};
    for seed in 1..=seeds() * 5 {
        let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
        let bounds = [i64::MIN, -1, 0, 1, i64::MAX, 9_007_199_254_740_993];
        let low = *rng.pick(&bounds) / i64::try_from(1 + rng.below(3)).unwrap();
        let high = low.saturating_add(i64::try_from(rng.next() % 1_000).unwrap());
        let value = if rng.chance(50) {
            low.saturating_add(i64::try_from(rng.next() % 2_000).unwrap()).saturating_sub(500)
        } else {
            *rng.pick(&bounds)
        };
        let matcher = Matcher::range(
            Some(serde_json::Number::from(low)),
            Some(serde_json::Number::from(high)),
        )
        .unwrap();
        let verdict = matcher.evaluate(Some(&json!(value)), &BTreeMap::new()).every;
        let expected =
            if i128::from(value) >= i128::from(low) && i128::from(value) <= i128::from(high) {
                Match::Yes
            } else {
                Match::No
            };
        assert_eq!(verdict, expected, "seed {seed}: {low} <= {value} <= {high}");
    }
}

#[test]
fn the_sample_has_a_known_verdict_so_the_generators_are_not_vacuous() {
    let policy = sample();
    let call = common::series("diagnoser", "mem.used_percent");
    assert_eq!(decide(&policy, &call, &RateSnapshot::new()).verdict(), Verdict::Allow);
    let outside = common::series("diagnoser", "disk.used_percent");
    assert_eq!(decide(&policy, &outside, &RateSnapshot::new()).verdict(), Verdict::Deny);
}
