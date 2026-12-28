use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value;
use sysora_telemetry::Timestamp;
use sysora_tool::{Provenance, Sensitivity};

use crate::matcher::{Match, Matcher};
use crate::rate::{RateLimit, RateSnapshot};
use crate::request::Request;
use crate::window::Window;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub enum ApprovalMode {
    #[default]
    #[serde(rename = "inherit")]
    Inherit,
    #[serde(rename = "always")]
    Always,
    #[serde(rename = "never")]
    Never,
}

impl ApprovalMode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Always => "always",
            Self::Never => "never",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub enum Unlisted {
    #[default]
    #[serde(rename = "deny")]
    Deny,
    #[serde(rename = "allow")]
    Allow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Roles {
    Any,
    Only(BTreeSet<String>),
}

impl Roles {
    pub fn contains(&self, role: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Only(names) => names.contains(role),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolPattern {
    Any,
    Exact(String),
    Namespace(String),
}

impl ToolPattern {
    pub fn matches(&self, tool: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(name) => name == tool,
            Self::Namespace(prefix) => tool.starts_with(prefix.as_str()),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Any => "any tool".to_owned(),
            Self::Exact(name) => name.clone(),
            Self::Namespace(prefix) => format!("{prefix}*"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Miss {
    Role,
    Tool,
    Expired,
    Argument(String),
    Unlisted(String),
    Provenance { argument: String, have: Provenance },
    Sensitivity,
    Window,
    Rate,
}

impl Miss {
    pub fn depth(&self) -> u8 {
        match self {
            Self::Role => 0,
            Self::Tool => 1,
            Self::Expired => 2,
            Self::Argument(_) => 3,
            Self::Unlisted(_) => 4,
            Self::Provenance { .. } => 5,
            Self::Sensitivity => 6,
            Self::Window => 7,
            Self::Rate => 8,
        }
    }

    pub fn concerns_the_call(&self) -> bool {
        self.depth() >= 2
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: String,
    pub effect: Effect,
    pub roles: Roles,
    pub tool: ToolPattern,
    pub expires: Option<Timestamp>,
    pub arguments: BTreeMap<String, Matcher>,
    pub unlisted: Unlisted,
    pub min_provenance: Provenance,
    pub max_sensitivity: Option<Sensitivity>,
    pub approval: ApprovalMode,
    pub rate: Option<RateLimit>,
    pub windows: Vec<Window>,
    pub note: Option<String>,
}

fn argument<'a>(request: &'a Request, name: &str) -> Option<&'a Value> {
    match &request.arguments {
        Value::Object(map) => map.get(name),
        _ => None,
    }
}

impl Rule {
    pub fn is_expired(&self, now: Timestamp) -> bool {
        self.expires.is_some_and(|end| now >= end)
    }

    pub fn in_window(&self, at: Timestamp) -> bool {
        self.windows.is_empty() || self.windows.iter().any(|window| window.contains(at))
    }

    pub fn check_allow(&self, request: &Request, rates: &RateSnapshot) -> Result<(), Miss> {
        if !self.roles.contains(&request.role) {
            return Err(Miss::Role);
        }
        if !self.tool.matches(&request.tool) {
            return Err(Miss::Tool);
        }
        if self.is_expired(request.at) {
            return Err(Miss::Expired);
        }
        let Some(names) = request.argument_names() else {
            return Err(Miss::Argument(String::new()));
        };
        for (name, matcher) in &self.arguments {
            let verdicts = matcher.evaluate(argument(request, name), &request.canonical);
            if verdicts.every != Match::Yes {
                return Err(Miss::Argument(name.clone()));
            }
        }
        if self.unlisted == Unlisted::Deny
            && let Some(name) = names.iter().find(|name| !self.arguments.contains_key(**name))
        {
            return Err(Miss::Unlisted((*name).to_owned()));
        }
        for name in &names {
            if self.arguments.contains_key(*name) {
                continue;
            }
            let have = request.provenance_of(name);
            if have < self.min_provenance {
                return Err(Miss::Provenance { argument: (*name).to_owned(), have });
            }
        }
        if let Some(limit) = self.max_sensitivity
            && request.output_sensitivity > limit
        {
            return Err(Miss::Sensitivity);
        }
        if !self.in_window(request.at) {
            return Err(Miss::Window);
        }
        if let Some(limit) = &self.rate
            && rates.count(&self.id) >= limit.calls()
        {
            return Err(Miss::Rate);
        }
        Ok(())
    }

    pub fn applies_as_deny(&self, request: &Request) -> bool {
        if !self.roles.contains(&request.role)
            || !self.tool.matches(&request.tool)
            || self.is_expired(request.at)
            || !self.in_window(request.at)
        {
            return false;
        }
        self.arguments.iter().all(|(name, matcher)| {
            matcher.evaluate(argument(request, name), &request.canonical).some != Match::No
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Duration;

    use serde_json::json;
    use sysora_tool::{Grant, Provenance, RiskClass, Sensitivity};

    use super::{ApprovalMode, Effect, Miss, Roles, Rule, ToolPattern, Unlisted};
    use crate::calendar::{Weekday, parse_utc};
    use crate::matcher::Matcher;
    use crate::rate::{RateLimit, RateSnapshot};
    use crate::request::Request;
    use crate::resolve::ResolvedPath;
    use crate::window::Window;

    fn rule(effect: Effect) -> Rule {
        Rule {
            id: "r1".to_owned(),
            effect,
            roles: Roles::Only(BTreeSet::from(["diagnoser".to_owned()])),
            tool: ToolPattern::Exact("evidence.series".to_owned()),
            expires: None,
            arguments: BTreeMap::new(),
            unlisted: Unlisted::Deny,
            min_provenance: Provenance::ModelGenerated,
            max_sensitivity: None,
            approval: ApprovalMode::Inherit,
            rate: None,
            windows: Vec::new(),
            note: None,
        }
    }

    fn request(arguments: serde_json::Value) -> Request {
        Request {
            role: "diagnoser".to_owned(),
            tool: "evidence.series".to_owned(),
            risk: RiskClass::Read,
            reversible: false,
            output_sensitivity: Sensitivity::Aggregate,
            arguments,
            argument_provenance: BTreeMap::new(),
            default_provenance: Provenance::ModelGenerated,
            requirements: Vec::new(),
            grant: Grant::new("g", "h", Vec::new(), RiskClass::Read).unwrap(),
            at: parse_utc("2026-12-18T10:30:00Z").unwrap(),
            approved: false,
            canonical: BTreeMap::new(),
        }
    }

    fn series_matcher() -> Matcher {
        Matcher::one_of(&["mem.used".to_owned(), "cpu.usage".to_owned()]).unwrap()
    }

    #[test]
    fn identity_checks_come_first_and_do_not_concern_the_call() {
        let mut rule = rule(Effect::Allow);
        let mut other_role = request(json!({}));
        other_role.role = "operator".to_owned();
        assert_eq!(rule.check_allow(&other_role, &RateSnapshot::new()), Err(Miss::Role));
        let mut other_tool = request(json!({}));
        other_tool.tool = "status.read".to_owned();
        assert_eq!(rule.check_allow(&other_tool, &RateSnapshot::new()), Err(Miss::Tool));
        assert!(!Miss::Role.concerns_the_call());
        assert!(!Miss::Tool.concerns_the_call());
        assert!(Miss::Expired.concerns_the_call());
        rule.tool = ToolPattern::Namespace("evidence.".to_owned());
        assert_eq!(rule.check_allow(&request(json!({})), &RateSnapshot::new()), Ok(()));
    }

    #[test]
    fn a_rule_expires_at_its_instant() {
        let mut rule = rule(Effect::Allow);
        rule.expires = Some(parse_utc("2026-12-18T10:30:00Z").unwrap());
        assert_eq!(rule.check_allow(&request(json!({})), &RateSnapshot::new()), Err(Miss::Expired));
        rule.expires = Some(parse_utc("2026-12-18T10:30:01Z").unwrap());
        assert_eq!(rule.check_allow(&request(json!({})), &RateSnapshot::new()), Ok(()));
    }

    #[test]
    fn listed_arguments_must_match_and_unlisted_ones_are_refused_by_default() {
        let mut rule = rule(Effect::Allow);
        rule.arguments.insert("series".to_owned(), series_matcher());
        let rates = RateSnapshot::new();
        assert_eq!(rule.check_allow(&request(json!({ "series": "mem.used" })), &rates), Ok(()));
        assert_eq!(
            rule.check_allow(&request(json!({ "series": "disk" })), &rates),
            Err(Miss::Argument("series".to_owned()))
        );
        assert_eq!(
            rule.check_allow(&request(json!({})), &rates),
            Err(Miss::Argument("series".to_owned()))
        );
        assert_eq!(
            rule.check_allow(&request(json!({ "series": "mem.used", "extra": 1 })), &rates),
            Err(Miss::Unlisted("extra".to_owned()))
        );
        rule.unlisted = Unlisted::Allow;
        assert_eq!(
            rule.check_allow(&request(json!({ "series": "mem.used", "extra": 1 })), &rates),
            Ok(())
        );
    }

    #[test]
    fn arguments_that_are_not_an_object_never_match_an_allow_rule() {
        let rule = rule(Effect::Allow);
        assert_eq!(
            rule.check_allow(&request(json!([1])), &RateSnapshot::new()),
            Err(Miss::Argument(String::new()))
        );
    }

    #[test]
    fn weak_provenance_is_refused_except_where_a_matcher_validates_the_value() {
        let mut rule = rule(Effect::Allow);
        rule.unlisted = Unlisted::Allow;
        rule.arguments.insert("series".to_owned(), series_matcher());
        let rates = RateSnapshot::new();
        let mut call = request(json!({ "series": "mem.used", "note": "x" }));
        call.argument_provenance.insert("series".to_owned(), Provenance::Untrusted);
        assert_eq!(rule.check_allow(&call, &rates), Ok(()));
        call.argument_provenance.insert("note".to_owned(), Provenance::Untrusted);
        assert_eq!(
            rule.check_allow(&call, &rates),
            Err(Miss::Provenance { argument: "note".to_owned(), have: Provenance::Untrusted })
        );
        rule.min_provenance = Provenance::Untrusted;
        assert_eq!(rule.check_allow(&call, &rates), Ok(()));
        rule.min_provenance = Provenance::Operator;
        call.argument_provenance.insert("note".to_owned(), Provenance::ModelGenerated);
        assert!(matches!(rule.check_allow(&call, &rates), Err(Miss::Provenance { .. })));
    }

    #[test]
    fn the_data_class_window_and_rate_limit_are_conditions_of_the_rule() {
        let mut rule = rule(Effect::Allow);
        rule.max_sensitivity = Some(Sensitivity::Aggregate);
        rule.windows = vec![Window::new(&[Weekday::Friday], "10:00", "11:00").unwrap()];
        rule.rate = Some(RateLimit::new(2, Duration::from_secs(60)).unwrap());
        let call = request(json!({}));
        assert_eq!(rule.check_allow(&call, &RateSnapshot::new()), Ok(()));
        assert_eq!(rule.check_allow(&call, &RateSnapshot::new().with("r1", 1)), Ok(()));
        assert_eq!(rule.check_allow(&call, &RateSnapshot::new().with("r1", 2)), Err(Miss::Rate));
        assert_eq!(rule.check_allow(&call, &RateSnapshot::new().with("other", 9)), Ok(()));
        let mut late = request(json!({}));
        late.at = parse_utc("2026-12-18T11:00:00Z").unwrap();
        assert_eq!(rule.check_allow(&late, &RateSnapshot::new()), Err(Miss::Window));
        let mut classified = request(json!({}));
        classified.output_sensitivity = Sensitivity::Identifying;
        assert_eq!(rule.check_allow(&classified, &RateSnapshot::new()), Err(Miss::Sensitivity));
    }

    #[test]
    fn misses_are_ordered_by_how_far_the_call_got() {
        let ordered = [
            Miss::Role,
            Miss::Tool,
            Miss::Expired,
            Miss::Argument(String::new()),
            Miss::Unlisted(String::new()),
            Miss::Provenance { argument: String::new(), have: Provenance::Untrusted },
            Miss::Sensitivity,
            Miss::Window,
            Miss::Rate,
        ];
        for pair in ordered.windows(2) {
            assert!(pair[0].depth() < pair[1].depth());
        }
    }

    #[test]
    fn a_deny_rule_applies_unless_an_argument_clearly_differs() {
        let mut rule = rule(Effect::Deny);
        rule.arguments.insert("series".to_owned(), series_matcher());
        assert!(rule.applies_as_deny(&request(json!({ "series": "mem.used" }))));
        assert!(!rule.applies_as_deny(&request(json!({ "series": "disk" }))));
        assert!(!rule.applies_as_deny(&request(json!({}))));
        assert!(rule.applies_as_deny(&request(json!({ "series": 5 }))));
        assert!(rule.applies_as_deny(&request(json!({ "series": ["disk", "mem.used"] }))));
        assert!(!rule.applies_as_deny(&request(json!({ "series": ["disk"] }))));
    }

    #[test]
    fn a_deny_rule_on_a_path_applies_when_the_path_cannot_be_resolved() {
        let mut rule = rule(Effect::Deny);
        rule.arguments
            .insert("path".to_owned(), Matcher::path_prefix(vec!["/etc".to_owned()]).unwrap());
        let mut unresolved = request(json!({ "path": "/x/../etc/passwd" }));
        assert!(rule.applies_as_deny(&unresolved));
        unresolved.canonical.insert(
            "/x/../etc/passwd".to_owned(),
            ResolvedPath::Canonical("/etc/passwd".to_owned()),
        );
        assert!(rule.applies_as_deny(&unresolved));
        let mut outside = request(json!({ "path": "/var/log/a" }));
        outside
            .canonical
            .insert("/var/log/a".to_owned(), ResolvedPath::Canonical("/var/log/a".to_owned()));
        assert!(!rule.applies_as_deny(&outside));
    }

    #[test]
    fn a_deny_rule_stops_applying_when_it_expires_or_outside_its_window() {
        let mut rule = rule(Effect::Deny);
        assert!(rule.applies_as_deny(&request(json!({}))));
        rule.expires = Some(parse_utc("2026-12-18T10:00:00Z").unwrap());
        assert!(!rule.applies_as_deny(&request(json!({}))));
        rule.expires = None;
        rule.windows = vec![Window::new(&[], "11:00", "12:00").unwrap()];
        assert!(!rule.applies_as_deny(&request(json!({}))));
        rule.windows = vec![Window::new(&[], "10:00", "11:00").unwrap()];
        assert!(rule.applies_as_deny(&request(json!({}))));
    }

    #[test]
    fn deny_rules_may_cover_every_role_and_every_tool() {
        let mut rule = rule(Effect::Deny);
        rule.roles = Roles::Any;
        rule.tool = ToolPattern::Any;
        let mut call = request(json!({}));
        call.role = "anyone".to_owned();
        call.tool = "whatever.tool".to_owned();
        assert!(rule.applies_as_deny(&call));
    }

    #[test]
    fn namespaces_match_by_prefix_with_the_dot() {
        let pattern = ToolPattern::Namespace("evidence.".to_owned());
        assert!(pattern.matches("evidence.series"));
        assert!(!pattern.matches("evidence"));
        assert!(!pattern.matches("evidences.series"));
        assert_eq!(pattern.describe(), "evidence.*");
        assert_eq!(ToolPattern::Any.describe(), "any tool");
    }
}
