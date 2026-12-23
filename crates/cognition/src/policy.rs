use crate::belief::Blackboard;
use crate::plan::Candidate;

pub trait Policy: Send {
    fn name(&self) -> &'static str;

    fn choose(&mut self, board: &Blackboard, remaining: &[Candidate]) -> Option<usize>;

    fn stops_when_confident(&self) -> bool {
        true
    }
}

pub const MIN_GAIN_PER_COST: f64 = 0.002;

#[derive(Clone, Copy, Debug, Default)]
pub struct InformationGainPerCost;

impl Policy for InformationGainPerCost {
    fn name(&self) -> &'static str {
        "information_gain_per_cost"
    }

    fn choose(&mut self, board: &Blackboard, remaining: &[Candidate]) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        for (index, candidate) in remaining.iter().enumerate() {
            let score = board.information_gain(&candidate.facts) / candidate.cost();
            if best.is_none_or(|(_, top)| score > top) {
                best = Some((index, score));
            }
        }
        best.filter(|(_, score)| *score >= MIN_GAIN_PER_COST).map(|(index, _)| index)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FixedOrder;

impl Policy for FixedOrder {
    fn name(&self) -> &'static str {
        "fixed_order"
    }

    fn choose(&mut self, _: &Blackboard, remaining: &[Candidate]) -> Option<usize> {
        (!remaining.is_empty()).then_some(0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RandomOrder {
    state: u64,
}

impl RandomOrder {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

impl Policy for RandomOrder {
    fn name(&self) -> &'static str {
        "random_order"
    }

    fn choose(&mut self, _: &Blackboard, remaining: &[Candidate]) -> Option<usize> {
        let length = u64::try_from(remaining.len()).ok().filter(|n| *n > 0)?;
        usize::try_from(self.next() % length).ok()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RunEverything;

impl Policy for RunEverything {
    fn name(&self) -> &'static str {
        "run_everything"
    }

    fn choose(&mut self, _: &Blackboard, remaining: &[Candidate]) -> Option<usize> {
        (!remaining.is_empty()).then_some(0)
    }

    fn stops_when_confident(&self) -> bool {
        false
    }
}
