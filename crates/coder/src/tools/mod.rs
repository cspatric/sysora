mod patching;
mod reading;
mod running;
#[cfg(test)]
mod tool_tests;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use sysora_code::{PatchLimits, RelativePath};
use sysora_redact::Redactor;
use sysora_tool::{
    Admission, Capability, Cost, Descriptor, EvidenceRef, ObjectSchema, Origin, Provenance,
    Registry, RiskClass, Schema, Sensitivity, ToolError, ToolOutput,
};

use crate::error::CoderError;
use crate::review::ReviewOptions;
use crate::source::Source;
use crate::testplan::TestPlan;
use crate::testrun::{RunStatus, TestExecutor};
use crate::treediff::{TreeDiff, diff_trees};
use crate::util::clean;
use crate::workspace::Workspace;

pub use patching::{DiffShow, PatchApply};
pub use reading::{Blame, Outline, ReadFile, Search, Symbols};
pub use running::{TestsList, TestsRun};

pub const PATH_BYTES: usize = 300;
pub const CHUNK_BYTES: usize = 8_000;
pub const READ_LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RunRecord {
    pub number: u32,
    pub command_id: String,
    pub status: RunStatus,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub failing: Vec<String>,
    pub duration_ms: u64,
    pub reason: Option<String>,
}

#[derive(Debug)]
pub struct SharedParts {
    pub workspace: Workspace,
    pub source: Source,
    pub plan: TestPlan,
    pub executor: Arc<dyn TestExecutor>,
    pub review: ReviewOptions,
    pub seed: u64,
    pub max_runs: u32,
}

#[derive(Debug)]
pub struct Shared {
    pub workspace: Workspace,
    pub source: Source,
    pub plan: TestPlan,
    pub executor: Arc<dyn TestExecutor>,
    pub redactor: Redactor,
    pub review: ReviewOptions,
    pub patch_limits: PatchLimits,
    pub seed: u64,
    pub max_runs: u32,
    runs: Mutex<Vec<RunRecord>>,
    edits: Mutex<()>,
}

impl Shared {
    pub fn new(parts: SharedParts) -> Self {
        Self {
            workspace: parts.workspace,
            source: parts.source,
            plan: parts.plan,
            executor: parts.executor,
            redactor: Redactor::default(),
            review: parts.review,
            patch_limits: PatchLimits::default(),
            seed: parts.seed,
            max_runs: parts.max_runs,
            runs: Mutex::new(Vec::new()),
            edits: Mutex::new(()),
        }
    }

    pub fn diff(&self) -> Result<TreeDiff, CoderError> {
        diff_trees(
            self.workspace.base_root(),
            self.workspace.tree(),
            &self.patch_limits,
            self.workspace.limits(),
        )
    }

    pub fn runs(&self) -> Vec<RunRecord> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn runs_guard(&self) -> MutexGuard<'_, Vec<RunRecord>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn edit_guard(&self) -> MutexGuard<'_, ()> {
        self.edits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn safe(&self, text: &str, limit: usize) -> String {
        let redacted = self.redactor.redact(text);
        clean(&redacted.text, limit)
    }
}

pub fn registry(shared: &Arc<Shared>) -> Result<Registry, CoderError> {
    let registry = Registry::new();
    let refuse = |error: sysora_tool::RegistryError| CoderError::Session(error.to_string());
    let tools: Vec<Arc<dyn sysora_tool::Tool>> = vec![
        Arc::new(ReadFile::new(Arc::clone(shared))),
        Arc::new(Search::new(Arc::clone(shared))),
        Arc::new(Symbols::new(Arc::clone(shared))),
        Arc::new(Outline::new(Arc::clone(shared))),
        Arc::new(Blame::new(Arc::clone(shared))),
        Arc::new(TestsList::new(Arc::clone(shared))),
        Arc::new(TestsRun::new(Arc::clone(shared))),
        Arc::new(PatchApply::new(Arc::clone(shared))),
        Arc::new(DiffShow::new(Arc::clone(shared))),
    ];
    for tool in tools {
        registry.register(tool, Admission::Builtin).map_err(refuse)?;
    }
    Ok(registry)
}

pub fn descriptors() -> Vec<Descriptor> {
    vec![
        ReadFile::describe(),
        Search::describe(),
        Symbols::describe(),
        Outline::describe(),
        Blame::describe(),
        TestsList::describe(),
        TestsRun::describe(),
        PatchApply::describe(),
        DiffShow::describe(),
    ]
}

struct Spec<'a> {
    name: &'a str,
    description: &'a str,
    risk: RiskClass,
    cost: u32,
    sensitivity: Sensitivity,
    kinds: &'a [&'a str],
    max_output_bytes: usize,
    timeout: Duration,
    reversible: bool,
}

fn descriptor(spec: &Spec<'_>, input: ObjectSchema, output: ObjectSchema) -> Descriptor {
    let names: Vec<String> =
        input.properties().iter().map(|property| property.name.clone()).collect();
    let input = names
        .iter()
        .fold(input, |schema, name| schema.with_provenance(name, Provenance::Untrusted));
    Descriptor {
        name: spec.name.to_owned(),
        description: spec.description.to_owned(),
        risk: spec.risk,
        cost: Cost::new(spec.cost),
        input: Schema::object(input),
        output: Schema::object(output),
        output_sensitivity: spec.sensitivity,
        idempotent: !spec.risk.changes_state(),
        reversible: spec.reversible,
        capability_kinds: spec.kinds.iter().map(|kind| (*kind).to_owned()).collect(),
        max_output_bytes: spec.max_output_bytes,
        timeout: spec.timeout,
        origin: Origin::Builtin,
    }
}

fn text_argument<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, ToolError> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::Invalid(format!("{name} is required and must be text")))
}

fn number_argument(arguments: &Value, name: &str) -> Option<u64> {
    arguments.get(name).and_then(Value::as_u64)
}

fn relative(text: &str) -> Result<RelativePath, ToolError> {
    RelativePath::parse(text).map_err(|error| {
        ToolError::Invalid(format!(
            "{} is not a path relative to the repository root: {error}",
            crate::util::clip(text, 80)
        ))
    })
}

fn absolute(path: &RelativePath) -> String {
    format!("/{}", path.as_str())
}

fn read_capability(path: Option<&RelativePath>) -> Capability {
    let scope = match path {
        Some(found) => sysora_tool::Scope::path_prefix(&absolute(found)),
        None => sysora_tool::Scope::path_prefix("/"),
    };
    Capability::new(crate::role::CAPABILITY_READ, scope)
}

fn optional_prefix(arguments: &Value) -> Result<Option<RelativePath>, ToolError> {
    match arguments.get("path_prefix").and_then(Value::as_str) {
        Some(text) if !text.is_empty() => relative(text).map(Some),
        _ => Ok(None),
    }
}

fn cite_file(output: ToolOutput, path: &str) -> ToolOutput {
    let plain = path.len() <= 120 && !path.chars().any(char::is_control);
    if plain && !output.evidence.iter().any(|held| held.kind == "file" && held.id == path) {
        output.citing(EvidenceRef::new("file", path))
    } else {
        output
    }
}

fn to_count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

fn split_chunks(text: &str, size: usize, max_chunks: usize) -> (Vec<String>, bool) {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < text.len() {
        if chunks.len() >= max_chunks {
            return (chunks, true);
        }
        let mut end = (start + size).min(text.len());
        while end < text.len() && !text.is_char_boundary(end) {
            end -= 1;
        }
        chunks.push(text[start..end].to_owned());
        start = end;
    }
    (chunks, false)
}
