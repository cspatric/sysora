#![doc = include_str!("../README.md")]

mod incidents;
mod series;
mod status;

pub use incidents::IncidentsList;
pub use series::{MAX_POINTS, MAX_ROUNDS_SCANNED, SeriesSummary};
pub use status::StatusRead;

use std::path::PathBuf;
use std::sync::Arc;

use sysora_tool::{Admission, Registry, RegistryError};

pub fn register_all(
    registry: &Registry,
    trace: Option<PathBuf>,
    status: PathBuf,
) -> Result<(), RegistryError> {
    registry.register(Arc::new(StatusRead::new(status.clone())), Admission::Builtin)?;
    registry.register(Arc::new(IncidentsList::new(status)), Admission::Builtin)?;
    if let Some(path) = trace {
        registry.register(Arc::new(SeriesSummary::new(path)), Admission::Builtin)?;
    }
    Ok(())
}
