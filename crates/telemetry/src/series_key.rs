use std::borrow::Cow;
use std::fmt;

use serde::Serialize;

use crate::Labels;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct SeriesKey {
    name: Cow<'static, str>,
    labels: Labels,
}

impl SeriesKey {
    pub fn new(name: impl Into<Cow<'static, str>>, labels: Labels) -> Self {
        Self { name: name.into(), labels }
    }

    pub fn bare(name: impl Into<Cow<'static, str>>) -> Self {
        Self::new(name, Labels::new())
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn labels(&self) -> &Labels {
        &self.labels
    }
}

impl fmt::Display for SeriesKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.labels.is_empty() {
            formatter.write_str(&self.name)
        } else {
            write!(formatter, "{}{{{}}}", self.name, self.labels)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SeriesKey;
    use crate::Labels;

    #[test]
    fn displays_the_bare_name_without_labels() {
        assert_eq!(SeriesKey::bare("mem.free_bytes").to_string(), "mem.free_bytes");
    }

    #[test]
    fn displays_labels_in_braces() {
        let key = SeriesKey::new("fs.avail_bytes", Labels::single("mount", "/"));
        assert_eq!(key.to_string(), r#"fs.avail_bytes{mount="/"}"#);
    }

    #[test]
    fn keys_with_different_labels_are_different() {
        let root = SeriesKey::new("fs.avail_bytes", Labels::single("mount", "/"));
        let var = SeriesKey::new("fs.avail_bytes", Labels::single("mount", "/var"));
        assert_ne!(root, var);
    }
}
