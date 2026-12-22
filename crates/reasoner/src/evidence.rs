use std::collections::BTreeMap;

use sysora_cognition::{CaseFile, Fact};
use sysora_tool::EvidenceRef;

pub const MAX_TEXT_BYTES: usize = 160;

pub fn numeric(value: u64) -> f64 {
    let high = u32::try_from(value >> 32).unwrap_or(u32::MAX);
    let low = u32::try_from(value & 0xFFFF_FFFF).unwrap_or(u32::MAX);
    f64::from(high) * 4_294_967_296.0 + f64::from(low)
}

pub fn fact_name(fact: Fact) -> String {
    serde_json::to_value(fact)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn clean(text: &str, max: usize) -> String {
    text.chars()
        .map(|character| if character.is_control() { ' ' } else { character })
        .take(max)
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub reference: EvidenceRef,
    pub facts: Vec<(Fact, bool)>,
    pub numbers: BTreeMap<String, f64>,
    pub text: String,
}

impl Item {
    pub fn id(&self) -> String {
        self.reference.to_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EvidenceTable {
    items: BTreeMap<String, Item>,
}

impl EvidenceTable {
    pub fn from_case(case: &CaseFile) -> Self {
        let mut table = Self::default();
        for entry in &case.evidence {
            let name = fact_name(entry.fact);
            table.insert(Item {
                reference: EvidenceRef::new("fact", &name),
                facts: vec![(entry.fact, entry.holds)],
                numbers: BTreeMap::new(),
                text: clean(
                    &format!("{name} was {} when {} ran", entry.holds, entry.probe),
                    MAX_TEXT_BYTES,
                ),
            });
        }
        for (index, log) in case.probes.iter().enumerate() {
            let mut numbers = BTreeMap::new();
            numbers.insert("elapsed_micros".to_owned(), numeric(log.elapsed_micros));
            numbers.insert(
                "output_bytes".to_owned(),
                numeric(u64::try_from(log.output_bytes).unwrap_or(u64::MAX)),
            );
            table.insert(Item {
                reference: EvidenceRef::new("probe", &(index + 1).to_string()),
                facts: Vec::new(),
                numbers,
                text: clean(
                    &format!("probe {} ended {:?} at cost {:?}", log.probe, log.state, log.cost),
                    MAX_TEXT_BYTES,
                ),
            });
        }
        let mut numbers = BTreeMap::new();
        numbers.insert("leading_belief".to_owned(), case.leading_belief);
        numbers.insert("cpu_micros".to_owned(), numeric(case.cpu_micros));
        numbers.insert("wall_micros".to_owned(), numeric(case.wall_micros));
        numbers.insert(
            "probes".to_owned(),
            numeric(u64::try_from(case.probes.len()).unwrap_or(u64::MAX)),
        );
        table.insert(Item {
            reference: EvidenceRef::new("case", "summary"),
            facts: Vec::new(),
            numbers,
            text: clean(
                &format!(
                    "the host agents ended with {} after {} probes",
                    case.leading.as_str(),
                    case.probes.len()
                ),
                MAX_TEXT_BYTES,
            ),
        });
        if let Some(cgroup) = &case.scope.cgroup {
            table.insert(scope_item("cgroup", &format!("control group {cgroup}")));
        }
        if case.scope.process.is_some() {
            table.insert(scope_item("process", "the busiest process of the incident"));
        }
        for (index, mount) in case.scope.mounts.iter().enumerate() {
            table.insert(scope_item(&format!("mount_{}", index + 1), &format!("mount {mount}")));
        }
        table
    }

    fn insert(&mut self, item: Item) {
        self.items.insert(item.id(), item);
    }

    pub fn contains(&self, id: &str) -> bool {
        self.items.contains_key(id)
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.get(id)
    }

    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.items.keys()
    }

    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.items.values()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[must_use]
    pub fn with(mut self, items: impl IntoIterator<Item = Item>) -> Self {
        for item in items {
            self.insert(item);
        }
        self
    }
}

fn scope_item(name: &str, text: &str) -> Item {
    Item {
        reference: EvidenceRef::new("scope", name),
        facts: Vec::new(),
        numbers: BTreeMap::new(),
        text: clean(text, MAX_TEXT_BYTES),
    }
}

#[cfg(test)]
mod tests {
    use sysora_cognition::Fact;

    use super::{EvidenceTable, fact_name, numeric};
    use crate::testing::case;

    #[test]
    fn evidence_ids_are_stable_and_derive_from_the_case() {
        let first = EvidenceTable::from_case(&case());
        let second = EvidenceTable::from_case(&case());
        assert_eq!(first, second);
        let ids: Vec<&String> = first.ids().collect();
        assert_eq!(
            ids,
            [
                "case:summary",
                "fact:cgroup_memory_near_limit",
                "fact:host_memory_low",
                "probe:1",
                "scope:cgroup",
                "scope:mount_1"
            ]
        );
        assert_eq!(
            first.get("fact:host_memory_low").map(|item| item.facts.clone()),
            Some(vec![(Fact::HostMemoryLow, false)])
        );
    }

    #[test]
    fn fact_names_round_trip_through_their_vocabulary() {
        for fact in Fact::ALL {
            let parsed = serde_json::from_value::<Fact>(serde_json::Value::String(fact_name(fact)));
            assert_eq!(parsed.ok(), Some(fact));
        }
        assert!(
            serde_json::from_value::<Fact>(serde_json::Value::String("Cgroup_Memory".to_owned()))
                .is_err()
        );
    }

    #[test]
    fn numeric_conversion_is_exact_below_two_to_the_fifty_third() {
        assert!((numeric(9_007_199_254_740_991) - 9_007_199_254_740_991.0).abs() < 0.5);
        assert!(numeric(0).abs() < f64::EPSILON);
    }
}
