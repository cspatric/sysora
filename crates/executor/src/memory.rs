use serde_json::{Value, json};
use sysora_tool::{ObjectSchema, RiskClass, Schema};

use crate::action::{Action, ActionInfo, Change, Plan, Restoration, Restored, Verification};
use crate::error::ActionError;
use crate::roots::{CgroupPath, Roots, read_file, write_file};

pub const MIN_BYTES: i64 = 1_048_576;
pub const MAX_BYTES: i64 = 1 << 50;
const PAGE: u64 = 4096;

#[derive(Debug)]
pub struct MemoryHigh {
    info: ActionInfo,
}

impl MemoryHigh {
    pub fn new() -> Self {
        Self {
            info: ActionInfo {
                name: "cgroup.memory_high",
                summary: "Sets memory.high of one cgroup: above it the kernel reclaims and throttles, it never kills.",
                risk: RiskClass::WriteHost,
                reversible: true,
                parameters: ObjectSchema::new()
                    .required(
                        "cgroup",
                        Schema::text(256),
                        "the cgroup path below the cgroup v2 root",
                    )
                    .required(
                        "bytes",
                        Schema::integer(Some(MIN_BYTES), Some(MAX_BYTES)),
                        "the new memory.high in bytes",
                    ),
            },
        }
    }
}

impl Default for MemoryHigh {
    fn default() -> Self {
        Self::new()
    }
}

fn target(params: &Value, roots: &Roots) -> Result<(std::path::PathBuf, u64), ActionError> {
    let cgroup = CgroupPath::parse(params["cgroup"].as_str().unwrap_or(""))?;
    let bytes = params["bytes"]
        .as_u64()
        .ok_or_else(|| ActionError::Parameters("bytes is missing".to_owned()))?;
    Ok((cgroup.directory(roots)?, bytes))
}

impl Action for MemoryHigh {
    fn info(&self) -> &ActionInfo {
        &self.info
    }

    fn plan(&self, params: &Value, roots: &Roots) -> Result<Plan, ActionError> {
        let (directory, bytes) = target(params, roots)?;
        let before = read_file(&directory.join("memory.high"))?;
        let mut notes = Vec::new();
        if let Ok(current) = read_file(&directory.join("memory.current")) {
            notes.push(format!("memory.current is {current} bytes"));
        }
        let after = bytes.to_string();
        if before == after {
            return Ok(Plan::unchanged(notes));
        }
        Ok(Plan {
            changes: vec![Change {
                target: "memory.high".to_owned(),
                before: before.clone(),
                after,
            }],
            notes,
            previous: json!({ "memory.high": before }),
        })
    }

    fn apply(&self, _plan: &Plan, params: &Value, roots: &Roots) -> Result<(), ActionError> {
        let (directory, bytes) = target(params, roots)?;
        write_file(&directory.join("memory.high"), &bytes.to_string())
    }

    fn verify(
        &self,
        _plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Verification, ActionError> {
        let (directory, bytes) = target(params, roots)?;
        let read = read_file(&directory.join("memory.high"))?;
        let verified =
            read.parse::<u64>().is_ok_and(|value| value <= bytes && bytes - value < PAGE);
        Ok(Verification { verified, detail: format!("memory.high reads {read}, wanted {bytes}") })
    }

    fn rollback(
        &self,
        plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Restoration, ActionError> {
        let (directory, _) = target(params, roots)?;
        let previous = plan.previous["memory.high"]
            .as_str()
            .filter(|text| *text == "max" || text.parse::<u64>().is_ok())
            .ok_or_else(|| ActionError::Host("the recorded value is not usable".to_owned()))?;
        write_file(&directory.join("memory.high"), previous)?;
        let read = read_file(&directory.join("memory.high"))?;
        let restored = if read == previous
            || read
                .parse::<u64>()
                .ok()
                .zip(previous.parse::<u64>().ok())
                .is_some_and(|(now, was)| now <= was && was - now < PAGE)
        {
            Restored::Yes
        } else {
            Restored::No
        };
        Ok(Restoration {
            restored,
            detail: format!("memory.high reads {read}, recorded {previous}"),
        })
    }
}
