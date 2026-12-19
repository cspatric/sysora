use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::result::HelperOutcome;
use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Process,
    Namespaces,
    Bubblewrap,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct HelperRequest {
    pub mode: Mode,
    pub argv: Vec<String>,
    pub workspace: PathBuf,
    pub new_root: Option<PathBuf>,
    pub private_tmp: Option<PathBuf>,
    pub settings: Settings,
    pub process_baseline: u64,
    pub wait_for_go: bool,
    pub bwrap: Option<PathBuf>,
    #[serde(default)]
    pub interactive: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub(crate) enum HelperReply {
    Completed { outcome: Box<HelperOutcome> },
    Failed { stage: String, message: String },
}
