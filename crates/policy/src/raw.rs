use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Number, Value};
use sysora_tool::{Provenance, RiskClass, Sensitivity};
use toml::value::Datetime;

use crate::autonomy::Autonomy;
use crate::calendar::Weekday;
use crate::rule::{ApprovalMode, Unlisted};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawPolicy {
    pub version: i64,
    #[serde(default)]
    pub roles: BTreeMap<String, RawRole>,
    #[serde(default)]
    pub deny: Vec<RawDeny>,
    #[serde(default)]
    pub allow: Vec<RawAllow>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawRole {
    pub ceiling: RiskClass,
    pub autonomy: Autonomy,
    pub max_sensitivity: Option<Sensitivity>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawMatcher {
    pub one_of: Option<Vec<String>>,
    pub equals: Option<Value>,
    pub min: Option<Number>,
    pub max: Option<Number>,
    pub path_prefix: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawRate {
    pub calls: u32,
    pub per: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawWindow {
    pub days: Option<Vec<Weekday>>,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawAllow {
    pub id: String,
    pub roles: Vec<String>,
    pub tool: String,
    pub expires: Datetime,
    #[serde(default)]
    pub arguments: BTreeMap<String, RawMatcher>,
    #[serde(default)]
    pub unlisted_arguments: Unlisted,
    pub min_provenance: Option<Provenance>,
    pub max_sensitivity: Option<Sensitivity>,
    #[serde(default)]
    pub approval: ApprovalMode,
    pub rate: Option<RawRate>,
    #[serde(default)]
    pub windows: Vec<RawWindow>,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawDeny {
    pub id: String,
    pub roles: Option<Vec<String>>,
    pub tool: String,
    pub expires: Option<Datetime>,
    #[serde(default)]
    pub arguments: BTreeMap<String, RawMatcher>,
    #[serde(default)]
    pub windows: Vec<RawWindow>,
    pub note: Option<String>,
}
