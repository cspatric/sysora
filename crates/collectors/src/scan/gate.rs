use std::path::Path;
use std::time::Duration;

use sysora_graph::Unavailable;

use super::reader::{
    Bounded, Deadline, Listed, Names, count_entries, file_identity, link_target, list_names,
    list_pids, read_bounded,
};

#[derive(Debug)]
pub(crate) struct Gate {
    deadline: Deadline,
    limit: usize,
    spent: usize,
}

impl Gate {
    pub(crate) fn new(limit: usize, budget: Duration) -> Self {
        Self { deadline: Deadline::after(budget), limit, spent: 0 }
    }

    pub(crate) const fn spent(&self) -> usize {
        self.spent
    }

    pub(crate) fn is_open(&self) -> bool {
        self.spent < self.limit && !self.deadline.passed()
    }

    pub(crate) fn is_open_below(&self, cap: usize) -> bool {
        self.spent < cap && self.is_open()
    }

    fn take(&mut self) -> bool {
        let open = self.is_open();
        if open {
            self.spent += 1;
        }
        open
    }

    pub(crate) fn read(
        &mut self,
        path: &Path,
        limit: usize,
    ) -> Option<Result<String, Unavailable>> {
        self.table(path, limit).map(|outcome| outcome.map(|bounded| bounded.text))
    }

    pub(crate) fn table(
        &mut self,
        path: &Path,
        limit: usize,
    ) -> Option<Result<Bounded, Unavailable>> {
        self.take().then(|| read_bounded(path, limit))
    }

    pub(crate) fn link(&mut self, path: &Path) -> Option<Result<String, Unavailable>> {
        self.take().then(|| link_target(path))
    }

    pub(crate) fn identity(&mut self, path: &Path) -> Option<Result<(u64, u64), Unavailable>> {
        self.take().then(|| file_identity(path))
    }

    pub(crate) fn names(
        &mut self,
        directory: &Path,
        max: usize,
    ) -> Option<Result<Names, Unavailable>> {
        self.take().then(|| list_names(directory, max))
    }

    pub(crate) fn count(
        &mut self,
        directory: &Path,
        max: usize,
    ) -> Option<Result<(usize, bool), Unavailable>> {
        let deadline = self.deadline;
        self.take().then(|| count_entries(directory, max, &deadline))
    }

    pub(crate) fn listing(
        &mut self,
        directory: &Path,
        max: usize,
    ) -> Option<Result<Listed, Unavailable>> {
        let deadline = self.deadline;
        self.take().then(|| list_pids(directory, max, &deadline))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use sysora_graph::Unavailable;

    use super::Gate;

    #[test]
    fn every_operation_costs_one_read_and_the_gate_closes_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "x").unwrap();
        let mut gate = Gate::new(3, Duration::from_secs(60));
        assert_eq!(gate.read(&dir.path().join("a"), 10).unwrap().unwrap(), "x");
        assert_eq!(
            gate.read(&dir.path().join("none"), 10).unwrap().unwrap_err(),
            Unavailable::Absent
        );
        assert!(gate.link(&dir.path().join("a")).is_some());
        assert_eq!(gate.spent(), 3);
        assert!(!gate.is_open());
        assert!(gate.read(&dir.path().join("a"), 10).is_none());
        assert!(gate.names(dir.path(), 10).is_none());
        assert!(gate.count(dir.path(), 10).is_none());
        assert!(gate.listing(dir.path(), 10).is_none());
        assert_eq!(gate.spent(), 3);
    }

    #[test]
    fn a_zero_budget_gate_never_opens() {
        let dir = tempfile::tempdir().unwrap();
        let mut gate = Gate::new(100, Duration::ZERO);
        assert!(!gate.is_open());
        assert!(gate.read(dir.path(), 1).is_none());
        assert_eq!(gate.spent(), 0);
    }

    #[test]
    fn a_sub_cap_closes_before_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "x").unwrap();
        let mut gate = Gate::new(10, Duration::from_secs(60));
        gate.read(&dir.path().join("a"), 1);
        gate.read(&dir.path().join("a"), 1);
        assert!(gate.is_open_below(3));
        assert!(!gate.is_open_below(2));
        assert!(gate.is_open());
    }
}
