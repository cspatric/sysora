use sysora_tool::{RiskClass, Sensitivity};

use crate::autonomy::Autonomy;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub name: String,
    pub ceiling: RiskClass,
    pub autonomy: Autonomy,
    pub max_sensitivity: Sensitivity,
}
