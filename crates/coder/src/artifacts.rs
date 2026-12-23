use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest as _, Sha256};
use sysora_redact::Redactor;

use crate::error::CoderError;
use crate::report::{ArtifactNames, REPORT_SCHEMA, Report};
use crate::util::hex;

pub const MAX_REPORT_BYTES: usize = 4 * 1024 * 1024;

pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn redact_value(redactor: &Redactor, value: &mut Value) {
    match value {
        Value::String(text) => {
            let redacted = redactor.redact(text);
            if redacted.text != *text {
                *text = redacted.text.into_owned();
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value(redactor, item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                redact_value(redactor, item);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

pub fn render_json(report: &Report, redactor: &Redactor) -> Result<Vec<u8>, CoderError> {
    let mut value = serde_json::to_value(report)
        .map_err(|error| CoderError::Artifacts(format!("the report cannot be encoded: {error}")))?;
    redact_value(redactor, &mut value);
    let mut bytes = serde_json::to_vec_pretty(&value)
        .map_err(|error| CoderError::Artifacts(format!("the report cannot be encoded: {error}")))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_REPORT_BYTES {
        return Err(CoderError::Artifacts("the report is larger than 4 MiB".to_owned()));
    }
    Ok(bytes)
}

fn resolved(directory: &Path) -> Result<PathBuf, CoderError> {
    let absolute = std::path::absolute(directory)
        .map_err(|error| CoderError::io("the output directory cannot be resolved", &error))?;
    let mut missing = Vec::new();
    let mut probe = absolute.clone();
    while !probe.exists() {
        let Some(name) = probe.file_name().map(std::ffi::OsStr::to_owned) else {
            return Err(CoderError::Artifacts(format!(
                "the output directory {} cannot be resolved",
                absolute.display()
            )));
        };
        missing.push(name);
        if !probe.pop() {
            break;
        }
    }
    let mut found = probe
        .canonicalize()
        .map_err(|error| CoderError::io("the output directory cannot be resolved", &error))?;
    found.extend(missing.iter().rev());
    Ok(found)
}

fn outside(directory: &Path, repository: &Path) -> Result<(), CoderError> {
    let root = repository
        .canonicalize()
        .map_err(|error| CoderError::io("the repository cannot be resolved", &error))?;
    let found = resolved(directory)?;
    if found.starts_with(&root) || root.starts_with(&found) {
        return Err(CoderError::Artifacts(
            "the output directory must neither lie inside nor contain the repository".to_owned(),
        ));
    }
    Ok(())
}

pub fn check_output_directory(directory: &Path, repository: &Path) -> Result<(), CoderError> {
    outside(directory, repository)
}

fn create_directory(directory: &Path) -> Result<(), CoderError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder
        .create(directory)
        .map_err(|error| CoderError::io("the output directory cannot be created", &error))
}

fn store(directory: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, CoderError> {
    let path = directory.join(name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(mut file) => {
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(|error| CoderError::io("an artifact cannot be written", &error))?;
            Ok(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let held = std::fs::read(&path)
                .map_err(|error| CoderError::io("an existing artifact cannot be read", &error))?;
            if held == bytes {
                Ok(path)
            } else {
                Err(CoderError::Artifacts(format!(
                    "{name} exists with different content, refusing to overwrite it"
                )))
            }
        }
        Err(error) => Err(CoderError::io("an artifact cannot be written", &error)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub directory: PathBuf,
    pub names: ArtifactNames,
}

pub fn write(
    report: &mut Report,
    patch: Option<&[u8]>,
    directory: &Path,
    repository: &Path,
    redactor: &Redactor,
) -> Result<Written, CoderError> {
    debug_assert_eq!(report.schema, REPORT_SCHEMA);
    outside(directory, repository)?;
    create_directory(directory)?;
    let mut names = ArtifactNames::default();
    if let Some(bytes) = patch {
        let name = format!("{}.patch", digest(bytes));
        store(directory, &name, bytes)?;
        if let Some(view) = report.patch.as_mut() {
            view.file = Some(name.clone());
        }
        names.patch = Some(name);
    }
    report.artifacts = ArtifactNames { patch: names.patch.clone(), report: None, summary: None };
    let json = render_json(report, redactor)?;
    let report_name = format!("{}.report.json", digest(&json));
    store(directory, &report_name, &json)?;
    let summary = redactor.redact(&report.render()).text.into_owned();
    let summary_name = format!("{}.summary.txt", digest(summary.as_bytes()));
    store(directory, &summary_name, summary.as_bytes())?;
    names.report = Some(report_name);
    names.summary = Some(summary_name);
    report.artifacts = names.clone();
    Ok(Written { directory: directory.to_path_buf(), names })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sysora_redact::Redactor;

    use super::{check_output_directory, digest, redact_value, write};
    use crate::report::sample::report;

    fn token() -> String {
        format!("{}{}", "ghp_", "0123456789abcdefghijklmnopqrstuvwxyz")
    }

    #[test]
    fn artifacts_are_named_by_the_hash_of_their_content_and_redacted() {
        let repository = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let mut found = report(&format!("the key {} was in the log", token()));
        let patch = b"--- a/src/a.txt\n+++ b/src/a.txt\n@@ -1 +1 @@\n-a\n+b\n";
        let written = write(
            &mut found,
            Some(patch),
            &output.path().join("out"),
            repository.path(),
            &Redactor::default(),
        )
        .unwrap();
        let patch_name = written.names.patch.clone().unwrap();
        assert_eq!(patch_name, format!("{}.patch", digest(patch)));
        let directory = output.path().join("out");
        assert_eq!(std::fs::read(directory.join(&patch_name)).unwrap(), patch);
        let report_name = written.names.report.clone().unwrap();
        let json = std::fs::read(directory.join(&report_name)).unwrap();
        assert_eq!(report_name, format!("{}.report.json", digest(&json)));
        let text = String::from_utf8(json).unwrap();
        assert!(!text.contains(&token()));
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["schema"], 1);
        assert_eq!(parsed["patch"]["file"], patch_name);
        assert_eq!(parsed["artifacts"]["patch"], patch_name);
        let summary =
            std::fs::read_to_string(directory.join(written.names.summary.unwrap())).unwrap();
        assert!(summary.contains("VERIFIED") && !summary.contains(&token()));
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private_and_a_rewrite_with_the_same_content_is_idempotent() {
        use std::os::unix::fs::PermissionsExt as _;
        let repository = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let directory = output.path().join("out");
        let redactor = Redactor::default();
        let mut first = report("same");
        let one =
            write(&mut first, Some(b"p\n"), &directory, repository.path(), &redactor).unwrap();
        let mut again = report("same");
        let two =
            write(&mut again, Some(b"p\n"), &directory, repository.path(), &redactor).unwrap();
        assert_eq!(one.names, two.names);
        let mode = std::fs::metadata(directory.join(one.names.patch.unwrap()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let folder = std::fs::metadata(&directory).unwrap().permissions().mode();
        assert_eq!(folder & 0o777, 0o700);
    }

    #[test]
    fn a_different_content_under_an_existing_name_is_never_overwritten() {
        let output = tempfile::tempdir().unwrap();
        let name = format!("{}.patch", digest(b"real\n"));
        std::fs::write(output.path().join(&name), b"planted\n").unwrap();
        let repository = tempfile::tempdir().unwrap();
        let mut found = report("x");
        let result = write(
            &mut found,
            Some(b"real\n"),
            output.path(),
            repository.path(),
            &Redactor::default(),
        );
        assert!(result.is_err());
        assert_eq!(std::fs::read(output.path().join(name)).unwrap(), b"planted\n");
    }

    #[test]
    fn the_output_directory_may_not_be_inside_or_around_the_repository() {
        let repository = tempfile::tempdir().unwrap();
        let inside = repository.path().join("out");
        let mut found = report("x");
        let redactor = Redactor::default();
        assert!(write(&mut found, None, &inside, repository.path(), &redactor).is_err());
        assert!(!inside.exists());
        let around = repository.path().parent().unwrap().to_path_buf();
        assert!(write(&mut found, None, &around, repository.path(), &redactor).is_err());
    }

    #[test]
    fn a_new_directory_next_to_the_repository_is_allowed_and_a_missing_one_inside_is_not() {
        let parent = tempfile::tempdir().unwrap();
        let repository = parent.path().join("project");
        std::fs::create_dir(&repository).unwrap();
        let sibling = parent.path().join("results").join("run-1");
        assert!(check_output_directory(&sibling, &repository).is_ok());
        let inside = repository.join("results").join("run-1");
        assert!(check_output_directory(&inside, &repository).is_err());
        let around = parent.path().join("nothing").join("..");
        assert!(check_output_directory(&around, &repository).is_err());
        assert!(!sibling.exists() && !inside.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leads_into_the_repository_does_not_hide_the_output_directory() {
        let parent = tempfile::tempdir().unwrap();
        let repository = parent.path().join("project");
        std::fs::create_dir(&repository).unwrap();
        let link = parent.path().join("elsewhere");
        std::os::unix::fs::symlink(&repository, &link).unwrap();
        assert!(check_output_directory(&link.join("results"), &repository).is_err());
    }

    #[test]
    fn redaction_reaches_every_string_in_nested_values() {
        let mut value = json!({"a": [{"b": format!("x {}", token())}], "n": 1, "t": true});
        redact_value(&Redactor::default(), &mut value);
        assert!(!value.to_string().contains(&token()));
        assert_eq!(value["n"], 1);
    }
}
