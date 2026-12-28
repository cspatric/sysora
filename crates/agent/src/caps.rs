use std::collections::BTreeMap;

use crate::metric::{CAPS_HIT_TOTAL, Labeled};
use crate::status::CapReport;

pub(crate) const STORE_SERIES: &str = "store.max_series";
pub(crate) const STORE_OWNER_QUOTA: &str = "store.owner_quota";
pub(crate) const TIER_SERIES: &str = "store.tiers.max_series";
pub(crate) const SINK_QUEUE: &str = "flow.sink_queue_records";
pub(crate) const FILESYSTEM_MOUNTS: &str = "collectors.filesystem.max_mounts";
pub(crate) const CGROUP_CGROUPS: &str = "collectors.cgroup.max_cgroups";
pub(crate) const DISK_DEVICES: &str = "collectors.disk.max_devices";
pub(crate) const NETWORK_INTERFACES: &str = "collectors.network.max_interfaces";

#[derive(Clone, Copy, Debug)]
struct Entry {
    limit: u64,
    hits: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Caps {
    entries: BTreeMap<&'static str, Entry>,
}

impl Caps {
    pub(crate) fn declare(&mut self, cap: &'static str, limit: u64) {
        self.entries.entry(cap).or_insert(Entry { limit, hits: 0 }).limit = limit;
    }

    pub(crate) fn add(&mut self, cap: &'static str, hits: u64) {
        if let Some(entry) = self.entries.get_mut(cap) {
            entry.hits = entry.hits.saturating_add(hits);
        }
    }

    pub(crate) fn raise_to(&mut self, cap: &'static str, total: u64) {
        if let Some(entry) = self.entries.get_mut(cap) {
            entry.hits = entry.hits.max(total);
        }
    }

    pub(crate) fn reports(&self) -> Vec<CapReport> {
        self.entries
            .iter()
            .map(|(cap, entry)| CapReport {
                cap: (*cap).to_owned(),
                limit: entry.limit,
                hits: entry.hits,
            })
            .collect()
    }

    pub(crate) fn labeled(&self) -> Vec<Labeled> {
        self.entries
            .iter()
            .map(|(cap, entry)| {
                Labeled::new(&CAPS_HIT_TOTAL, "cap", *cap, sysora_telemetry::lossy_f64(entry.hits))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Caps, SINK_QUEUE, STORE_SERIES};

    fn hits(caps: &Caps, cap: &str) -> Option<u64> {
        caps.reports().into_iter().find(|report| report.cap == cap).map(|report| report.hits)
    }

    #[test]
    fn a_declared_cap_starts_with_no_hits_and_counts_them() {
        let mut caps = Caps::default();
        caps.declare(STORE_SERIES, 4_096);
        assert_eq!(hits(&caps, STORE_SERIES), Some(0));
        caps.add(STORE_SERIES, 3);
        caps.add(STORE_SERIES, 2);
        assert_eq!(hits(&caps, STORE_SERIES), Some(5));
    }

    #[test]
    fn a_cap_nobody_declared_is_not_invented_by_a_hit() {
        let mut caps = Caps::default();
        caps.add(SINK_QUEUE, 9);
        caps.raise_to(SINK_QUEUE, 9);
        assert_eq!(hits(&caps, SINK_QUEUE), None);
        assert_eq!(caps.reports(), Vec::new());
    }

    #[test]
    fn a_cumulative_total_only_ever_raises_the_hit_count() {
        let mut caps = Caps::default();
        caps.declare(STORE_SERIES, 10);
        caps.raise_to(STORE_SERIES, 7);
        caps.raise_to(STORE_SERIES, 4);
        assert_eq!(hits(&caps, STORE_SERIES), Some(7));
    }

    #[test]
    fn redeclaring_a_cap_updates_its_limit_and_keeps_its_hits() {
        let mut caps = Caps::default();
        caps.declare(SINK_QUEUE, 10);
        caps.add(SINK_QUEUE, 2);
        caps.declare(SINK_QUEUE, 20);
        let report = caps.reports();
        assert_eq!((report[0].limit, report[0].hits), (20, 2));
    }

    #[test]
    fn every_declared_cap_has_a_labeled_series() {
        let mut caps = Caps::default();
        caps.declare(STORE_SERIES, 10);
        caps.declare(SINK_QUEUE, 5);
        assert_eq!(caps.labeled().len(), 2);
    }
}
