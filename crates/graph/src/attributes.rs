use std::mem::size_of;

use serde::{Deserialize, Serialize};

pub const MAX_ATTRIBUTES: usize = 6;
pub const MAX_VALUE_BYTES: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Attribute {
    Name,
    State,
    Path,
    Address,
    FileSystem,
    Source,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attributes(Vec<(Attribute, Box<str>)>);

impl Attributes {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn get(&self, attribute: Attribute) -> Option<&str> {
        self.0.iter().find(|(name, _)| *name == attribute).map(|(_, value)| &**value)
    }

    pub fn set(&mut self, attribute: Attribute, value: &str) -> bool {
        let value = truncate(value);
        if let Some(slot) = self.0.iter_mut().find(|(name, _)| *name == attribute) {
            if *slot.1 == *value {
                return false;
            }
            slot.1 = value.into();
            return true;
        }
        if self.0.len() >= MAX_ATTRIBUTES {
            return false;
        }
        self.0.push((attribute, value.into()));
        true
    }

    pub fn iter(&self) -> impl Iterator<Item = (Attribute, &str)> {
        self.0.iter().map(|(name, value)| (*name, &**value))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn heap_bytes(&self) -> usize {
        self.0.capacity() * size_of::<(Attribute, Box<str>)>()
            + self.0.iter().map(|(_, value)| value.len()).sum::<usize>()
    }
}

fn truncate(value: &str) -> &str {
    if value.len() <= MAX_VALUE_BYTES {
        return value;
    }
    let mut end = MAX_VALUE_BYTES;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value.get(..end).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::{Attribute, Attributes, MAX_ATTRIBUTES, MAX_VALUE_BYTES};

    #[test]
    fn values_are_set_read_and_replaced() {
        let mut attributes = Attributes::new();
        assert!(attributes.set(Attribute::Name, "worker"));
        assert_eq!(attributes.get(Attribute::Name), Some("worker"));
        assert!(!attributes.set(Attribute::Name, "worker"));
        assert!(attributes.set(Attribute::Name, "other"));
        assert_eq!(attributes.get(Attribute::Name), Some("other"));
        assert_eq!(attributes.get(Attribute::State), None);
        assert_eq!(attributes.len(), 1);
    }

    #[test]
    fn long_values_are_cut_at_a_character_boundary() {
        let mut attributes = Attributes::new();
        let long = "é".repeat(MAX_VALUE_BYTES);
        attributes.set(Attribute::Path, &long);
        let stored = attributes.get(Attribute::Path).unwrap();
        assert!(stored.len() <= MAX_VALUE_BYTES);
        assert!(stored.chars().all(|character| character == 'é'));
    }

    #[test]
    fn the_number_of_attributes_is_bounded() {
        let mut attributes = Attributes::new();
        let all = [
            Attribute::Name,
            Attribute::State,
            Attribute::Path,
            Attribute::Address,
            Attribute::FileSystem,
            Attribute::Source,
        ];
        for attribute in all {
            assert!(attributes.set(attribute, "x"));
        }
        assert_eq!(attributes.len(), MAX_ATTRIBUTES);
        assert_eq!(all.len(), MAX_ATTRIBUTES);
    }

    #[test]
    fn the_heap_estimate_grows_with_the_content() {
        let mut attributes = Attributes::new();
        let empty = attributes.heap_bytes();
        attributes.set(Attribute::Path, &"p".repeat(80));
        assert!(attributes.heap_bytes() >= empty + 80);
    }
}
