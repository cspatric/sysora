use std::error::Error;
use std::path::PathBuf;

use sysora_coder::{
    ARM_NO_PATCH, ARM_REFERENCE, ARM_REVERT_LAST, RunSettings, SandboxExecutor, evaluate, generate,
};
use sysora_sandbox::HelperCommand;

type Check = Result<(), Box<dyn Error>>;

fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|file| file.is_file())
}

fn settings() -> Result<(RunSettings, Vec<String>), Box<dyn Error>> {
    let mut settings = RunSettings::default();
    let mut notes = Vec::new();
    settings.aliases.insert("python".to_owned(), "python3".to_owned());
    let mut path: Vec<PathBuf> = Vec::new();
    match find("node").and_then(|node| node.parent().map(std::path::Path::to_path_buf)) {
        Some(bin) => {
            if let Some(prefix) = bin.parent() {
                settings.extra_read_only.push(prefix.canonicalize()?);
            }
            path.push(bin);
        }
        None => notes.push("javascript: no node on PATH".to_owned()),
    }
    match find("cargo").and_then(|cargo| cargo.parent().map(std::path::Path::to_path_buf)) {
        Some(bin) => {
            for variable in ["CARGO_HOME", "RUSTUP_HOME"] {
                if let Some(value) = std::env::var_os(variable) {
                    let directory = PathBuf::from(&value);
                    settings.extra_read_only.push(directory.canonicalize()?);
                    settings
                        .env
                        .insert(variable.to_owned(), directory.to_string_lossy().into_owned());
                }
            }
            path.push(bin);
        }
        None => notes.push("rust: no cargo on PATH".to_owned()),
    }
    path.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    settings
        .env
        .insert("PATH".to_owned(), std::env::join_paths(&path)?.to_string_lossy().into_owned());
    Ok((settings, notes))
}

#[test]
fn the_baselines_run_for_real_in_the_sandbox_and_are_scored_by_hidden_tests() -> Check {
    let helper = HelperCommand::new(PathBuf::from(env!("CARGO_BIN_EXE_sysora-coder-helper")));
    let (settings, notes) = settings()?;
    let executor = SandboxExecutor::detect(helper, settings);
    if !executor.available() || find("python3").is_none() {
        println!("skipped: no namespace sandbox or no python3 on this host");
        return Ok(());
    }
    let directory = tempfile::tempdir()?;
    let scratch = tempfile::tempdir()?;
    let tasks = generate(&directory.path().join("tasks"))?;
    let evaluation = evaluate(&tasks, &executor, scratch.path(), 1)?;
    for note in &notes {
        println!("note: {note}");
    }
    println!("{}", evaluation.scorecard().render(&evaluation));
    for task in &evaluation.tasks {
        println!("{}: valid {} {:?}", task.id, task.valid, task.note);
    }
    let python: Vec<_> =
        evaluation.tasks.iter().filter(|task| task.id.starts_with("python")).collect();
    assert!(
        python.iter().all(|task| task.valid),
        "{:?}",
        python.iter().map(|task| &task.note).collect::<Vec<_>>()
    );
    for task in evaluation.tasks.iter().filter(|task| task.valid) {
        assert!(!task.arms[ARM_NO_PATCH].resolved(), "{}", task.id);
        assert!(task.arms[ARM_REFERENCE].resolved(), "{}", task.id);
        assert_eq!(
            task.arms[ARM_REVERT_LAST].resolved(),
            task.defect_in_last_commit,
            "{}: {:?}",
            task.id,
            task.arms[ARM_REVERT_LAST]
        );
    }
    Ok(())
}
