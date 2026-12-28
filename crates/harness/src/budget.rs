use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub steps: u32,
    pub tool_calls: u32,
    pub tokens: u64,
    pub wall_ms: u64,
    pub tool_cost: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self { steps: 12, tool_calls: 40, tokens: 100_000, wall_ms: 300_000, tool_cost: 200 }
    }
}

impl Budget {
    pub fn wall(&self) -> Duration {
        Duration::from_millis(self.wall_ms)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetKind {
    Steps,
    ToolCalls,
    Tokens,
    WallTime,
    ToolCost,
}

impl BudgetKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Steps => "steps",
            Self::ToolCalls => "tool_calls",
            Self::Tokens => "tokens",
            Self::WallTime => "wall_time",
            Self::ToolCost => "tool_cost",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    pub steps: u32,
    pub tool_calls: u32,
    pub tokens: u64,
    pub wall_ms: u64,
    pub tool_cost: u64,
}

impl Budget {
    pub fn exhausted(&self, spent: &Spent) -> Option<BudgetKind> {
        if spent.steps >= self.steps {
            Some(BudgetKind::Steps)
        } else if spent.tool_calls >= self.tool_calls {
            Some(BudgetKind::ToolCalls)
        } else if spent.tokens >= self.tokens {
            Some(BudgetKind::Tokens)
        } else if spent.wall_ms >= self.wall_ms {
            Some(BudgetKind::WallTime)
        } else if spent.tool_cost >= self.tool_cost {
            Some(BudgetKind::ToolCost)
        } else {
            None
        }
    }
}
