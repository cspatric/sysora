use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sysora_cognition::{CaseFile, MAX_CASE_BYTES};

const PREFIX: &str = "case-";
const SUFFIX: &str = ".json";
const MAX_LISTED: usize = 1_000;

fn safe(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(96)
        .collect()
}

fn owned(name: &str) -> bool {
    name.starts_with(PREFIX) && name.ends_with(SUFFIX)
}

fn listing(directory: &Path) -> Vec<(std::time::SystemTime, PathBuf)> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .take(MAX_LISTED)
        .filter(|entry| entry.file_name().to_str().is_some_and(owned))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    files.sort();
    files
}

pub fn write(directory: &Path, case: &CaseFile, keep: usize) -> io::Result<PathBuf> {
    let text = case.to_json().map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::create_dir_all(directory)?;
    let existing = listing(directory).len();
    let name = format!("{PREFIX}{}-{existing}{SUFFIX}", safe(&case.id));
    let path = directory.join(&name);
    let temporary = directory.join(format!(".{name}.tmp"));
    fs::write(&temporary, text)?;
    fs::rename(&temporary, &path)?;
    let files = listing(directory);
    for (_, stale) in files.iter().take(files.len().saturating_sub(keep)) {
        let _ = fs::remove_file(stale);
    }
    Ok(path)
}

pub fn summaries(directory: &Path, incident: &str) -> Vec<String> {
    let wanted = format!("{PREFIX}{}-", safe(incident));
    listing(directory)
        .into_iter()
        .filter(|(_, path)| {
            path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&wanted))
        })
        .take(20)
        .filter_map(|(_, path)| {
            let text = fs::read_to_string(path).ok().filter(|t| t.len() <= MAX_CASE_BYTES)?;
            CaseFile::from_json(&text)
                .ok()
                .map(|case| format!("{} [{}]", case.summary(), case.policy))
        })
        .collect()
}

pub fn latest(directory: &Path, incident: &str) -> Option<CaseFile> {
    let wanted = format!("{PREFIX}{}-", safe(incident));
    listing(directory)
        .into_iter()
        .rev()
        .filter(|(_, path)| {
            path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&wanted))
        })
        .find_map(|(_, path)| {
            let small = fs::metadata(&path)
                .is_ok_and(|meta| usize::try_from(meta.len()).is_ok_and(|n| n <= MAX_CASE_BYTES));
            let text = fs::read_to_string(path).ok().filter(|_| small)?;
            CaseFile::from_json(&text).ok()
        })
}

#[cfg(test)]
mod tests {
    use sysora_cognition::{CASE_SCHEMA, CaseFile, MAX_CASE_BYTES, Mechanism, TABLE_VERSION};
    use sysora_telemetry::Timestamp;

    use super::{latest, summaries, write};

    fn case(id: &str) -> CaseFile {
        CaseFile {
            schema: CASE_SCHEMA,
            id: id.to_owned(),
            opened_at: Timestamp::from_unix_millis(1),
            trigger: "t".into(),
            policy: "p".into(),
            table_version: TABLE_VERSION,
            stop: None,
            leading: Mechanism::Undetermined,
            leading_belief: 0.5,
            hypotheses: Vec::new(),
            evidence: Vec::new(),
            probes: Vec::new(),
            cpu_micros: 0,
            wall_micros: 0,
            limitations: Vec::new(),
            scope: sysora_cognition::CaseScope::default(),
        }
    }

    #[test]
    fn case_files_are_written_found_by_incident_and_bounded_in_number() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..5 {
            write(dir.path(), &case(&format!("memory-{index}")), 3).unwrap();
        }
        let names = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(names, 3);
        assert_eq!(summaries(dir.path(), "memory-4").len(), 1);
        assert_eq!(summaries(dir.path(), "memory-0").len(), 0);
    }

    #[test]
    fn an_id_cannot_escape_the_directory_and_foreign_files_are_never_removed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keep.txt"), "x").unwrap();
        let path = write(dir.path(), &case("../../etc/passwd"), 1).unwrap();
        assert_eq!(path.parent().unwrap(), dir.path());
        write(dir.path(), &case("b"), 1).unwrap();
        assert!(dir.path().join("keep.txt").exists());
    }

    #[test]
    fn the_latest_case_of_an_incident_is_the_newest_readable_one() {
        let dir = tempfile::tempdir().unwrap();
        for belief in [0.2, 0.4, 0.6] {
            let mut first = case("memory-4");
            first.leading_belief = belief;
            write(dir.path(), &first, 10).unwrap();
        }
        write(dir.path(), &case("memory-5"), 10).unwrap();
        let newest = latest(dir.path(), "memory-4").unwrap();
        assert!((newest.leading_belief - 0.6).abs() < f64::EPSILON);
        assert!(latest(dir.path(), "memory-6").is_none());
        std::fs::write(dir.path().join("case-memory-4-9.json"), "{not json").unwrap();
        assert!(latest(dir.path(), "memory-4").is_some());
    }

    #[test]
    fn an_oversized_case_file_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let big = vec![b' '; MAX_CASE_BYTES + 1];
        std::fs::write(dir.path().join("case-big-0.json"), big).unwrap();
        assert!(latest(dir.path(), "big").is_none());
    }

    #[test]
    fn a_corrupt_case_file_is_skipped_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("case-x-0.json"), "{not json").unwrap();
        assert_eq!(summaries(dir.path(), "x").len(), 0);
    }
}
