use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use crate::EntityId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InferredKind {
    CoVaries,
    Precedes,
}

impl InferredKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CoVaries => "co_varies",
            Self::Precedes => "precedes",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    LaggedCorrelation,
    ConditionalLagged,
}

impl Method {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LaggedCorrelation => "lagged_correlation",
            Self::ConditionalLagged => "conditional_lagged",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSpan {
    pub start: Timestamp,
    pub end: Timestamp,
    pub samples: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct InferredEdge {
    pub from: EntityId,
    pub to: EntityId,
    pub kind: InferredKind,
    pub score: f64,
    pub method: Method,
    pub evidence: EvidenceSpan,
    pub lag_samples: u32,
    pub proposed_at: Timestamp,
    pub refreshed_at: Timestamp,
}

pub(crate) type InferredKey = (EntityId, EntityId, InferredKind);

impl InferredEdge {
    pub(crate) const fn key(&self) -> InferredKey {
        (self.from, self.to, self.kind)
    }
}
