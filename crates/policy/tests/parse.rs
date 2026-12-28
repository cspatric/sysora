#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use sysora_audit::Digest;
use sysora_policy::{
    Autonomy, Effect, MAX_POLICY_BYTES, MAX_ROLES, MAX_RULES, Policy, PolicyError, Problem, Roles,
    ToolPattern, Unlisted, WarningKind, parse_utc,
};
use sysora_tool::{Provenance, RiskClass, Sensitivity};

use common::{SAMPLE, now, parse, sample, try_parse};

const HEAD: &str = "version = 1\n[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\n";
const AUTONOMOUS: &str =
    "version = 1\n[roles.a]\nceiling = \"write-host\"\nautonomy = \"autonomous-within-policy\"\n";

fn allow(extra: &str) -> String {
    format!(
        "{HEAD}[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"evidence.series\"\nexpires = 2027-06-30T00:00:00Z\n{extra}"
    )
}

fn repeated(count: usize, make: impl Fn(usize) -> String) -> String {
    (0..count).map(make).collect()
}

fn problem(text: &str) -> Problem {
    match try_parse(text) {
        Err(PolicyError::Invalid { problem, .. }) => problem,
        other => panic!("expected an invalid policy, got {other:?}"),
    }
}

fn syntax_error(text: &str) -> String {
    match try_parse(text) {
        Err(PolicyError::Syntax(message)) => message,
        other => panic!("expected a syntax error, got {other:?}"),
    }
}

#[test]
fn the_sample_policy_parses_into_what_it_says() {
    let policy = sample();
    assert_eq!(policy.roles().count(), 5);
    assert_eq!(policy.deny_rules().count(), 2);
    assert_eq!(policy.allow_rules().count(), 7);
    assert_eq!(policy.rules().len(), 9);
    assert!(!policy.is_deny_all());
    assert_eq!(policy.hash(), Some(Digest::of(SAMPLE.as_bytes())));
    let operator = policy.role("operator").unwrap();
    assert_eq!(operator.ceiling, RiskClass::WriteHost);
    assert_eq!(operator.autonomy, Autonomy::Approve);
    assert_eq!(operator.max_sensitivity, Sensitivity::Restricted);
    assert_eq!(policy.role("dormant").unwrap().max_sensitivity, Sensitivity::Aggregate);
    assert!(policy.role("nobody").is_none());
}

#[test]
fn rules_keep_their_effect_order_and_defaults() {
    let policy = sample();
    let ids: Vec<&str> = policy.rules().iter().map(|rule| rule.id.as_str()).collect();
    assert_eq!(&ids[..2], ["no-system-secrets", "no-terminate-at-noon"]);
    assert_eq!(ids[2], "read-series");
    let series = policy.rule("read-series").unwrap();
    assert_eq!(series.effect, Effect::Allow);
    assert_eq!(series.unlisted, Unlisted::Deny);
    assert_eq!(series.min_provenance, Provenance::ModelGenerated);
    assert_eq!(series.rate.unwrap().calls(), 5);
    assert_eq!(series.expires, Some(parse_utc("2027-06-30T00:00:00Z").unwrap()));
    let incidents = policy.rule("read-incidents").unwrap();
    assert_eq!(incidents.tool, ToolPattern::Namespace("incidents.".to_owned()));
    assert_eq!(incidents.unlisted, Unlisted::Allow);
    let secrets = policy.rule("no-system-secrets").unwrap();
    assert_eq!(secrets.roles, Roles::Any);
    assert_eq!(secrets.tool, ToolPattern::Any);
    assert_eq!(secrets.expires, None);
}

#[test]
fn the_path_arguments_named_by_matchers_are_known_to_the_policy() {
    let policy = sample();
    let names: Vec<&str> = policy.path_arguments().iter().map(String::as_str).collect();
    assert_eq!(names, ["cgroup", "path"]);
}

#[test]
fn an_empty_or_unversioned_file_is_not_a_policy() {
    assert!(matches!(try_parse(""), Err(PolicyError::Syntax(_))));
    assert!(matches!(
        try_parse("[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\n"),
        Err(PolicyError::Syntax(_))
    ));
    assert_eq!(problem("version = 2\n"), Problem::Version(2));
    assert_eq!(problem("version = 0\n"), Problem::Version(0));
    assert_eq!(problem("version = -1\n"), Problem::Version(-1));
}

#[test]
fn a_policy_with_only_a_version_is_valid_and_allows_nothing() {
    let policy = parse("version = 1\n");
    assert_eq!(policy.rules().len(), 0);
    assert_eq!(policy.roles().count(), 0);
    assert!(!policy.is_deny_all());
}

#[test]
fn unknown_keys_are_refused_everywhere() {
    let cases = [
        "version = 1\nowner = \"me\"\n".to_owned(),
        format!("{HEAD}extra = 1\n"),
        "version = 1\n[roles.a]\nceiling = \"read\"\nautonomy = \"observe\"\nsudo = true\n"
            .to_owned(),
        allow("sudo = true\n"),
        allow("arguments.series = { one_of = [\"a\"], regex = \".*\" }\n"),
        format!(
            "{HEAD}[[deny]]\nid = \"d\"\ntool = \"x.y\"\nrate = {{ calls = 1, per = \"1m\" }}\n"
        ),
        format!("{HEAD}[[deny]]\nid = \"d\"\ntool = \"x.y\"\napproval = \"never\"\n"),
        allow("rate = { calls = 1, per = \"1m\", burst = 3 }\n"),
        allow("windows = [{ from = \"01:00\", to = \"02:00\", tz = \"UTC\" }]\n"),
    ];
    for text in cases {
        assert!(matches!(try_parse(&text), Err(PolicyError::Syntax(_))), "{text}");
    }
}

#[test]
fn an_allow_rule_without_an_expiry_is_refused() {
    let text =
        format!("{HEAD}[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"evidence.series\"\n");
    let message = syntax_error(&text);
    assert!(message.contains("expires"), "{message}");
}

#[test]
fn the_expiry_must_be_a_full_datetime_with_an_offset() {
    let quoted = format!(
        "{HEAD}[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"evidence.series\"\nexpires = \"2027-06-30T00:00:00Z\"\n"
    );
    assert!(matches!(try_parse(&quoted), Err(PolicyError::Syntax(_))));
    for value in ["2027-06-30", "2027-06-30T00:00:00", "12:00:00"] {
        let text = format!(
            "{HEAD}[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"evidence.series\"\nexpires = {value}\n"
        );
        assert!(matches!(problem(&text), Problem::Expiry(_)), "{value}");
    }
    let offset = format!(
        "{HEAD}[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"evidence.series\"\nexpires = 2027-06-30T03:00:00+03:00\n"
    );
    let policy = parse(&offset);
    assert_eq!(policy.rule("r").unwrap().expires, Some(parse_utc("2027-06-30T00:00:00Z").unwrap()));
}

#[test]
fn an_impossible_expiry_is_refused() {
    let text = format!(
        "{HEAD}[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"evidence.series\"\nexpires = 2027-02-30T00:00:00Z\n"
    );
    assert!(try_parse(&text).is_err());
}

#[test]
fn expired_and_far_off_grants_are_warned_about_but_loaded() {
    let past = allow("").replace("2027-06-30", "2026-01-01");
    let policy = parse(&past);
    assert_eq!(policy.warnings().len(), 1);
    assert_eq!(policy.warnings()[0].kind, WarningKind::AlreadyExpired);
    assert!(policy.warnings()[0].to_string().contains("expired"));
    let far = allow("").replace("2027-06-30", "2031-01-01");
    let policy = parse(&far);
    assert_eq!(policy.warnings()[0].kind, WarningKind::ExpiresInOverAYear);
    assert_eq!(parse(&allow("")).warnings(), []);
}

#[test]
fn ids_are_unique_across_allow_and_deny() {
    let text = format!("{}[[deny]]\nid = \"r\"\ntool = \"x.y\"\n", allow(""));
    assert_eq!(problem(&text), Problem::DuplicateId("r".to_owned()));
    let twice = format!(
        "{}[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"x.y\"\nexpires = 2027-06-30T00:00:00Z\n",
        allow("")
    );
    assert_eq!(problem(&twice), Problem::DuplicateId("r".to_owned()));
}

#[test]
fn names_are_restricted_and_bounded() {
    for id in ["", "has space", "-leading", "with/slash", &"x".repeat(65)] {
        let text = allow("").replace("id = \"r\"", &format!("id = \"{id}\""));
        assert!(matches!(problem(&text), Problem::Name(_)), "{id:?}");
    }
    let role = "version = 1\n[roles.\"bad role\"]\nceiling = \"read\"\nautonomy = \"observe\"\n";
    assert!(matches!(problem(role), Problem::Name(_)));
}

#[test]
fn roles_have_to_be_defined_and_listed_once() {
    assert_eq!(
        problem(&allow("").replace("[\"a\"]", "[\"ghost\"]")),
        Problem::UnknownRole("ghost".to_owned())
    );
    assert_eq!(problem(&allow("").replace("[\"a\"]", "[]")), Problem::RoleList);
    assert_eq!(problem(&allow("").replace("[\"a\"]", "[\"a\", \"a\"]")), Problem::RoleList);
    let deny = format!("{HEAD}[[deny]]\nid = \"d\"\nroles = [\"ghost\"]\ntool = \"x.y\"\n");
    assert_eq!(problem(&deny), Problem::UnknownRole("ghost".to_owned()));
}

#[test]
fn tool_patterns_are_names_or_namespaces_never_free_patterns() {
    for tool in [
        "Evidence.series",
        "evidence..series",
        "evidence.",
        ".series",
        "ev idence",
        "evidence.se*",
        "*.series",
        "evidence.**",
        "e*",
    ] {
        let text = allow("").replace("evidence.series", tool);
        assert!(matches!(problem(&text), Problem::Tool(_)), "{tool:?}");
    }
    assert_eq!(problem(&allow("").replace("evidence.series", "*")), Problem::BroadAllow);
    assert!(try_parse(&allow("").replace("evidence.series", "evidence.*")).is_ok());
    let deny = format!("{HEAD}[[deny]]\nid = \"d\"\ntool = \"*\"\n");
    assert_eq!(parse(&deny).rule("d").unwrap().tool, ToolPattern::Any);
}

#[test]
fn exactly_one_matcher_family_is_needed_per_argument() {
    for matcher in [
        "{}",
        "{ one_of = [\"a\"], equals = \"a\" }",
        "{ equals = \"a\", min = 1 }",
        "{ path_prefix = [\"/a\"], max = 5 }",
    ] {
        let text = allow(&format!("arguments.series = {matcher}\n"));
        assert!(
            matches!(
                problem(&text),
                Problem::Matcher { error: sysora_policy::MatcherError::Family, .. }
            ),
            "{matcher}"
        );
    }
}

#[test]
fn matcher_values_are_validated() {
    let cases = [
        ("{ one_of = [] }", "enumeration"),
        ("{ one_of = [\"a\", \"a\"] }", "enumeration"),
        ("{ equals = [1] }", "scalar"),
        ("{ equals = { a = 1 } }", "scalar"),
        ("{ min = 5, max = 4 }", "range"),
        ("{ path_prefix = [] }", "roots"),
        ("{ path_prefix = [\"relative\"] }", "roots"),
        ("{ path_prefix = [\"/a/../b\"] }", "roots"),
        ("{ path_prefix = [\"/a/\"] }", "roots"),
        ("{ path_prefix = [\"/a\", \"/a\"] }", "roots"),
    ];
    for (matcher, what) in cases {
        let text = allow(&format!("arguments.series = {matcher}\n"));
        assert!(matches!(problem(&text), Problem::Matcher { .. }), "{what}: {matcher}");
    }
    assert!(try_parse(&allow("arguments.seconds = { min = 1.5, max = 2.5 }\n")).is_ok());
    assert!(try_parse(&allow("arguments.series = { equals = 5 }\n")).is_ok());
    assert!(try_parse(&allow("arguments.series = { equals = true }\n")).is_ok());
}

#[test]
fn non_finite_numbers_are_not_a_range() {
    for value in ["inf", "-inf", "nan"] {
        let text = allow(&format!("arguments.seconds = {{ min = {value} }}\n"));
        assert!(try_parse(&text).is_err(), "{value}");
    }
}

#[test]
fn argument_names_follow_the_tool_schema_rules() {
    for name in ["Series", "9lives", "has-dash", "a b"] {
        let text = allow(&format!("arguments.\"{name}\" = {{ equals = 1 }}\n"));
        assert!(matches!(problem(&text), Problem::ArgumentName(_)), "{name}");
    }
}

#[test]
fn a_rule_names_a_bounded_number_of_arguments_roots_and_windows() {
    let many = repeated(17, |index| format!("arguments.arg{index} = {{ equals = 1 }}\n"));
    assert_eq!(problem(&allow(&many)), Problem::TooManyArguments);
    let windows =
        format!("windows = [{}]\n", ["{ from = \"01:00\", to = \"02:00\" }"; 9].join(", "));
    assert_eq!(problem(&allow(&windows)), Problem::TooManyWindows);
    let roots: Vec<String> = (0..17).map(|index| format!("\"/r{index}\"")).collect();
    let text = allow(&format!("arguments.path = {{ path_prefix = [{}] }}\n", roots.join(", ")));
    assert!(matches!(problem(&text), Problem::Matcher { .. }));
}

#[test]
fn windows_and_rates_are_validated() {
    for window in [
        "{ from = \"18:00\", to = \"08:00\" }",
        "{ from = \"8:00\", to = \"9:00\" }",
        "{ days = [\"mon\", \"mon\"], from = \"01:00\", to = \"02:00\" }",
        "{ from = \"01:00\", to = \"25:00\" }",
    ] {
        assert!(
            matches!(problem(&allow(&format!("windows = [{window}]\n"))), Problem::Window(_)),
            "{window}"
        );
    }
    let unknown_day =
        allow("windows = [{ days = [\"monday\"], from = \"01:00\", to = \"02:00\" }]\n");
    assert!(matches!(try_parse(&unknown_day), Err(PolicyError::Syntax(_))));
    for rate in [
        "{ calls = 0, per = \"1m\" }",
        "{ calls = 1001, per = \"1m\" }",
        "{ calls = 1, per = \"1ms\" }",
        "{ calls = 1, per = \"8d\" }",
        "{ calls = 1, per = \"soon\" }",
    ] {
        assert!(matches!(problem(&allow(&format!("rate = {rate}\n"))), Problem::Rate(_)), "{rate}");
    }
    assert!(try_parse(&allow("rate = { calls = 1000, per = \"7d\" }\n")).is_ok());
}

#[test]
fn skipping_approval_needs_a_window_one_exact_tool_and_autonomous_roles() {
    let base = |extra: &str, tool: &str| {
        format!(
            "{AUTONOMOUS}[roles.b]\nceiling = \"write-host\"\nautonomy = \"approve\"\n[[allow]]\nid = \"r\"\nroles = [\"a\"]\ntool = \"{tool}\"\nexpires = 2027-06-30T00:00:00Z\napproval = \"never\"\n{extra}"
        )
    };
    let window = "windows = [{ from = \"01:00\", to = \"02:00\" }]\n";
    assert!(try_parse(&base(window, "action.memory_high")).is_ok());
    assert_eq!(problem(&base("", "action.memory_high")), Problem::NeverNeedsWindow);
    assert_eq!(problem(&base(window, "action.*")), Problem::NeverNeedsExactTool);
    let mixed =
        base(window, "action.memory_high").replace("roles = [\"a\"]", "roles = [\"a\", \"b\"]");
    assert_eq!(problem(&mixed), Problem::NeverNeedsAutonomy("b".to_owned()));
}

#[test]
fn a_rule_cannot_raise_the_data_class_of_its_role() {
    let text = format!(
        "{HEAD}[roles.b]\nceiling = \"read\"\nautonomy = \"observe\"\nmax_sensitivity = \"restricted\"\n"
    );
    let rule = "[[allow]]\nid = \"r\"\nroles = [\"a\", \"b\"]\ntool = \"x.y\"\nexpires = 2027-06-30T00:00:00Z\nmax_sensitivity = \"identifying\"\n";
    let problem = problem(&format!("{text}{rule}"));
    assert_eq!(
        problem,
        Problem::DataClass {
            rule: "identifying".to_owned(),
            role: "a".to_owned(),
            limit: "aggregate".to_owned()
        }
    );
    let narrowing = rule.replace("identifying", "aggregate");
    assert!(try_parse(&format!("{text}{narrowing}")).is_ok());
}

#[test]
fn notes_are_short_and_free_of_control_characters() {
    assert_eq!(problem(&allow(&format!("note = \"{}\"\n", "x".repeat(257)))), Problem::Note);
    assert_eq!(problem(&allow("note = \"line\\nbreak\"\n")), Problem::Note);
    assert_eq!(parse(&allow("note = \"fine\"\n")).rule("r").unwrap().note.as_deref(), Some("fine"));
}

#[test]
fn the_number_of_roles_rules_and_the_size_of_the_file_are_bounded() {
    let too_many_roles = repeated(MAX_ROLES + 1, |index| {
        format!("[roles.r{index}]\nceiling = \"read\"\nautonomy = \"observe\"\n")
    });
    assert_eq!(problem(&format!("version = 1\n{too_many_roles}")), Problem::TooManyRoles);
    let deny_rule = |index: usize| format!("[[deny]]\nid = \"d{index}\"\ntool = \"x.y\"\n");
    let excess_rules = repeated(MAX_RULES + 1, deny_rule);
    assert_eq!(problem(&format!("version = 1\n{excess_rules}")), Problem::TooManyRules);
    let at_limit = repeated(MAX_RULES, deny_rule);
    assert!(try_parse(&format!("version = 1\n{at_limit}")).is_ok());
    let big = format!("version = 1\n{}", "#".repeat(usize::try_from(MAX_POLICY_BYTES).unwrap()));
    assert!(matches!(try_parse(&big), Err(PolicyError::TooLarge)));
}

#[test]
fn syntax_errors_point_at_the_problem_and_stay_short() {
    let message = syntax_error("version = 1\n[roles.a\nceiling = ");
    assert_ne!(message, "");
    assert!(message.len() <= 810);
    let long = format!("version = 1\nnote = \"{}\"\n= =", "y".repeat(5_000));
    assert!(syntax_error(&long).len() <= 810);
}

#[test]
fn a_root_is_canonicalized_and_a_missing_one_is_warned_about() {
    let resolver = sysora_policy::FixedResolver::new().mapping("/var/log/link", "/data/log");
    let text = allow("arguments.path = { path_prefix = [\"/var/log/link\", \"/gone\"] }\n");
    let policy = Policy::parse(&text, now(), &resolver).unwrap();
    let kinds: Vec<&WarningKind> = policy.warnings().iter().map(|warning| &warning.kind).collect();
    assert_eq!(kinds, [&WarningKind::RootNotFound("/gone".to_owned())]);
    let roots = match &policy.rule("r").unwrap().arguments["path"] {
        sysora_policy::Matcher::PathPrefix(roots) => roots.clone(),
        other => panic!("unexpected matcher {other:?}"),
    };
    assert_eq!(roots, ["/data/log", "/gone"]);
}

#[test]
fn parsing_is_deterministic_and_the_hash_follows_the_bytes() {
    let first = sample();
    let second = sample();
    assert_eq!(first.hash(), second.hash());
    let edited = format!("{SAMPLE}\n");
    assert_ne!(parse(&edited).hash(), first.hash());
}

#[test]
fn the_deny_all_policy_has_no_hash_roles_or_rules() {
    let policy = Policy::deny_all();
    assert!(policy.is_deny_all());
    assert_eq!(policy.hash(), None);
    assert_eq!(policy.rules().len(), 0);
    assert_eq!(policy.roles().count(), 0);
}
