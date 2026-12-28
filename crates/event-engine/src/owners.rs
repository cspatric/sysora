use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

pub const MAX_OWNERS: usize = 256;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quotas {
    default_limit: Option<usize>,
    limits: BTreeMap<String, usize>,
}

impl Quotas {
    pub fn unlimited() -> Self {
        Self::default()
    }

    pub fn per_owner(limit: usize) -> Self {
        Self { default_limit: Some(limit), limits: BTreeMap::new() }
    }

    #[must_use]
    pub fn with_owner(mut self, owner: impl Into<String>, limit: usize) -> Self {
        self.limits.insert(owner.into(), limit);
        self
    }

    pub fn limit_for(&self, owner: &str) -> Option<usize> {
        self.limits.get(owner).copied().or(self.default_limit)
    }

    pub fn default_limit(&self) -> Option<usize> {
        self.default_limit
    }

    pub fn overrides(&self) -> impl Iterator<Item = (&str, usize)> {
        self.limits.iter().map(|(owner, limit)| (owner.as_str(), *limit))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerUsage {
    pub name: String,
    pub series: usize,
    pub limit: Option<usize>,
    pub rejected: u64,
    pub period: Duration,
}

#[derive(Debug)]
struct OwnerState {
    name: String,
    series: usize,
    rejected: u64,
    period: Duration,
}

#[derive(Debug, Default)]
pub(crate) struct Owners {
    states: Vec<OwnerState>,
    ids: HashMap<String, usize>,
    quotas: Quotas,
    overflowed: u64,
}

impl Owners {
    pub(crate) fn set_quotas(&mut self, quotas: Quotas) {
        self.quotas = quotas;
    }

    pub(crate) fn quotas(&self) -> &Quotas {
        &self.quotas
    }

    pub(crate) fn overflowed(&self) -> u64 {
        self.overflowed
    }

    pub(crate) fn id(&mut self, name: &str) -> Option<usize> {
        if let Some(id) = self.ids.get(name) {
            return Some(*id);
        }
        if self.states.len() >= MAX_OWNERS {
            self.overflowed += 1;
            return None;
        }
        let id = self.states.len();
        self.states.push(OwnerState {
            name: name.to_owned(),
            series: 0,
            rejected: 0,
            period: Duration::ZERO,
        });
        self.ids.insert(name.to_owned(), id);
        Some(id)
    }

    pub(crate) fn admits(&mut self, id: usize) -> bool {
        let state = &mut self.states[id];
        let full = self.quotas.limit_for(&state.name).is_some_and(|limit| state.series >= limit);
        if full {
            state.rejected += 1;
        }
        !full
    }

    pub(crate) fn period(&self, id: usize) -> Duration {
        self.states[id].period
    }

    pub(crate) fn set_period(&mut self, id: usize, period: Duration) {
        self.states[id].period = period;
    }

    pub(crate) fn gained(&mut self, id: usize) {
        self.states[id].series += 1;
    }

    pub(crate) fn recount(&mut self, counts: impl Iterator<Item = usize>) {
        for state in &mut self.states {
            state.series = 0;
        }
        for id in counts {
            self.states[id].series += 1;
        }
    }

    pub(crate) fn usage(&self) -> Vec<OwnerUsage> {
        let mut usage: Vec<OwnerUsage> = self
            .states
            .iter()
            .map(|state| OwnerUsage {
                name: state.name.clone(),
                series: state.series,
                limit: self.quotas.limit_for(&state.name),
                rejected: state.rejected,
                period: state.period,
            })
            .collect();
        usage.sort_by(|left, right| left.name.cmp(&right.name));
        usage
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_OWNERS, Owners, Quotas};

    #[test]
    fn an_owner_without_a_quota_is_never_refused() {
        let mut owners = Owners::default();
        let id = owners.id("disk").unwrap();
        for _ in 0..1_000 {
            assert!(owners.admits(id));
            owners.gained(id);
        }
        assert_eq!(owners.usage()[0].rejected, 0);
    }

    #[test]
    fn a_quota_refuses_new_series_and_counts_each_refusal() {
        let mut owners = Owners::default();
        owners.set_quotas(Quotas::per_owner(2));
        let id = owners.id("network").unwrap();
        for _ in 0..2 {
            assert!(owners.admits(id));
            owners.gained(id);
        }
        assert!(!owners.admits(id));
        assert!(!owners.admits(id));
        let usage = &owners.usage()[0];
        assert_eq!((usage.series, usage.limit, usage.rejected), (2, Some(2), 2));
    }

    #[test]
    fn a_named_quota_overrides_the_default_for_that_owner_only() {
        let quotas = Quotas::per_owner(10).with_owner("cgroup", 3);
        assert_eq!(quotas.limit_for("cgroup"), Some(3));
        assert_eq!(quotas.limit_for("disk"), Some(10));
        assert_eq!(Quotas::unlimited().limit_for("disk"), None);
        assert_eq!(quotas.overrides().collect::<Vec<_>>(), [("cgroup", 3)]);
    }

    #[test]
    fn the_table_of_owners_is_bounded_and_the_overflow_is_counted() {
        let mut owners = Owners::default();
        for index in 0..MAX_OWNERS {
            assert!(owners.id(&format!("owner-{index}")).is_some());
        }
        assert_eq!(owners.id("one-too-many"), None);
        assert_eq!(owners.id("another"), None);
        assert_eq!(owners.overflowed(), 2);
        assert!(owners.id("owner-0").is_some());
        assert_eq!(owners.usage().len(), MAX_OWNERS);
    }

    #[test]
    fn recounting_follows_the_series_that_remain() {
        let mut owners = Owners::default();
        let first = owners.id("first").unwrap();
        let second = owners.id("second").unwrap();
        owners.gained(first);
        owners.gained(first);
        owners.gained(second);
        owners.recount([second].into_iter());
        let usage = owners.usage();
        assert_eq!((usage[0].name.as_str(), usage[0].series), ("first", 0));
        assert_eq!((usage[1].name.as_str(), usage[1].series), ("second", 1));
    }
}
