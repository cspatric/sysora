mod measure;
mod stats;
mod summary;

use std::fs;
use std::path::Path;

use serde::Serialize;

pub use measure::{Options, Report, Scenario, measure};
pub use stats::{Interval, bootstrap_mean, paired_change};
pub use summary::{Comparison, compare, read};

use crate::LabError;

pub fn write(path: &Path, report: &impl Serialize) -> Result<(), LabError> {
    let text = serde_json::to_string_pretty(report)?;
    fs::write(path, text).map_err(|error| LabError::io(path, error))
}
