use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Kind;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    counts: BTreeMap<Kind, u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub truncated_bytes: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Report {
    pub fn record(&mut self, kind: Kind) {
        let slot = self.counts.entry(kind).or_insert(0);
        *slot = slot.saturating_add(1);
    }

    pub fn record_truncation(&mut self, bytes: usize) {
        self.truncated_bytes =
            self.truncated_bytes.saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
    }

    pub fn count(&self, kind: Kind) -> u64 {
        self.counts.get(&kind).copied().unwrap_or(0)
    }

    pub fn total(&self) -> u64 {
        self.counts.values().fold(0, |sum, count| sum.saturating_add(*count))
    }

    pub fn is_clean(&self) -> bool {
        self.counts.is_empty() && self.truncated_bytes == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = (Kind, u64)> + '_ {
        self.counts.iter().map(|(kind, count)| (*kind, *count))
    }

    pub fn merge(&mut self, other: &Self) {
        for (kind, count) in &other.counts {
            let slot = self.counts.entry(*kind).or_insert(0);
            *slot = slot.saturating_add(*count);
        }
        self.truncated_bytes = self.truncated_bytes.saturating_add(other.truncated_bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::Report;
    use crate::Kind;

    #[test]
    fn counts_each_kind_separately() {
        let mut report = Report::default();
        report.record(Kind::Jwt);
        report.record(Kind::Jwt);
        report.record(Kind::Email);
        assert_eq!(report.count(Kind::Jwt), 2);
        assert_eq!(report.count(Kind::Email), 1);
        assert_eq!(report.count(Kind::PrivateKey), 0);
        assert_eq!(report.total(), 3);
        assert!(!report.is_clean());
    }

    #[test]
    fn a_new_report_is_clean_and_serializes_to_nothing() {
        let report = Report::default();
        assert!(report.is_clean());
        assert_eq!(serde_json::to_string(&report).unwrap(), "{}");
    }

    #[test]
    fn serialization_names_the_kinds() {
        let mut report = Report::default();
        report.record(Kind::SecretField);
        report.record_truncation(9);
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["counts"]["secret_field"], 1);
        assert_eq!(json["truncated_bytes"], 9);
        let back: Report = serde_json::from_value(json).unwrap();
        assert_eq!(back, report);
    }

    #[test]
    fn merging_adds_every_counter() {
        let mut left = Report::default();
        left.record(Kind::Bearer);
        left.record_truncation(1);
        let mut right = Report::default();
        right.record(Kind::Bearer);
        right.record(Kind::Email);
        right.record_truncation(2);
        left.merge(&right);
        assert_eq!(left.count(Kind::Bearer), 2);
        assert_eq!(left.count(Kind::Email), 1);
        assert_eq!(left.truncated_bytes, 3);
        assert_eq!(left.iter().count(), 2);
    }

    #[test]
    fn counters_saturate() {
        let mut report = Report::default();
        report.record_truncation(usize::MAX);
        report.record_truncation(usize::MAX);
        assert_eq!(report.truncated_bytes, u64::MAX);
    }
}
