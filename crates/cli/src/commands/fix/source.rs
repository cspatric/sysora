use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sysora_coder::{Incident, MAX_INCIDENT_BYTES};

use super::args::FixArgs;
use super::fail;
use crate::CliError;

const LIMIT: u64 = 4 * MAX_INCIDENT_BYTES as u64 + 1;
const DESCRIPTION_ID: &str = "description";
const STDIN_ID: &str = "standard-input";

fn parse(id: &str, bytes: &[u8], origin: &str) -> Result<Incident, CliError> {
    Incident::parse(id, bytes).map_err(|error| fail(format!("{origin}: {error}")))
}

fn read(origin: &str, source: impl Read) -> Result<Vec<u8>, CliError> {
    let mut bytes = Vec::new();
    source
        .take(LIMIT)
        .read_to_end(&mut bytes)
        .map_err(|error| fail(format!("cannot read {origin}: {}", error.kind())))?;
    Ok(bytes)
}

fn looks_like_a_path(argument: &str) -> bool {
    if argument.chars().any(char::is_whitespace) {
        return false;
    }
    argument.contains('/')
        || Path::new(argument)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn identifier(path: &Path) -> String {
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or(DESCRIPTION_ID);
    let cleaned: String = stem
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() { DESCRIPTION_ID.to_owned() } else { cleaned }
}

pub(super) fn load(args: &FixArgs) -> Result<Incident, CliError> {
    let Some(case) = args.case.as_deref() else {
        return Err(fail("a case file or a description of the defect is needed"));
    };
    if case == "-" {
        let bytes = read("standard input", io::stdin().lock())?;
        return parse(STDIN_ID, &bytes, "standard input");
    }
    let path = Path::new(case);
    if path.is_file() {
        let file = File::open(path)
            .map_err(|error| fail(format!("cannot read {}: {}", path.display(), error.kind())))?;
        let bytes = read(&path.display().to_string(), file)?;
        return parse(&identifier(path), &bytes, &path.display().to_string());
    }
    if looks_like_a_path(case) {
        return Err(fail(format!("{} is not a file", path.display())));
    }
    parse(DESCRIPTION_ID, case.as_bytes(), "the description")
}

#[cfg(test)]
mod tests {
    use super::{identifier, looks_like_a_path};
    use std::path::Path;

    #[test]
    fn paths_are_told_from_descriptions() {
        assert!(looks_like_a_path("cases/case-1.json"));
        assert!(looks_like_a_path("case.json"));
        assert!(!looks_like_a_path("the pool leaks connections under src/pool.rs"));
        assert!(!looks_like_a_path("leak"));
    }

    #[test]
    fn an_identifier_keeps_only_safe_characters() {
        assert_eq!(identifier(Path::new("/x/case-7_a b.json")), "case-7_a-b");
        assert_eq!(identifier(Path::new("/")), "description");
    }
}
