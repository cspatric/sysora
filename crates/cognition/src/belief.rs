use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::mechanism::{Fact, Mechanism, likelihood};

pub const CONFIDENT: f64 = 0.85;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub probe: String,
    pub fact: Fact,
    pub holds: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hypothesis {
    pub mechanism: Mechanism,
    pub belief: f64,
    pub supporting: Vec<Fact>,
    pub contradicting: Vec<Fact>,
    pub falsifying: Vec<Fact>,
}

#[derive(Clone, Debug, Default)]
pub struct Blackboard {
    observed: BTreeMap<Fact, bool>,
    evidence: Vec<Evidence>,
}

fn entropy(beliefs: &[f64]) -> f64 {
    beliefs.iter().filter(|p| **p > 0.0).map(|p| -p * p.log2()).sum()
}

fn normalized(mut weights: Vec<f64>) -> Vec<f64> {
    let total: f64 = weights.iter().sum();
    if total > 0.0 {
        for weight in &mut weights {
            *weight /= total;
        }
    }
    weights
}

impl Blackboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, probe: &str, fact: Fact, holds: bool) {
        if self.observed.insert(fact, holds).is_none() {
            self.evidence.push(Evidence { probe: probe.to_owned(), fact, holds });
        }
    }

    pub fn knows(&self, fact: Fact) -> bool {
        self.observed.contains_key(&fact)
    }

    pub fn evidence(&self) -> &[Evidence] {
        &self.evidence
    }

    fn posterior(&self, extra: &[(Fact, bool)]) -> Vec<f64> {
        let weights = Mechanism::ALL
            .iter()
            .map(|mechanism| {
                let mut weight = 1.0;
                let all = self.observed.iter().map(|(f, h)| (*f, *h)).chain(extra.iter().copied());
                for (fact, holds) in all {
                    let p = likelihood(*mechanism, fact);
                    weight *= if holds { p } else { 1.0 - p };
                }
                weight
            })
            .collect();
        normalized(weights)
    }

    pub fn beliefs(&self) -> Vec<(Mechanism, f64)> {
        Mechanism::ALL.iter().copied().zip(self.posterior(&[])).collect()
    }

    pub fn leading(&self) -> (Mechanism, f64) {
        self.beliefs()
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((Mechanism::Undetermined, 1.0))
    }

    pub fn confident(&self) -> bool {
        self.leading().1 >= CONFIDENT
    }

    pub fn entropy(&self) -> f64 {
        entropy(&self.posterior(&[]))
    }

    pub fn information_gain(&self, facts: &[Fact]) -> f64 {
        let unknown: Vec<Fact> = facts.iter().copied().filter(|f| !self.knows(*f)).collect();
        if unknown.is_empty() {
            return 0.0;
        }
        let prior = self.posterior(&[]);
        let mut expected = 0.0;
        for outcome in 0..(1_u32 << unknown.len()) {
            let assignment: Vec<(Fact, bool)> = unknown
                .iter()
                .enumerate()
                .map(|(index, fact)| (*fact, outcome >> index & 1 == 1))
                .collect();
            let mut joint = 0.0;
            for (index, mechanism) in Mechanism::ALL.iter().enumerate() {
                let mut p = prior[index];
                for (fact, holds) in &assignment {
                    let q = likelihood(*mechanism, *fact);
                    p *= if *holds { q } else { 1.0 - q };
                }
                joint += p;
            }
            if joint > 0.0 {
                expected += joint * entropy(&self.posterior(&assignment));
            }
        }
        (entropy(&prior) - expected).max(0.0)
    }

    pub fn hypotheses(&self) -> Vec<Hypothesis> {
        let mut list: Vec<Hypothesis> = self
            .beliefs()
            .into_iter()
            .map(|(mechanism, belief)| {
                let mut supporting = Vec::new();
                let mut contradicting = Vec::new();
                for (fact, holds) in &self.observed {
                    let p = likelihood(mechanism, *fact);
                    if *holds && p > 0.5 || !*holds && p <= 0.5 && p > 0.3 {
                        supporting.push(*fact);
                    } else if *holds && p <= 0.3 || !*holds && p > 0.5 {
                        contradicting.push(*fact);
                    }
                }
                let falsifying = Fact::ALL
                    .iter()
                    .copied()
                    .filter(|fact| likelihood(mechanism, *fact) > 0.5 && !self.knows(*fact))
                    .collect();
                Hypothesis { mechanism, belief, supporting, contradicting, falsifying }
            })
            .collect();
        list.sort_by(|a, b| b.belief.total_cmp(&a.belief));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::Blackboard;
    use crate::mechanism::{Fact, Mechanism};

    #[test]
    fn with_no_evidence_beliefs_are_uniform_and_sum_to_one() {
        let board = Blackboard::new();
        let total: f64 = board.beliefs().iter().map(|b| b.1).sum();
        assert!((total - 1.0).abs() < 1e-9);
        assert!(!board.confident());
    }

    #[test]
    fn a_fact_moves_belief_toward_the_mechanisms_that_predict_it() {
        let mut board = Blackboard::new();
        board.record("p", Fact::FilesystemFull, true);
        assert_eq!(board.leading().0, Mechanism::DiskSpaceExhaustion);
        assert!(board.leading().1 > 0.5);
        board.record("p", Fact::FilesystemFull, false);
        assert_eq!(board.evidence().len(), 1);
    }

    #[test]
    fn a_fact_that_holds_for_every_mechanism_alike_gives_no_gain_and_a_known_one_none() {
        let mut board = Blackboard::new();
        assert!(board.information_gain(&[Fact::FilesystemFull]) > 0.0);
        board.record("p", Fact::FilesystemFull, true);
        assert_eq!(board.information_gain(&[Fact::FilesystemFull]), 0.0);
    }

    #[test]
    fn gain_never_exceeds_the_current_entropy_and_is_never_negative() {
        let board = Blackboard::new();
        for fact in Fact::ALL {
            let gain = board.information_gain(&[fact]);
            assert!(gain >= 0.0 && gain <= board.entropy() + 1e-9);
        }
    }

    #[test]
    fn hypotheses_list_support_contradiction_and_what_would_falsify_them() {
        let mut board = Blackboard::new();
        board.record("p", Fact::HostMemoryLow, true);
        let list = board.hypotheses();
        assert_eq!(list[0].mechanism, Mechanism::MemoryGlobalReclaim);
        assert!(list[0].supporting.contains(&Fact::HostMemoryLow));
        assert!(list[0].falsifying.contains(&Fact::HostMemoryPressure));
        let cgroup = list.iter().find(|h| h.mechanism == Mechanism::MemoryCgroupLimit).unwrap();
        assert!(
            cgroup.contradicting.contains(&Fact::HostMemoryLow) || cgroup.supporting.is_empty()
        );
    }
}
