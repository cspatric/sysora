use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_code::{
    ApplyAction, ApplyOptions, Patch, PatchError, PatchLimits, RootError, apply_patch, parse_patch,
};
use sysora_tool::{
    Capability, Descriptor, EvidenceRef, Execution, ObjectSchema, RiskClass, Schema, Scope,
    Sensitivity, Tool, ToolError, ToolOutput,
};

use super::{
    CHUNK_BYTES, PATH_BYTES, Shared, Spec, absolute, descriptor, split_chunks, text_argument,
    to_count,
};
use crate::review::{Severity, changes_mode, is_protected_path, review, review_diff};
use crate::role::{
    CAPABILITY_MODE, CAPABILITY_PROTECTED, CAPABILITY_READ, CAPABILITY_WRITE, TOOL_DIFF_SHOW,
    TOOL_PATCH_APPLY,
};
use crate::util::clip;

pub const MAX_PATCH_TEXT: usize = 8_000;
const MAX_TOOL_FILES: usize = 20;
const MAX_OFFSET: usize = 200;
const SHOWN_CHUNKS: usize = 8;

pub fn tool_limits() -> PatchLimits {
    PatchLimits {
        max_patch_bytes: 16 * 1024,
        max_files: MAX_TOOL_FILES,
        max_hunks_per_file: 50,
        max_total_lines: 2_000,
        ..PatchLimits::default()
    }
}

fn parse_argument(arguments: &Value) -> Result<Patch, ToolError> {
    let text = text_argument(arguments, "patch")?;
    if text.trim().is_empty() {
        return Err(ToolError::Invalid("the patch is empty".to_owned()));
    }
    parse_patch(text.as_bytes(), &tool_limits()).map_err(|error| {
        ToolError::Invalid(clip(&format!("the patch cannot be parsed: {error}"), 300))
    })
}

fn required_capabilities(patch: &Patch) -> Vec<Capability> {
    let mut capabilities = Vec::new();
    for path in patch.touched_paths() {
        capabilities.push(Capability::new(CAPABILITY_WRITE, Scope::path_prefix(&absolute(path))));
        if is_protected_path(path) {
            capabilities
                .push(Capability::new(CAPABILITY_PROTECTED, Scope::path_prefix(&absolute(path))));
        }
    }
    if patch.files.iter().any(changes_mode) {
        capabilities.push(Capability::any(CAPABILITY_MODE));
    }
    capabilities
}

fn action_label(action: &ApplyAction) -> &'static str {
    match action {
        ApplyAction::Created => "created",
        ApplyAction::Modified => "modified",
        ApplyAction::Deleted => "deleted",
        ApplyAction::Renamed { .. } => "renamed",
    }
}

fn apply_error(error: PatchError) -> ToolError {
    match error {
        PatchError::Root(RootError::Symlink { .. }) => {
            ToolError::Denied("the path goes through a symbolic link".to_owned())
        }
        PatchError::RollbackFailed { .. } => ToolError::Failed(clip(&error.to_string(), 200)),
        PatchError::Root(other) => ToolError::Denied(clip(&other.to_string(), 200)),
        other => ToolError::Invalid(clip(&other.to_string(), 300)),
    }
}

#[derive(Debug)]
pub struct PatchApply {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl PatchApply {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_PATCH_APPLY,
            description: "Applies one unified diff of at most 8000 characters to the working copy, with paths relative to the repository root and exact context lines. The whole diff applies or nothing changes. Changes to test, build, dependency and CI files, to executable bits and to secrets are refused unless the operator allowed them.",
            risk: RiskClass::WriteWorkspace,
            cost: 5,
            sensitivity: Sensitivity::Restricted,
            kinds: &[CAPABILITY_WRITE],
            max_output_bytes: 16 * 1024,
            timeout: Duration::from_secs(30),
            reversible: true,
        };
        let input = ObjectSchema::new().required(
            "patch",
            Schema::text(MAX_PATCH_TEXT),
            "a unified diff such as the output of git diff, with --- a/path and +++ b/path headers",
        );
        let applied = ObjectSchema::new()
            .required("path", Schema::text(PATH_BYTES), "the file")
            .required("action", Schema::text(16), "created, modified, deleted or renamed")
            .required("hunks", Schema::integer(Some(0), None), "how many hunks were applied");
        let output = ObjectSchema::new()
            .required(
                "applied",
                Schema::list(Schema::object(applied), MAX_TOOL_FILES),
                "the files changed by this call",
            )
            .required("diff", Schema::text(24), "the reference of the whole change so far, to cite")
            .required(
                "files_changed",
                Schema::integer(Some(0), None),
                "files that differ from the original",
            )
            .required("added_lines", Schema::integer(Some(0), None), "lines added in all")
            .required("removed_lines", Schema::integer(Some(0), None), "lines removed in all")
            .required(
                "warnings",
                Schema::list(Schema::text(320), 20),
                "review findings that do not block the change",
            );
        descriptor(&spec, input, output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }

    fn check_grants(execution: &Execution<'_>, patch: &Patch) -> Result<(), ToolError> {
        for path in patch.touched_paths() {
            let place = absolute(path);
            if !execution.handle.permits_path(CAPABILITY_WRITE, &place) {
                return Err(ToolError::Denied(format!("the grant does not allow writing {place}")));
            }
            if is_protected_path(path)
                && !execution.handle.permits_path(CAPABILITY_PROTECTED, &place)
            {
                return Err(ToolError::Denied(format!(
                    "{place} is a build, dependency or CI file and the grant does not allow changing it"
                )));
            }
        }
        if patch.files.iter().any(changes_mode) && !execution.handle.holds(CAPABILITY_MODE) {
            return Err(ToolError::Denied(
                "the grant does not allow changing executable bits".to_owned(),
            ));
        }
        Ok(())
    }
}

impl Tool for PatchApply {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        Ok(required_capabilities(&parse_argument(arguments)?))
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let patch = parse_argument(execution.arguments)?;
        Self::check_grants(execution, &patch)?;
        let incoming = review(&patch, None, &self.shared.review);
        let blocking = incoming.blocking();
        if !blocking.is_empty() {
            let reasons: Vec<String> =
                blocking.iter().take(5).map(|found| found.describe()).collect();
            return Err(ToolError::Denied(clip(
                &format!("the review refuses this patch: {}", reasons.join("; ")),
                500,
            )));
        }
        if execution.handle.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let _edits = self.shared.edit_guard();
        let options = ApplyOptions {
            dry_run: false,
            reverse: false,
            max_offset: MAX_OFFSET,
            limits: tool_limits(),
        };
        let report =
            apply_patch(&patch, self.shared.workspace.tree(), &options).map_err(apply_error)?;
        let diff =
            self.shared.diff().map_err(|error| ToolError::Failed(clip(&error.to_string(), 200)))?;
        let applied: Vec<Value> = report
            .files
            .iter()
            .map(|file| {
                json!({
                    "path": file.path.as_str(),
                    "action": action_label(&file.action),
                    "hunks": to_count(file.hunks),
                })
            })
            .collect();
        let warnings: Vec<String> = incoming
            .findings
            .iter()
            .filter(|found| found.severity == Severity::Warn)
            .take(20)
            .map(|found| self.shared.safe(&found.describe(), 320))
            .collect();
        Ok(ToolOutput::new(json!({
            "applied": applied,
            "diff": diff.reference(),
            "files_changed": to_count(diff.files.len()),
            "added_lines": to_count(diff.added_lines()),
            "removed_lines": to_count(diff.removed_lines()),
            "warnings": warnings,
        }))
        .citing(EvidenceRef::new("diff", diff.short())))
    }
}

#[derive(Debug)]
pub struct DiffShow {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl DiffShow {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_DIFF_SHOW,
            description: "Shows the whole change made to the working copy so far as one unified diff, the files it touches and what the deterministic review rules say about it. Cite the diff reference it returns when you finish.",
            risk: RiskClass::Read,
            cost: 2,
            sensitivity: Sensitivity::Restricted,
            kinds: &[CAPABILITY_READ],
            max_output_bytes: 96 * 1024,
            timeout: Duration::from_secs(20),
            reversible: false,
        };
        let file = ObjectSchema::new()
            .required("path", Schema::text(PATH_BYTES), "the file")
            .required("change", Schema::text(16), "added, modified or deleted")
            .required("added_lines", Schema::integer(Some(0), None), "lines added")
            .required("removed_lines", Schema::integer(Some(0), None), "lines removed");
        let finding = ObjectSchema::new()
            .required("severity", Schema::text(8), "block or warn")
            .required("finding", Schema::text(400), "what the rule found");
        let output = ObjectSchema::new()
            .required("diff", Schema::text(24), "the reference of this change, to cite")
            .required(
                "files",
                Schema::list(Schema::object(file), 100),
                "the files that differ from the original",
            )
            .required("review", Schema::list(Schema::object(finding), 50), "the review findings")
            .required(
                "patch",
                Schema::list(Schema::text(CHUNK_BYTES), SHOWN_CHUNKS),
                "the unified diff in pieces, in order",
            )
            .required(
                "patch_truncated",
                Schema::boolean(),
                "whether the diff is longer than what is shown",
            );
        descriptor(&spec, ObjectSchema::new(), output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for DiffShow {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, _arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        Ok(vec![Capability::new(CAPABILITY_READ, Scope::path_prefix("/"))])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        if !execution.handle.permits_path(CAPABILITY_READ, "/") {
            return Err(ToolError::Denied(
                "the grant does not allow reading the working copy".to_owned(),
            ));
        }
        let _edits = self.shared.edit_guard();
        let diff =
            self.shared.diff().map_err(|error| ToolError::Failed(clip(&error.to_string(), 200)))?;
        let found = review_diff(&diff, &self.shared.patch_limits, &self.shared.review)
            .map_err(|error| ToolError::Failed(clip(&error.to_string(), 200)))?;
        let files: Vec<Value> = diff
            .files
            .iter()
            .take(100)
            .map(|file| {
                json!({
                    "path": file.path,
                    "change": format!("{:?}", file.change).to_lowercase(),
                    "added_lines": to_count(file.added_lines),
                    "removed_lines": to_count(file.removed_lines),
                })
            })
            .collect();
        let mut findings: Vec<Value> = found
            .findings
            .iter()
            .take(50)
            .map(|item| {
                json!({
                    "severity": item.severity.label(),
                    "finding": self.shared.safe(&item.describe(), 400),
                })
            })
            .collect();
        for note in diff.unsupported.iter().take(50 - findings.len().min(50)) {
            findings.push(json!({ "severity": "block", "finding": self.shared.safe(note, 400) }));
        }
        let text = self.shared.safe(&diff.patch_text(), 2 * 1024 * 1024);
        let (chunks, truncated) = split_chunks(&text, CHUNK_BYTES - 16, SHOWN_CHUNKS);
        Ok(ToolOutput::new(json!({
            "diff": diff.reference(),
            "files": files,
            "review": findings,
            "patch": chunks,
            "patch_truncated": truncated,
        }))
        .citing(EvidenceRef::new("diff", diff.short())))
    }
}
