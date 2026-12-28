#[cfg(test)]
#[allow(dead_code)]
mod support;

use support::{sysora_home, text};

#[cfg(test)]
mod files {
    use std::fs;
    use std::path::PathBuf;

    pub fn golden(name: &str) -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
        fs::read_to_string(path).unwrap()
    }
}

use files::golden;

#[test]
fn the_dry_run_of_the_non_interactive_init_matches_the_golden_file() {
    let home = tempfile::tempdir().unwrap();
    let output = sysora_home(home.path(), &["init", "--non-interactive", "--dry-run"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let printed = text(&output.stdout).replace(&home.path().display().to_string(), "<home>");
    assert_eq!(printed, golden("init_dry_run.toml"));
}

#[test]
fn the_dry_run_with_options_matches_the_golden_file() {
    let home = tempfile::tempdir().unwrap();
    let output = sysora_home(
        home.path(),
        &[
            "init",
            "--non-interactive",
            "--dry-run",
            "--interval",
            "30s",
            "--sink",
            "both",
            "--sink-path",
            "/var/lib/sysora/records.jsonl",
            "--no-status",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let printed = text(&output.stdout).replace(&home.path().display().to_string(), "<home>");
    assert_eq!(printed, golden("init_dry_run_options.toml"));
}
