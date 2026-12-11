use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::iter;
use std::sync::Arc;

use serde::ser::{Serialize, SerializeMap, Serializer};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Label {
    key: Cow<'static, str>,
    value: Cow<'static, str>,
}

impl Label {
    pub fn new(key: impl Into<Cow<'static, str>>, value: impl Into<Cow<'static, str>>) -> Self {
        Self { key: key.into(), value: value.into() }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Labels(Arc<[Label]>);

impl Labels {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn single(key: impl Into<Cow<'static, str>>, value: impl Into<Cow<'static, str>>) -> Self {
        Self(Arc::from([Label::new(key, value)]))
    }

    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<Cow<'static, str>>,
        V: Into<Cow<'static, str>>,
    {
        let unique: BTreeMap<Cow<'static, str>, Cow<'static, str>> =
            pairs.into_iter().map(|(key, value)| (key.into(), value.into())).collect();
        let labels: Vec<Label> =
            unique.into_iter().map(|(key, value)| Label { key, value }).collect();
        Self(Arc::from(labels))
    }

    #[must_use]
    pub fn with(
        &self,
        key: impl Into<Cow<'static, str>>,
        value: impl Into<Cow<'static, str>>,
    ) -> Self {
        let existing = self.iter().map(|label| (label.key.clone(), label.value.clone()));
        Self::from_pairs(existing.chain(iter::once((key.into(), value.into()))))
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.iter().find(|label| label.key() == key).map(Label::value)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Label> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for Labels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, label) in self.iter().enumerate() {
            if index > 0 {
                formatter.write_str(",")?;
            }
            write!(formatter, "{}=\"{}\"", label.key, label.value.escape_default())?;
        }
        Ok(())
    }
}

impl Serialize for Labels {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for label in self.iter() {
            map.serialize_entry(label.key(), label.value())?;
        }
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use super::{Label, Labels};

    #[test]
    fn pairs_are_sorted_by_key() {
        let labels = Labels::from_pairs([("mount", "/"), ("fstype", "ext4")]);
        let keys: Vec<&str> = labels.iter().map(Label::key).collect();
        assert_eq!(keys, ["fstype", "mount"]);
    }

    #[test]
    fn the_last_duplicate_key_wins() {
        let labels = Labels::from_pairs([("mount", "/"), ("mount", "/var")]);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels.get("mount"), Some("/var"));
    }

    #[test]
    fn with_adds_or_replaces_without_touching_the_original() {
        let base = Labels::single("iface", "eth0");
        let extended = base.with("direction", "rx").with("iface", "eth1");
        assert_eq!(base.get("iface"), Some("eth0"));
        assert_eq!(extended.get("iface"), Some("eth1"));
        assert_eq!(extended.get("direction"), Some("rx"));
    }

    #[test]
    fn display_escapes_quotes() {
        let labels = Labels::single("path", "/a\"b");
        assert_eq!(labels.to_string(), r#"path="/a\"b""#);
    }

    #[test]
    fn equal_label_sets_hash_alike() {
        use std::collections::HashSet;
        let first = Labels::from_pairs([("a", "1"), ("b", "2")]);
        let second = Labels::from_pairs([("b", "2"), ("a", "1")]);
        let set: HashSet<Labels> = [first, second].into_iter().collect();
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn serializes_as_a_map() {
        let labels = Labels::from_pairs([("b", "2"), ("a", "1")]);
        assert_eq!(serde_json::to_string(&labels).unwrap(), r#"{"a":"1","b":"2"}"#);
    }

    #[test]
    fn empty_labels_are_empty() {
        assert!(Labels::new().is_empty());
        assert_eq!(Labels::new().to_string(), "");
    }
}
