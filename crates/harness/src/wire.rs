use std::collections::BTreeMap;

use crate::model::ToolSpec;

pub const MAX_WIRE_NAME_BYTES: usize = 64;

#[must_use]
pub fn wire_tool_name(name: &str) -> String {
    name.replace('.', "__")
}

#[must_use]
pub fn is_wire_safe(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_WIRE_NAME_BYTES
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WireNames {
    originals: BTreeMap<String, Option<String>>,
}

impl WireNames {
    #[must_use]
    pub fn new(tools: &[ToolSpec]) -> Self {
        let mut originals: BTreeMap<String, Option<String>> = BTreeMap::new();
        for tool in tools {
            let wire = wire_tool_name(&tool.name);
            match originals.get_mut(&wire) {
                Some(slot) if slot.as_deref() != Some(tool.name.as_str()) => *slot = None,
                Some(_) => {}
                None => {
                    originals.insert(wire, Some(tool.name.clone()));
                }
            }
        }
        Self { originals }
    }

    #[must_use]
    pub fn ambiguity(&self) -> Option<&str> {
        self.originals
            .iter()
            .find(|(_, original)| original.is_none())
            .map(|(wire, _)| wire.as_str())
    }

    #[must_use]
    pub fn decode(&self, wire: &str) -> String {
        match self.originals.get(wire) {
            Some(Some(original)) => original.clone(),
            _ => wire.to_owned(),
        }
    }

    #[must_use]
    pub fn rewrite(&self, text: &str) -> String {
        let mut pairs: Vec<(&str, &str)> = self
            .originals
            .iter()
            .filter_map(|(wire, original)| {
                original.as_deref().filter(|name| *name != wire).map(|name| (name, wire.as_str()))
            })
            .collect();
        pairs.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        let mut out = text.to_owned();
        for (name, wire) in pairs {
            out = out.replace(name, wire);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{MAX_WIRE_NAME_BYTES, WireNames, is_wire_safe, wire_tool_name};
    use crate::model::ToolSpec;

    fn spec(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.to_owned(),
            description: "A tool.".to_owned(),
            input_schema: json!({"type": "object"}),
        }
    }

    #[test]
    fn dots_become_double_underscores_and_other_names_are_unchanged() {
        assert_eq!(wire_tool_name("patch.apply"), "patch__apply");
        assert_eq!(wire_tool_name("code.read_file"), "code__read_file");
        assert_eq!(wire_tool_name("finish"), "finish");
    }

    #[test]
    fn only_names_that_every_hosted_provider_accepts_are_safe() {
        assert!(is_wire_safe("patch__apply"));
        assert!(is_wire_safe("finish"));
        assert!(is_wire_safe("a-b_c9"));
        assert!(!is_wire_safe("patch.apply"));
        assert!(!is_wire_safe(""));
        assert!(!is_wire_safe("has space"));
        assert!(!is_wire_safe("naïve"));
        assert!(is_wire_safe(&"a".repeat(MAX_WIRE_NAME_BYTES)));
        assert!(!is_wire_safe(&"a".repeat(MAX_WIRE_NAME_BYTES + 1)));
    }

    #[test]
    fn a_wire_name_decodes_to_the_registered_name_and_an_unknown_one_is_left_alone() {
        let names = WireNames::new(&[spec("code.read_file"), spec("finish")]);
        assert_eq!(names.decode("code__read_file"), "code.read_file");
        assert_eq!(names.decode("finish"), "finish");
        assert_eq!(names.decode("shell__run"), "shell__run");
        assert_eq!(names.decode("code.read_file"), "code.read_file");
        assert_eq!(names.ambiguity(), None);
    }

    #[test]
    fn instruction_text_is_rewritten_to_the_names_the_model_sees() {
        let names = WireNames::new(&[spec("probe.run"), spec("finish")]);
        let text = names.rewrite("Call probe.run first, then finish. Never call shell.run.");
        assert_eq!(text, "Call probe__run first, then finish. Never call shell.run.");
    }

    #[test]
    fn a_longer_name_is_rewritten_before_a_name_that_it_contains() {
        let names = WireNames::new(&[spec("a.b"), spec("a.b.c")]);
        assert_eq!(names.rewrite("use a.b.c or a.b"), "use a__b__c or a__b");
    }

    #[test]
    fn two_tools_that_share_a_wire_name_are_reported_and_never_decoded() {
        let names = WireNames::new(&[spec("a.b"), spec("a__b"), spec("finish")]);
        assert_eq!(names.ambiguity(), Some("a__b"));
        assert_eq!(names.decode("a__b"), "a__b");
        let twice = WireNames::new(&[spec("a.b"), spec("a.b")]);
        assert_eq!(twice.ambiguity(), None);
        assert_eq!(twice.decode("a__b"), "a.b");
    }
}
