mod campaign;
mod catalog;
mod fault;
mod load;

use std::path::PathBuf;

use thiserror::Error;

pub use campaign::{Campaign, MAXIMUM_PHASE_SECONDS, MAXIMUM_RUNS, Mixed, MixedFault};
pub use catalog::{
    Availability, BACKGROUNDS, Environment, GENERATORS, Split, Workload, WorkloadKind,
};
pub use fault::{
    DOMAINS, FaultFile, FillPattern, GrowthPattern, Injection, MAXIMUM_TOLERANCE_SECONDS,
    MECHANISMS, NetworkEffect, Tolerance,
};
pub use load::{Baseline, BaselineStatus, Benchmark, BenchmarkFile, Protocol};

#[derive(Debug, Error)]
pub enum DefinitionError {
    #[error("cannot read {}: {source}", .path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} is larger than the limit of {limit} bytes", .path.display())]
    TooLarge { path: PathBuf, limit: u64 },
    #[error("{} is not a valid definition: {message}", .path.display())]
    Parse { path: PathBuf, message: String },
    #[error("{} has schema {found}, this reader supports {supported}", .path.display())]
    Schema { path: PathBuf, found: u32, supported: u32 },
    #[error("{id}: {message}")]
    Invalid { id: String, message: String },
}

impl DefinitionError {
    pub fn invalid(id: &str, message: &str) -> Self {
        Self::Invalid { id: id.to_owned(), message: message.to_owned() }
    }
}
