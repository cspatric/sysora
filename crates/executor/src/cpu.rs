use serde_json::{Value, json};
use sysora_tool::{ObjectSchema, RiskClass, Schema};

use crate::action::{Action, ActionInfo, Change, Plan, Restoration, Restored, Verification};
use crate::error::ActionError;
use crate::roots::{CgroupPath, Roots, read_file, write_file};

pub const MIN_QUOTA_US: i64 = 1_000;
pub const MAX_QUOTA_US: i64 = 100_000_000;
pub const MIN_PERIOD_US: i64 = 1_000;
pub const MAX_PERIOD_US: i64 = 1_000_000;
pub const DEFAULT_PERIOD_US: u64 = 100_000;

#[derive(Debug)]
pub struct CpuMax {
    info: ActionInfo,
}

impl CpuMax {
    pub fn new() -> Self {
        Self {
            info: ActionInfo {
                name: "cgroup.cpu_max",
                summary: "Sets cpu.max of one cgroup: a quota of CPU time per period.",
                risk: RiskClass::WriteHost,
                reversible: true,
                parameters: ObjectSchema::new()
                    .required(
                        "cgroup",
                        Schema::text(256),
                        "the cgroup path below the cgroup v2 root",
                    )
                    .required(
                        "quota_us",
                        Schema::integer(Some(MIN_QUOTA_US), Some(MAX_QUOTA_US)),
                        "microseconds of CPU time allowed per period",
                    )
                    .optional(
                        "period_us",
                        Schema::integer(Some(MIN_PERIOD_US), Some(MAX_PERIOD_US)),
                        "the period in microseconds, 100000 when absent",
                    ),
            },
        }
    }
}

impl Default for CpuMax {
    fn default() -> Self {
        Self::new()
    }
}

fn wanted(params: &Value, roots: &Roots) -> Result<(std::path::PathBuf, String), ActionError> {
    let cgroup = CgroupPath::parse(params["cgroup"].as_str().unwrap_or(""))?;
    let quota = params["quota_us"]
        .as_u64()
        .ok_or_else(|| ActionError::Parameters("quota_us is missing".to_owned()))?;
    let period = params["period_us"].as_u64().unwrap_or(DEFAULT_PERIOD_US);
    Ok((cgroup.directory(roots)?.join("cpu.max"), format!("{quota} {period}")))
}

fn well_formed(text: &str) -> bool {
    let mut parts = text.split(' ');
    let quota = parts.next().unwrap_or("");
    let period = parts.next().unwrap_or("");
    parts.next().is_none()
        && (quota == "max" || quota.parse::<u64>().is_ok())
        && period.parse::<u64>().is_ok()
}

impl Action for CpuMax {
    fn info(&self) -> &ActionInfo {
        &self.info
    }

    fn normalize(&self, params: &Value) -> Value {
        let mut complete = params.clone();
        if let Some(object) = complete.as_object_mut() {
            object.entry("period_us").or_insert_with(|| Value::from(DEFAULT_PERIOD_US));
        }
        complete
    }

    fn plan(&self, params: &Value, roots: &Roots) -> Result<Plan, ActionError> {
        let (file, after) = wanted(params, roots)?;
        let before = read_file(&file)?;
        if before == after {
            return Ok(Plan::unchanged(Vec::new()));
        }
        Ok(Plan {
            changes: vec![Change { target: "cpu.max".to_owned(), before: before.clone(), after }],
            notes: Vec::new(),
            previous: json!({ "cpu.max": before }),
        })
    }

    fn apply(&self, _plan: &Plan, params: &Value, roots: &Roots) -> Result<(), ActionError> {
        let (file, after) = wanted(params, roots)?;
        write_file(&file, &after)
    }

    fn verify(
        &self,
        _plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Verification, ActionError> {
        let (file, after) = wanted(params, roots)?;
        let read = read_file(&file)?;
        Ok(Verification {
            verified: read == after,
            detail: format!("cpu.max reads `{read}`, wanted `{after}`"),
        })
    }

    fn rollback(
        &self,
        plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Restoration, ActionError> {
        let (file, _) = wanted(params, roots)?;
        let previous = plan.previous["cpu.max"]
            .as_str()
            .filter(|text| well_formed(text))
            .ok_or_else(|| ActionError::Host("the recorded value is not usable".to_owned()))?;
        write_file(&file, previous)?;
        let read = read_file(&file)?;
        let restored = if read == previous { Restored::Yes } else { Restored::No };
        Ok(Restoration {
            restored,
            detail: format!("cpu.max reads `{read}`, recorded `{previous}`"),
        })
    }
}
