use std::cmp::Ordering;

pub(crate) const INCUMBENT_BONUS: f64 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub(crate) pid: u32,
    pub(crate) value: f64,
    pub(crate) incumbent: bool,
}

impl Candidate {
    fn score(&self) -> f64 {
        if self.incumbent { self.value * INCUMBENT_BONUS } else { self.value }
    }
}

fn order(a: &Candidate, b: &Candidate) -> Ordering {
    b.score().total_cmp(&a.score()).then_with(|| a.pid.cmp(&b.pid))
}

pub(crate) fn pick(mut candidates: Vec<Candidate>, k: usize) -> Vec<Candidate> {
    candidates.retain(|candidate| candidate.value.is_finite());
    if k == 0 {
        return Vec::new();
    }
    if candidates.len() > k {
        candidates.select_nth_unstable_by(k - 1, order);
        candidates.truncate(k);
    }
    candidates.sort_by(order);
    candidates
}

#[cfg(test)]
mod tests {
    use super::{Candidate, pick};

    fn candidate(pid: u32, value: f64, incumbent: bool) -> Candidate {
        Candidate { pid, value, incumbent }
    }

    #[test]
    fn the_largest_values_come_first_and_the_rest_are_dropped() {
        let all: Vec<Candidate> =
            (1..=20).map(|pid| candidate(pid, f64::from(pid), false)).collect();
        let picked = pick(all, 3);
        let pids: Vec<u32> = picked.iter().map(|c| c.pid).collect();
        assert_eq!(pids, [20, 19, 18]);
    }

    #[test]
    fn ties_break_by_the_smaller_pid_so_the_result_is_deterministic() {
        let all =
            vec![candidate(9, 1.0, false), candidate(3, 1.0, false), candidate(5, 1.0, false)];
        let pids: Vec<u32> = pick(all, 2).iter().map(|c| c.pid).collect();
        assert_eq!(pids, [3, 5]);
    }

    #[test]
    fn an_incumbent_is_displaced_only_by_a_clearly_larger_challenger() {
        let near = vec![candidate(1, 100.0, true), candidate(2, 110.0, false)];
        assert_eq!(pick(near, 1)[0].pid, 1);
        let far = vec![candidate(1, 100.0, true), candidate(2, 130.0, false)];
        assert_eq!(pick(far, 1)[0].pid, 2);
    }

    #[test]
    fn the_reported_value_is_the_real_one_not_the_boosted_score() {
        let picked = pick(vec![candidate(1, 100.0, true)], 1);
        assert!((picked[0].value - 100.0).abs() < f64::EPSILON);
    }

    #[test]
    fn non_finite_values_and_a_zero_k_yield_nothing_to_emit() {
        let all = vec![candidate(1, f64::NAN, false), candidate(2, f64::INFINITY, false)];
        assert_eq!(pick(all, 5).len(), 0);
        assert_eq!(pick(vec![candidate(1, 1.0, false)], 0).len(), 0);
        assert_eq!(pick(Vec::new(), 3).len(), 0);
    }

    #[test]
    fn fewer_candidates_than_k_are_all_returned_in_order() {
        let all = vec![candidate(1, 1.0, false), candidate(2, 3.0, false)];
        let pids: Vec<u32> = pick(all, 8).iter().map(|c| c.pid).collect();
        assert_eq!(pids, [2, 1]);
    }
}
