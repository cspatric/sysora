use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sysora_telemetry::Timestamp;
use sysora_tool::{Capability, Grant, Prepared, Provenance, RiskClass, Sensitivity};

use crate::resolve::{PathResolver, ResolvedPath};

pub const MAX_PATH_ARGUMENTS: usize = 64;

#[derive(Clone, Debug)]
pub struct Request {
    pub role: String,
    pub tool: String,
    pub risk: RiskClass,
    pub reversible: bool,
    pub output_sensitivity: Sensitivity,
    pub arguments: Value,
    pub argument_provenance: BTreeMap<String, Provenance>,
    pub default_provenance: Provenance,
    pub requirements: Vec<Capability>,
    pub grant: Grant,
    pub at: Timestamp,
    pub approved: bool,
    pub canonical: BTreeMap<String, ResolvedPath>,
}

impl Request {
    pub fn from_prepared(prepared: &Prepared, at: Timestamp) -> Self {
        Self {
            role: prepared.role.clone(),
            tool: prepared.tool.clone(),
            risk: prepared.risk,
            reversible: prepared.reversible,
            output_sensitivity: prepared.output_sensitivity,
            arguments: prepared.arguments.clone(),
            argument_provenance: prepared.argument_provenance.clone(),
            default_provenance: prepared.weakest,
            requirements: prepared.requirements.clone(),
            grant: prepared.grant.clone(),
            at,
            approved: false,
            canonical: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn approved(mut self) -> Self {
        self.approved = true;
        self
    }

    pub fn provenance_of(&self, argument: &str) -> Provenance {
        self.argument_provenance.get(argument).copied().unwrap_or(self.default_provenance)
    }

    pub fn argument_names(&self) -> Option<Vec<&str>> {
        match &self.arguments {
            Value::Object(map) => Some(map.keys().map(String::as_str).collect()),
            Value::Null => Some(Vec::new()),
            _ => None,
        }
    }

    pub fn resolve_paths(&mut self, names: &BTreeSet<String>, resolver: &dyn PathResolver) {
        let Value::Object(map) = &self.arguments else {
            return;
        };
        let mut found: Vec<String> = Vec::new();
        for name in names {
            match map.get(name) {
                Some(Value::String(text)) => found.push(text.clone()),
                Some(Value::Array(items)) => {
                    found.extend(items.iter().filter_map(Value::as_str).map(str::to_owned));
                }
                _ => {}
            }
        }
        for text in found.into_iter().take(MAX_PATH_ARGUMENTS) {
            let outcome = match resolver.canonicalize(&text) {
                Some(real) => ResolvedPath::Canonical(real),
                None => ResolvedPath::Unresolvable,
            };
            self.canonical.insert(text, outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;
    use sysora_telemetry::Timestamp;
    use sysora_tool::{Grant, Provenance, RiskClass, Sensitivity};

    use super::Request;
    use crate::resolve::{FixedResolver, ResolvedPath};

    fn request(arguments: serde_json::Value) -> Request {
        Request {
            role: "diagnoser".to_owned(),
            tool: "files.read".to_owned(),
            risk: RiskClass::Read,
            reversible: false,
            output_sensitivity: Sensitivity::Aggregate,
            arguments,
            argument_provenance: std::collections::BTreeMap::new(),
            default_provenance: Provenance::ModelGenerated,
            requirements: Vec::new(),
            grant: Grant::new("g", "h", Vec::new(), RiskClass::Read).unwrap(),
            at: Timestamp::from_unix_millis(0),
            approved: false,
            canonical: std::collections::BTreeMap::new(),
        }
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn paths_named_by_the_policy_are_resolved_for_strings_and_lists() {
        let resolver = FixedResolver::new().mapping("/a", "/real/a").mapping("/b", "/real/b");
        let mut request = request(json!({ "path": "/a", "more": ["/b", "/c", 5], "other": "/z" }));
        request.resolve_paths(&names(&["path", "more", "absent"]), &resolver);
        assert_eq!(
            request.canonical.get("/a"),
            Some(&ResolvedPath::Canonical("/real/a".to_owned()))
        );
        assert_eq!(
            request.canonical.get("/b"),
            Some(&ResolvedPath::Canonical("/real/b".to_owned()))
        );
        assert_eq!(request.canonical.get("/c"), Some(&ResolvedPath::Unresolvable));
        assert!(!request.canonical.contains_key("/z"));
        assert_eq!(request.canonical.len(), 3);
    }

    #[test]
    fn resolution_is_bounded() {
        let many: Vec<String> = (0..500).map(|index| format!("/p{index}")).collect();
        let mut request = request(json!({ "paths": many }));
        request.resolve_paths(&names(&["paths"]), &FixedResolver::new());
        assert_eq!(request.canonical.len(), 64);
    }

    #[test]
    fn provenance_falls_back_to_the_weakest_of_the_call() {
        let mut request = request(json!({ "a": 1, "b": 2 }));
        request.argument_provenance.insert("b".to_owned(), Provenance::Untrusted);
        assert_eq!(request.provenance_of("b"), Provenance::Untrusted);
        assert_eq!(request.provenance_of("a"), Provenance::ModelGenerated);
    }

    #[test]
    fn arguments_that_are_not_an_object_have_no_names() {
        assert_eq!(request(json!({})).argument_names(), Some(Vec::new()));
        assert_eq!(request(serde_json::Value::Null).argument_names(), Some(Vec::new()));
        assert_eq!(request(json!([1])).argument_names(), None);
        assert_eq!(request(json!("x")).argument_names(), None);
    }

    #[test]
    fn approval_is_a_deliberate_step() {
        assert!(!request(json!({})).approved);
        assert!(request(json!({})).approved().approved);
    }
}
