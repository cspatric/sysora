use std::collections::BTreeMap;

use serde_json::{Value, json};
use sysora_tool::{ObjectSchema, RiskClass, Schema};

use crate::action::{Action, ActionInfo, Change, Plan, Restoration, Restored, Verification};
use crate::error::ActionError;
use crate::roots::{CgroupPath, Roots, read_file, write_file};

pub const MAX_LIMIT: i64 = 1 << 50;
const KEYS: [&str; 4] = ["rbps", "wbps", "riops", "wiops"];

#[derive(Debug)]
pub struct IoMax {
    info: ActionInfo,
}

impl IoMax {
    pub fn new() -> Self {
        let limit = || Schema::integer(Some(1), Some(MAX_LIMIT));
        Self {
            info: ActionInfo {
                name: "cgroup.io_max",
                summary: "Sets io.max limits of one cgroup for one block device.",
                risk: RiskClass::WriteHost,
                reversible: true,
                parameters: ObjectSchema::new()
                    .required(
                        "cgroup",
                        Schema::text(256),
                        "the cgroup path below the cgroup v2 root",
                    )
                    .required("device", Schema::text(32), "the device as major:minor")
                    .optional("rbps", limit(), "read bytes per second")
                    .optional("wbps", limit(), "write bytes per second")
                    .optional("riops", limit(), "read operations per second")
                    .optional("wiops", limit(), "write operations per second"),
            },
        }
    }
}

impl Default for IoMax {
    fn default() -> Self {
        Self::new()
    }
}

pub fn valid_device(text: &str) -> bool {
    let mut parts = text.split(':');
    let number = |part: Option<&str>| {
        part.is_some_and(|part| {
            (1..=7).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
        })
    };
    number(parts.next()) && number(parts.next()) && parts.next().is_none()
}

pub fn parse_line(line: &str) -> Option<(String, BTreeMap<String, String>)> {
    let mut parts = line.split_whitespace();
    let device = parts.next()?;
    if !valid_device(device) {
        return None;
    }
    let mut limits: BTreeMap<String, String> =
        KEYS.iter().map(|key| ((*key).to_owned(), "max".to_owned())).collect();
    for part in parts {
        let (key, value) = part.split_once('=')?;
        if !KEYS.contains(&key) || !(value == "max" || value.parse::<u64>().is_ok()) {
            return None;
        }
        limits.insert(key.to_owned(), value.to_owned());
    }
    Some((device.to_owned(), limits))
}

fn render(device: &str, limits: &BTreeMap<String, String>) -> String {
    let mut line = device.to_owned();
    for key in KEYS {
        line.push(' ');
        line.push_str(key);
        line.push('=');
        line.push_str(limits.get(key).map_or("max", String::as_str));
    }
    line
}

fn current(text: &str, device: &str) -> Option<BTreeMap<String, String>> {
    text.lines().filter_map(parse_line).find(|(found, _)| found == device).map(|(_, limits)| limits)
}

struct Target {
    file: std::path::PathBuf,
    device: String,
    asked: BTreeMap<String, String>,
}

fn target(params: &Value, roots: &Roots) -> Result<Target, ActionError> {
    let cgroup = CgroupPath::parse(params["cgroup"].as_str().unwrap_or(""))?;
    let device = params["device"].as_str().unwrap_or("");
    if !valid_device(device) {
        return Err(ActionError::Parameters("the device must be major:minor".to_owned()));
    }
    let asked: BTreeMap<String, String> = KEYS
        .iter()
        .filter_map(|key| params[*key].as_u64().map(|value| ((*key).to_owned(), value.to_string())))
        .collect();
    if asked.is_empty() {
        return Err(ActionError::Parameters("at least one limit is needed".to_owned()));
    }
    Ok(Target { file: cgroup.directory(roots)?.join("io.max"), device: device.to_owned(), asked })
}

impl Action for IoMax {
    fn info(&self) -> &ActionInfo {
        &self.info
    }

    fn plan(&self, params: &Value, roots: &Roots) -> Result<Plan, ActionError> {
        let target = target(params, roots)?;
        let text = read_file(&target.file)?;
        let before = current(&text, &target.device);
        let mut merged = before.clone().unwrap_or_else(|| {
            KEYS.iter().map(|key| ((*key).to_owned(), "max".to_owned())).collect()
        });
        for (key, value) in &target.asked {
            merged.insert(key.clone(), value.clone());
        }
        let before_line = render(&target.device, &before.clone().unwrap_or_default());
        let after_line = render(&target.device, &merged);
        if before.as_ref() == Some(&merged) {
            return Ok(Plan::unchanged(Vec::new()));
        }
        let recorded = before.as_ref().map(|limits| render(&target.device, limits));
        Ok(Plan {
            changes: vec![Change {
                target: "io.max".to_owned(),
                before: if before.is_some() { before_line } else { "no limit".to_owned() },
                after: after_line,
            }],
            notes: Vec::new(),
            previous: json!({ "line": recorded }),
        })
    }

    fn apply(&self, plan: &Plan, params: &Value, roots: &Roots) -> Result<(), ActionError> {
        let target = target(params, roots)?;
        let after = plan
            .changes
            .first()
            .map(|change| change.after.clone())
            .ok_or_else(|| ActionError::Host("the plan has no change".to_owned()))?;
        write_file(&target.file, &after)
    }

    fn verify(
        &self,
        _plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Verification, ActionError> {
        let target = target(params, roots)?;
        let text = read_file(&target.file)?;
        let read = current(&text, &target.device);
        let verified = read.as_ref().is_some_and(|limits| {
            target.asked.iter().all(|(key, value)| limits.get(key) == Some(value))
        });
        Ok(Verification {
            verified,
            detail: format!(
                "io.max for {} reads {}",
                target.device,
                read.map_or_else(
                    || "no limit".to_owned(),
                    |limits| render(&target.device, &limits)
                )
            ),
        })
    }

    fn rollback(
        &self,
        plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Restoration, ActionError> {
        let target = target(params, roots)?;
        let wanted = match plan.previous["line"].as_str() {
            Some(line) => parse_line(line)
                .filter(|(device, _)| *device == target.device)
                .map(|(_, limits)| limits)
                .ok_or_else(|| ActionError::Host("the recorded value is not usable".to_owned()))?,
            None => KEYS.iter().map(|key| ((*key).to_owned(), "max".to_owned())).collect(),
        };
        write_file(&target.file, &render(&target.device, &wanted))?;
        let text = read_file(&target.file)?;
        let read = current(&text, &target.device).unwrap_or_else(|| {
            KEYS.iter().map(|key| ((*key).to_owned(), "max".to_owned())).collect()
        });
        let restored = if read == wanted { Restored::Yes } else { Restored::No };
        Ok(Restoration {
            restored,
            detail: format!("io.max for {} reads {}", target.device, render(&target.device, &read)),
        })
    }
}
