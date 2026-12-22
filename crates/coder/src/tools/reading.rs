use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_code::{
    BlameOptions, RootError, SearchOptions, SymbolSearchOptions, SyntaxLimits, outline_path,
    search_worktree, symbols_in_worktree,
};
use sysora_tool::{
    Capability, Descriptor, Execution, ObjectSchema, RiskClass, Schema, Sensitivity, Tool,
    ToolError, ToolOutput,
};

use super::{
    CHUNK_BYTES, PATH_BYTES, READ_LIMIT, Shared, Spec, absolute, cite_file, descriptor,
    number_argument, optional_prefix, read_capability, relative, text_argument,
};
use crate::role::{
    CAPABILITY_READ, TOOL_BLAME, TOOL_OUTLINE, TOOL_READ_FILE, TOOL_SEARCH, TOOL_SYMBOLS,
};
use crate::util::clip;

const MAX_LINE_NUMBER: i64 = 10_000_000;
const MAX_RESULTS: i64 = 50;
const MAX_CITED_FILES: usize = 5;

fn read_error(error: &RootError) -> ToolError {
    match error {
        RootError::TooLarge { .. } => {
            ToolError::Invalid("the file is larger than 1 MiB".to_owned())
        }
        other => ToolError::NotFound(clip(&other.to_string(), 160)),
    }
}

fn argument_line(arguments: &Value, name: &str) -> Option<usize> {
    number_argument(arguments, name)
        .map(|line| usize::try_from(line).unwrap_or(usize::MAX))
        .filter(|line| *line > 0)
}

fn path_property() -> Schema {
    Schema::text(PATH_BYTES)
}

fn denied(path: &str) -> ToolError {
    ToolError::Denied(format!("the grant does not allow reading {path}"))
}

#[derive(Debug)]
pub struct ReadFile {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl ReadFile {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_READ_FILE,
            description: "Reads a part of one text file of the working copy, with the changes made so far, up to about 8000 characters at a time. Use start_line and end_line to page through a long file.",
            risk: RiskClass::Read,
            cost: 1,
            sensitivity: Sensitivity::Restricted,
            kinds: &[CAPABILITY_READ],
            max_output_bytes: 16 * 1024,
            timeout: Duration::from_secs(10),
            reversible: false,
        };
        let input = ObjectSchema::new()
            .required("path", path_property(), "the path relative to the repository root")
            .optional(
                "start_line",
                Schema::integer(Some(1), Some(MAX_LINE_NUMBER)),
                "the first line, 1 by default",
            )
            .optional(
                "end_line",
                Schema::integer(Some(1), Some(MAX_LINE_NUMBER)),
                "the last line, the end of the file by default",
            );
        let output = ObjectSchema::new()
            .required("path", path_property(), "the path that was read")
            .required("start_line", Schema::integer(Some(0), None), "the first line returned")
            .required("end_line", Schema::integer(Some(0), None), "the last line returned")
            .required("total_lines", Schema::integer(Some(0), None), "the lines of the file")
            .required("truncated", Schema::boolean(), "whether more lines follow what was returned")
            .required("text", Schema::text(8 * 1024), "the lines, without numbers");
        descriptor(&spec, input, output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for ReadFile {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let path = relative(text_argument(arguments, "path")?)?;
        Ok(vec![read_capability(Some(&path))])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let path = relative(text_argument(execution.arguments, "path")?)?;
        if !execution.handle.permits_path(CAPABILITY_READ, &absolute(&path)) {
            return Err(denied(path.as_str()));
        }
        let bytes = self
            .shared
            .workspace
            .tree()
            .read_file(&path, READ_LIMIT)
            .map_err(|error| read_error(&error))?;
        if bytes.iter().take(8_000).any(|byte| *byte == 0) {
            return Err(ToolError::Invalid("the file is binary".to_owned()));
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        let start = argument_line(execution.arguments, "start_line").unwrap_or(1);
        let wanted_end = argument_line(execution.arguments, "end_line").unwrap_or(total).min(total);
        if total > 0 && start > total {
            return Err(ToolError::Invalid(format!("the file has {total} lines")));
        }
        if total > 0 && wanted_end < start {
            return Err(ToolError::Invalid("end_line is before start_line".to_owned()));
        }
        let mut chunk = String::new();
        let mut last = 0;
        if total > 0 {
            last = start - 1;
            for number in start..=wanted_end {
                let line = lines[number - 1];
                if chunk.len() + line.len() + 1 > CHUNK_BYTES {
                    if last < start {
                        chunk.push_str(&clip(line, CHUNK_BYTES - 1));
                        chunk.push('\n');
                        last = number;
                    }
                    break;
                }
                chunk.push_str(line);
                chunk.push('\n');
                last = number;
            }
        }
        let output = ToolOutput::new(json!({
            "path": path.as_str(),
            "start_line": if total == 0 { 0 } else { start },
            "end_line": last,
            "total_lines": total,
            "truncated": last < total,
            "text": self.shared.safe(&chunk, CHUNK_BYTES),
        }));
        Ok(cite_file(output, path.as_str()))
    }
}

#[derive(Debug)]
pub struct Search {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl Search {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_SEARCH,
            description: "Searches the text files of the working copy for a literal string, or for a regular expression when regex is true. Returns the file, the line and the matching line.",
            risk: RiskClass::Read,
            cost: 2,
            sensitivity: Sensitivity::Restricted,
            kinds: &[CAPABILITY_READ],
            max_output_bytes: 32 * 1024,
            timeout: Duration::from_secs(30),
            reversible: false,
        };
        let input = ObjectSchema::new()
            .required("query", Schema::text(200), "the text or the pattern to look for")
            .optional("regex", Schema::boolean(), "treat the query as a regular expression")
            .optional("path_prefix", path_property(), "only search under this directory or file")
            .optional(
                "max_results",
                Schema::integer(Some(1), Some(MAX_RESULTS)),
                "at most this many matches, 20 by default",
            );
        let found = ObjectSchema::new()
            .required("path", path_property(), "the file")
            .required("line", Schema::integer(Some(1), None), "the line number")
            .required("text", Schema::text(260), "the matching line");
        let output = ObjectSchema::new()
            .required("matches", Schema::list(Schema::object(found), 50), "the matches")
            .required("truncated", Schema::boolean(), "whether the search stopped before the end")
            .required("files_scanned", Schema::integer(Some(0), None), "how many files were read");
        descriptor(&spec, input, output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for Search {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let prefix = optional_prefix(arguments)?;
        Ok(vec![read_capability(prefix.as_ref())])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let query = text_argument(execution.arguments, "query")?;
        if query.is_empty() {
            return Err(ToolError::Invalid("query must not be empty".to_owned()));
        }
        let prefix = optional_prefix(execution.arguments)?;
        let scope = prefix.as_ref().map_or_else(|| "/".to_owned(), absolute);
        if !execution.handle.permits_path(CAPABILITY_READ, &scope) {
            return Err(denied(&scope));
        }
        let regex = execution.arguments.get("regex").and_then(Value::as_bool).unwrap_or(false);
        let limit = number_argument(execution.arguments, "max_results")
            .map_or(20, |count| usize::try_from(count).unwrap_or(20))
            .clamp(1, 50);
        let options = SearchOptions {
            literal: !regex,
            max_matches: limit,
            max_line_bytes: 240,
            path_prefix: prefix,
            time_budget: Some(Duration::from_secs(10)),
            ..SearchOptions::default()
        };
        let outcome = search_worktree(self.shared.workspace.tree(), query, &options)
            .map_err(|error| ToolError::Invalid(clip(&error.to_string(), 200)))?;
        let matches: Vec<Value> = outcome
            .matches
            .iter()
            .take(limit)
            .map(|found| {
                json!({
                    "path": found.path.as_str(),
                    "line": found.line,
                    "text": self.shared.safe(&found.text, 240),
                })
            })
            .collect();
        let truncated = outcome.truncated.is_some() || outcome.matches.len() > limit;
        let mut output = ToolOutput::new(json!({
            "matches": matches,
            "truncated": truncated,
            "files_scanned": outcome.files_scanned,
        }));
        for found in outcome.matches.iter().take(limit) {
            if output.evidence.len() >= MAX_CITED_FILES {
                break;
            }
            output = cite_file(output, found.path.as_str());
        }
        Ok(output)
    }
}

fn symbol_object(path: &str, symbol: &sysora_code::Symbol, shared: &Shared) -> Value {
    json!({
        "path": path,
        "name": shared.safe(&symbol.name, 100),
        "kind": symbol.kind.label(),
        "start_line": symbol.start_line,
        "end_line": symbol.end_line,
        "signature": shared.safe(&symbol.signature, 200),
    })
}

fn symbol_schema() -> ObjectSchema {
    ObjectSchema::new()
        .required("path", path_property(), "the file")
        .required("name", Schema::text(120), "the symbol name")
        .required("kind", Schema::text(16), "function, method, class, struct and so on")
        .required("start_line", Schema::integer(Some(0), None), "the first line")
        .required("end_line", Schema::integer(Some(0), None), "the last line")
        .required("signature", Schema::text(220), "the declaration line")
}

#[derive(Debug)]
pub struct Symbols {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl Symbols {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_SYMBOLS,
            description: "Finds definitions (functions, methods, classes, structs and so on) by a part of their name across the working copy, using a syntax parser for the supported languages.",
            risk: RiskClass::Read,
            cost: 3,
            sensitivity: Sensitivity::Restricted,
            kinds: &[CAPABILITY_READ],
            max_output_bytes: 32 * 1024,
            timeout: Duration::from_secs(30),
            reversible: false,
        };
        let input = ObjectSchema::new()
            .optional("name", Schema::text(100), "a part of the symbol name")
            .optional("path_prefix", path_property(), "only search under this directory or file")
            .optional(
                "max_results",
                Schema::integer(Some(1), Some(MAX_RESULTS)),
                "at most this many symbols, 20 by default",
            );
        let output = ObjectSchema::new()
            .required(
                "symbols",
                Schema::list(Schema::object(symbol_schema()), 50),
                "the definitions",
            )
            .required("truncated", Schema::boolean(), "whether the search stopped before the end");
        descriptor(&spec, input, output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for Symbols {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let prefix = optional_prefix(arguments)?;
        Ok(vec![read_capability(prefix.as_ref())])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let prefix = optional_prefix(execution.arguments)?;
        let scope = prefix.as_ref().map_or_else(|| "/".to_owned(), absolute);
        if !execution.handle.permits_path(CAPABILITY_READ, &scope) {
            return Err(denied(&scope));
        }
        let limit = number_argument(execution.arguments, "max_results")
            .map_or(20, |count| usize::try_from(count).unwrap_or(20))
            .clamp(1, 50);
        let name =
            execution.arguments.get("name").and_then(Value::as_str).filter(|text| !text.is_empty());
        let options = SymbolSearchOptions {
            name: name.map(str::to_owned),
            exact: false,
            path_prefix: prefix,
            max_results: limit + 1,
            budget: Duration::from_secs(15),
            ..SymbolSearchOptions::default()
        };
        let outcome = symbols_in_worktree(self.shared.workspace.tree(), &options)
            .map_err(|error| ToolError::Unavailable(clip(&error.to_string(), 200)))?;
        let symbols: Vec<Value> = outcome
            .symbols
            .iter()
            .take(limit)
            .map(|found| symbol_object(found.path.as_str(), &found.symbol, &self.shared))
            .collect();
        let mut output = ToolOutput::new(json!({
            "symbols": symbols,
            "truncated": outcome.truncated.is_some() || outcome.symbols.len() > limit,
        }));
        for found in outcome.symbols.iter().take(limit) {
            if output.evidence.len() >= MAX_CITED_FILES {
                break;
            }
            output = cite_file(output, found.path.as_str());
        }
        Ok(output)
    }
}

#[derive(Debug)]
pub struct Outline {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl Outline {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_OUTLINE,
            description: "Lists the definitions of one source file with their line ranges and signatures, so that you can see the structure before reading it.",
            risk: RiskClass::Read,
            cost: 1,
            sensitivity: Sensitivity::Restricted,
            kinds: &[CAPABILITY_READ],
            max_output_bytes: 48 * 1024,
            timeout: Duration::from_secs(10),
            reversible: false,
        };
        let input = ObjectSchema::new().required("path", path_property(), "the source file");
        let output = ObjectSchema::new()
            .required("language", Schema::text(16), "the detected language")
            .required(
                "symbols",
                Schema::list(Schema::object(symbol_schema()), 200),
                "the definitions in order",
            )
            .required("truncated", Schema::boolean(), "whether the list was cut")
            .required(
                "has_syntax_errors",
                Schema::boolean(),
                "whether the parser found syntax errors",
            );
        descriptor(&spec, input, output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for Outline {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let path = relative(text_argument(arguments, "path")?)?;
        Ok(vec![read_capability(Some(&path))])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let path = relative(text_argument(execution.arguments, "path")?)?;
        if !execution.handle.permits_path(CAPABILITY_READ, &absolute(&path)) {
            return Err(denied(path.as_str()));
        }
        let bytes = self
            .shared
            .workspace
            .tree()
            .read_file(&path, READ_LIMIT)
            .map_err(|error| read_error(&error))?;
        let outline = outline_path(&path, &bytes, &SyntaxLimits::default())
            .map_err(|error| ToolError::Unavailable(clip(&error.to_string(), 200)))?;
        let symbols: Vec<Value> = outline
            .symbols
            .iter()
            .take(200)
            .map(|symbol| symbol_object(path.as_str(), symbol, &self.shared))
            .collect();
        let output = ToolOutput::new(json!({
            "language": outline.language.name(),
            "symbols": symbols,
            "truncated": outline.truncated || outline.symbols.len() > 200,
            "has_syntax_errors": outline.has_syntax_errors,
        }));
        Ok(cite_file(output, path.as_str()))
    }
}

#[derive(Debug)]
pub struct Blame {
    descriptor: Descriptor,
    shared: Arc<Shared>,
}

impl Blame {
    pub fn describe() -> Descriptor {
        let spec = Spec {
            name: TOOL_BLAME,
            description: "Shows which commit last changed each line of a range of one file in the original repository (not the working copy), with the commit summary. Only available when the source is a Git repository.",
            risk: RiskClass::Read,
            cost: 3,
            sensitivity: Sensitivity::Identifying,
            kinds: &[CAPABILITY_READ],
            max_output_bytes: 48 * 1024,
            timeout: Duration::from_secs(20),
            reversible: false,
        };
        let input = ObjectSchema::new()
            .required("path", path_property(), "the file")
            .required(
                "start_line",
                Schema::integer(Some(1), Some(MAX_LINE_NUMBER)),
                "the first line",
            )
            .required(
                "end_line",
                Schema::integer(Some(1), Some(MAX_LINE_NUMBER)),
                "the last line, at most 200 lines after the first",
            );
        let line = ObjectSchema::new()
            .required("line", Schema::integer(Some(1), None), "the line number")
            .required("commit", Schema::text(16), "the short commit id")
            .required("summary", Schema::text(160), "the first line of the commit message");
        let output = ObjectSchema::new()
            .required("lines", Schema::list(Schema::object(line), 200), "the blame of each line")
            .required("complete", Schema::boolean(), "whether every line was attributed");
        descriptor(&spec, input, output)
    }

    pub fn new(shared: Arc<Shared>) -> Self {
        Self { descriptor: Self::describe(), shared }
    }
}

impl Tool for Blame {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let path = relative(text_argument(arguments, "path")?)?;
        Ok(vec![read_capability(Some(&path))])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let path = relative(text_argument(execution.arguments, "path")?)?;
        if !execution.handle.permits_path(CAPABILITY_READ, &absolute(&path)) {
            return Err(denied(path.as_str()));
        }
        let (Some(repository), Some(commit)) =
            (self.shared.source.repository(), self.shared.source.commit())
        else {
            return Err(ToolError::Unavailable(
                "the source is a plain directory without history".to_owned(),
            ));
        };
        let first = number_argument(execution.arguments, "start_line")
            .map_or(1, |line| usize::try_from(line).unwrap_or(1));
        let last = number_argument(execution.arguments, "end_line")
            .map_or(first, |line| usize::try_from(line).unwrap_or(first));
        if last < first || last - first >= 200 {
            return Err(ToolError::Invalid("the range must hold 1 to 200 lines".to_owned()));
        }
        let options = BlameOptions {
            line_range: Some((first, last)),
            time_budget: Some(Duration::from_secs(10)),
            ..BlameOptions::default()
        };
        let outcome = repository
            .blame(commit, &path, &options)
            .map_err(|error| ToolError::Unavailable(clip(&error.to_string(), 200)))?;
        let lines: Vec<Value> = outcome
            .lines
            .iter()
            .take(200)
            .map(|found| {
                let summary = found
                    .commit
                    .and_then(|id| outcome.commits.get(&id))
                    .map_or("", |info| info.summary.as_str());
                json!({
                    "line": found.line,
                    "commit": found.commit.map(|id| id.short()).unwrap_or_default(),
                    "summary": self.shared.safe(summary.lines().next().unwrap_or(""), 160),
                })
            })
            .collect();
        let output = ToolOutput::new(json!({
            "lines": lines,
            "complete": outcome.complete,
        }));
        Ok(cite_file(output, path.as_str()))
    }
}
