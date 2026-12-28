use sysora_cognition::{Fact, Mechanism, likelihood};

use crate::evidence::numeric;

pub const MIN_FACTOR: f64 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stance {
    Supports,
    Contradicts,
    Neutral,
}

pub fn stance(mechanism: Mechanism, fact: Fact, holds: bool) -> Stance {
    let p = likelihood(mechanism, fact);
    if holds && p > 0.5 || !holds && p <= 0.5 && p > 0.3 {
        Stance::Supports
    } else if holds && p <= 0.3 || !holds && p > 0.5 {
        Stance::Contradicts
    } else {
        Stance::Neutral
    }
}

pub fn contradiction_factor(mechanism: Mechanism, fact: Fact) -> f64 {
    let p = likelihood(mechanism, fact);
    let others: Vec<f64> = Mechanism::ALL
        .iter()
        .copied()
        .filter(|other| *other != mechanism)
        .map(|other| likelihood(other, fact))
        .collect();
    let count = numeric(u64::try_from(others.len()).unwrap_or(1)).max(1.0);
    let alternative = others.iter().sum::<f64>() / count;
    ((1.0 - p) / (1.0 - alternative).max(f64::EPSILON)).clamp(MIN_FACTOR, 1.0)
}

pub fn lower(belief: f64, factors: &[f64]) -> f64 {
    let scale: f64 = factors.iter().map(|factor| factor.clamp(MIN_FACTOR, 1.0)).product();
    let weighted = belief * scale;
    let total = weighted + (1.0 - belief);
    if total <= 0.0 { 0.0 } else { (weighted / total).clamp(0.0, belief.max(0.0)) }
}

#[cfg(test)]
mod tests {
    use sysora_cognition::{Blackboard, Fact, Mechanism};

    use super::{MIN_FACTOR, Stance, contradiction_factor, lower, stance};

    #[test]
    fn the_stance_matches_how_the_host_agents_classify_evidence() {
        for mechanism in Mechanism::ALL {
            for fact in Fact::ALL {
                for holds in [true, false] {
                    let mut board = Blackboard::new();
                    board.record("probe", fact, holds);
                    let listed = board
                        .hypotheses()
                        .into_iter()
                        .find(|hypothesis| hypothesis.mechanism == mechanism)
                        .unwrap();
                    let expected = if listed.supporting.contains(&fact) {
                        Stance::Supports
                    } else if listed.contradicting.contains(&fact) {
                        Stance::Contradicts
                    } else {
                        Stance::Neutral
                    };
                    assert_eq!(stance(mechanism, fact, holds), expected);
                }
            }
        }
    }

    #[test]
    fn a_contradiction_never_raises_belief_and_never_zeroes_it() {
        for mechanism in Mechanism::ALL {
            for fact in Fact::ALL {
                let factor = contradiction_factor(mechanism, fact);
                assert!((MIN_FACTOR..=1.0).contains(&factor));
                for belief in [0.05, 0.4, 0.9] {
                    let lowered = lower(belief, &[factor]);
                    assert!(lowered <= belief + 1e-12);
                    assert!(lowered > 0.0);
                }
            }
        }
    }

    #[test]
    fn a_predicted_fact_that_fails_to_appear_lowers_the_belief_clearly() {
        let factor =
            contradiction_factor(Mechanism::MemoryCgroupLimit, Fact::CgroupMemoryNearLimit);
        assert!(factor < 0.5);
        let lowered = lower(0.8, &[factor]);
        assert!(lowered < 0.5, "{lowered}");
        assert!(lower(0.8, &[factor, factor]) < lowered);
    }

    #[test]
    fn no_factor_leaves_the_belief_alone() {
        assert!((lower(0.7, &[]) - 0.7).abs() < 1e-12);
        assert!(lower(0.0, &[0.5]).abs() < 1e-12);
    }
}
