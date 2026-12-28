use std::collections::BTreeMap;

use serde_json::Value;

use crate::grant::Grant;
use crate::risk::Provenance;

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    pub role: String,
    pub grant: Grant,
    pub provenance: Provenance,
    pub overrides: BTreeMap<String, Provenance>,
}

impl Call {
    pub fn new(id: &str, tool: &str, arguments: Value, role: &str, grant: Grant) -> Self {
        Self {
            id: id.to_owned(),
            tool: tool.to_owned(),
            arguments,
            role: role.to_owned(),
            grant,
            provenance: Provenance::ModelGenerated,
            overrides: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn with_provenance(mut self, level: Provenance) -> Self {
        self.provenance = level;
        self
    }

    #[must_use]
    pub fn with_argument_provenance(mut self, name: &str, level: Provenance) -> Self {
        self.overrides.insert(name.to_owned(), level);
        self
    }

    pub fn provenance_of(&self, name: &str) -> Provenance {
        self.overrides.get(name).copied().unwrap_or(self.provenance)
    }

    pub fn argument_names(&self) -> Vec<String> {
        match &self.arguments {
            Value::Object(map) => {
                let mut names: Vec<String> = map.keys().cloned().collect();
                names.sort();
                names
            }
            _ => Vec::new(),
        }
    }

    pub fn weakest_provenance(&self) -> Provenance {
        let names = self.argument_names();
        names.iter().map(|name| self.provenance_of(name)).min().unwrap_or(self.provenance)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Call;
    use crate::grant::Grant;
    use crate::risk::{Provenance, RiskClass};

    fn call(arguments: serde_json::Value) -> Call {
        Call::new(
            "c1",
            "evidence.series",
            arguments,
            "diagnoser",
            Grant::new("g", "h", Vec::new(), RiskClass::Read).unwrap(),
        )
    }

    #[test]
    fn arguments_default_to_model_generated_and_can_be_marked_individually() {
        let call =
            call(json!({ "a": 1, "b": 2 })).with_argument_provenance("b", Provenance::Untrusted);
        assert_eq!(call.provenance_of("a"), Provenance::ModelGenerated);
        assert_eq!(call.provenance_of("b"), Provenance::Untrusted);
        assert_eq!(call.weakest_provenance(), Provenance::Untrusted);
        assert_eq!(call.argument_names(), ["a", "b"]);
    }

    #[test]
    fn the_weakest_provenance_ignores_marks_for_arguments_that_are_absent() {
        let call = call(json!({ "a": 1 })).with_argument_provenance("zzz", Provenance::Untrusted);
        assert_eq!(call.weakest_provenance(), Provenance::ModelGenerated);
    }

    #[test]
    fn a_call_without_arguments_has_the_overall_provenance() {
        let call = call(json!({})).with_provenance(Provenance::Operator);
        assert_eq!(call.weakest_provenance(), Provenance::Operator);
        assert_eq!(call.argument_names().len(), 0);
    }

    #[test]
    fn non_object_arguments_have_no_names() {
        assert_eq!(call(json!([1, 2])).argument_names().len(), 0);
    }
}
