use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_code::{
    LogOptions, RelativePath, Repository, SearchOptions, WorkspaceRoot, search_worktree,
};

use super::{Access, ReadOnlyTool, ToolError};

const MAX_ID_BYTES: usize = 128;

fn text_argument<'a>(arguments: &'a Value, name: &str, limit: usize) -> Result<&'a str, ToolError> {
    let text = arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::InvalidArguments(format!("{name} must be a string")))?;
    if text.is_empty() || text.len() > limit || text.contains('\0') {
        return Err(ToolError::InvalidArguments(format!("{name} must be 1 to {limit} bytes")));
    }
    Ok(text)
}

fn count_argument(
    arguments: &Value,
    name: &str,
    default: usize,
    maximum: usize,
) -> Result<usize, ToolError> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => {
            let number = value
                .as_u64()
                .and_then(|number| usize::try_from(number).ok())
                .filter(|number| (1..=maximum).contains(number))
                .ok_or_else(|| {
                    ToolError::InvalidArguments(format!("{name} must be 1 to {maximum}"))
                })?;
            Ok(number)
        }
    }
}

fn path_argument(arguments: &Value, name: &str) -> Result<Option<RelativePath>, ToolError> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => RelativePath::parse(text)
            .map(Some)
            .map_err(|error| ToolError::InvalidArguments(format!("{name}: {error}"))),
        Some(_) => Err(ToolError::InvalidArguments(format!("{name} must be a string"))),
    }
}

pub trait IncidentSource: Send + Sync {
    fn list(&self, limit: usize) -> Result<Value, String>;
    fn case_file(&self, id: &str) -> Result<Value, String>;
}

pub struct IncidentsList(pub std::sync::Arc<dyn IncidentSource>);
pub struct CaseFile(pub std::sync::Arc<dyn IncidentSource>);

impl ReadOnlyTool for IncidentsList {
    fn name(&self) -> &'static str {
        "incidents.list"
    }

    fn description(&self) -> &'static str {
        "Lists recent incidents known to the agent, newest first."
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 50}}, "additionalProperties": false})
    }

    fn call(&self, arguments: &Value) -> Result<Value, ToolError> {
        let limit = count_argument(arguments, "limit", 20, 50)?;
        self.0.list(limit).map_err(ToolError::Failed)
    }
}

impl ReadOnlyTool for CaseFile {
    fn name(&self) -> &'static str {
        "incidents.case_file"
    }

    fn description(&self) -> &'static str {
        "Returns the case file of one incident: evidence, timeline and what is unknown."
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {"id": {"type": "string", "maxLength": 128}}, "required": ["id"], "additionalProperties": false})
    }

    fn call(&self, arguments: &Value) -> Result<Value, ToolError> {
        let id = text_argument(arguments, "id", MAX_ID_BYTES)?;
        if !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.:".contains(&byte)) {
            return Err(ToolError::InvalidArguments(
                "id has characters that are not allowed".to_owned(),
            ));
        }
        self.0.case_file(id).map_err(ToolError::Failed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeInfo {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeBudget {
    pub max_duration: Duration,
    pub max_output_bytes: usize,
}

pub trait ProbeRunner: Send + Sync {
    fn catalog(&self) -> Vec<ProbeInfo>;
    fn run(&self, name: &str, arguments: &Value, budget: &ProbeBudget) -> Result<Value, String>;
}

pub struct ProbesList(pub std::sync::Arc<dyn ProbeRunner>);
pub struct ProbesRun(pub std::sync::Arc<dyn ProbeRunner>, pub ProbeBudget);

impl ReadOnlyTool for ProbesList {
    fn name(&self) -> &'static str {
        "probes.list"
    }

    fn description(&self) -> &'static str {
        "Lists the read-only probes that can be run with a fixed budget."
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "additionalProperties": false})
    }

    fn call(&self, _: &Value) -> Result<Value, ToolError> {
        let probes: Vec<Value> = self
            .0
            .catalog()
            .into_iter()
            .map(|probe| json!({"name": probe.name, "description": probe.description}))
            .collect();
        Ok(json!({"probes": probes}))
    }
}

impl ReadOnlyTool for ProbesRun {
    fn name(&self) -> &'static str {
        "probes.run"
    }

    fn description(&self) -> &'static str {
        "Runs one cataloged read-only probe under a fixed time and output budget."
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {"name": {"type": "string", "maxLength": 128}, "arguments": {"type": "object"}}, "required": ["name"], "additionalProperties": false})
    }

    fn call(&self, arguments: &Value) -> Result<Value, ToolError> {
        let name = text_argument(arguments, "name", MAX_ID_BYTES)?;
        if !self.0.catalog().iter().any(|probe| probe.name == name) {
            return Err(ToolError::InvalidArguments(format!("{name} is not a cataloged probe")));
        }
        let inner = arguments.get("arguments").cloned().unwrap_or_else(|| json!({}));
        self.0.run(name, &inner, &self.1).map_err(ToolError::Failed)
    }
}

pub struct CodeSearch(pub PathBuf);
pub struct CodeLog(pub PathBuf);

impl ReadOnlyTool for CodeSearch {
    fn name(&self) -> &'static str {
        "code.search"
    }

    fn description(&self) -> &'static str {
        "Searches the text of the configured repository with a bounded regular expression."
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {"pattern": {"type": "string", "maxLength": 512}, "literal": {"type": "boolean"}, "path_prefix": {"type": "string"}, "max_matches": {"type": "integer", "minimum": 1, "maximum": 100}}, "required": ["pattern"], "additionalProperties": false})
    }

    fn call(&self, arguments: &Value) -> Result<Value, ToolError> {
        let pattern = text_argument(arguments, "pattern", 512)?;
        let options = SearchOptions {
            literal: arguments.get("literal").and_then(Value::as_bool).unwrap_or(false),
            max_matches: count_argument(arguments, "max_matches", 50, 100)?,
            path_prefix: path_argument(arguments, "path_prefix")?,
            time_budget: Some(Duration::from_secs(5)),
            ..SearchOptions::default()
        };
        let root =
            WorkspaceRoot::open(&self.0).map_err(|error| ToolError::Failed(error.to_string()))?;
        let outcome = search_worktree(&root, pattern, &options)
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        serde_json::to_value(outcome).map_err(|error| ToolError::Failed(error.to_string()))
    }
}

impl ReadOnlyTool for CodeLog {
    fn name(&self) -> &'static str {
        "code.log"
    }

    fn description(&self) -> &'static str {
        "Lists recent commits of the configured repository, optionally for one path."
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {"path": {"type": "string"}, "count": {"type": "integer", "minimum": 1, "maximum": 50}}, "additionalProperties": false})
    }

    fn call(&self, arguments: &Value) -> Result<Value, ToolError> {
        let options = LogOptions {
            max_count: count_argument(arguments, "count", 20, 50)?,
            path: path_argument(arguments, "path")?,
            time_budget: Some(Duration::from_secs(5)),
            ..LogOptions::default()
        };
        let repository =
            Repository::open(&self.0).map_err(|error| ToolError::Failed(error.to_string()))?;
        let head = repository
            .head_commit()
            .map_err(|error| ToolError::Failed(error.to_string()))?
            .ok_or_else(|| ToolError::Failed("the repository has no commits".to_owned()))?;
        let outcome = repository
            .log(&head, &options)
            .map_err(|error| ToolError::Failed(error.to_string()))?;
        serde_json::to_value(outcome).map_err(|error| ToolError::Failed(error.to_string()))
    }
}

pub(super) fn access_of(tool: &dyn ReadOnlyTool) -> Access {
    tool.access()
}

opaque_debug!(IncidentsList, CaseFile, ProbesList, ProbesRun, CodeSearch, CodeLog);
