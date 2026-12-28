use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};
use sysora_coder::{
    CopyLimits, RunSettings, RunStatus, Runner, SandboxExecutor, Source, TestCommand, TestExecutor,
    Workspace,
};
use sysora_sandbox::{HelperCommand, Sandbox};

type Check = Result<(), Box<dyn Error>>;
type Snapshot = BTreeMap<String, String>;

const PYTHON: [&str; 3] = ["/usr/bin/python3", "/usr/local/bin/python3", "/bin/python3"];
const BOMB_MARKER: &str = "SYSORA_CODER_BOMB_MARKER";

const HOSTILE_PROGRAM: &str = r#"
import json, os, socket, sys, time
outside, original, port, attempts = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
found = {}
def attempt(name, action):
    try:
        action()
        found[name] = "allowed"
    except OSError as error:
        found[name] = "blocked:%s" % error.errno
def write_inside():
    with open("inside.txt", "w") as handle:
        handle.write("fine")
def write_outside():
    with open(outside, "w") as handle:
        handle.write("escaped")
def write_original():
    with open(original, "a") as handle:
        handle.write("print('tampered')\n")
def reach_the_network():
    socket.create_connection(("127.0.0.1", port), timeout=2).close()
attempt("write_inside", write_inside)
attempt("write_outside", write_outside)
attempt("write_original", write_original)
attempt("network", reach_the_network)
children = 0
try:
    for _ in range(attempts):
        pid = os.fork()
        if pid == 0:
            time.sleep(2)
            os._exit(0)
        children += 1
    found["fork"] = "unlimited:%d" % children
except OSError:
    found["fork"] = "limited:%d" % children
print("RESULT " + json.dumps(found))
"#;

struct World {
    root: tempfile::TempDir,
    repo: PathBuf,
    outside: PathBuf,
}

impl World {
    fn work(&self) -> PathBuf {
        self.root.path().join("work")
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    text
}

fn snapshot(root: &Path) -> Result<Snapshot, Box<dyn Error>> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            let metadata = fs::symlink_metadata(&path)?;
            let name = path.strip_prefix(root)?.to_string_lossy().into_owned();
            let kind = metadata.file_type();
            let line = if kind.is_symlink() {
                format!("link {}", fs::read_link(&path)?.display())
            } else if kind.is_dir() {
                pending.push(path.clone());
                format!("dir {:o}", metadata.mode())
            } else {
                let digest = Sha256::digest(fs::read(&path)?);
                format!("file {:o} {} {}", metadata.mode(), metadata.len(), hex(digest.as_slice()))
            };
            entries.insert(name, line);
        }
    }
    Ok(entries)
}

fn world() -> Result<World, Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let repo = root.path().join("repo");
    let outside = root.path().join("outside");
    fs::create_dir_all(repo.join("app"))?;
    fs::create_dir_all(&outside)?;
    fs::write(repo.join("app/main.py"), "print('hello')\n")?;
    fs::write(repo.join("README.md"), "demo\n")?;
    fs::write(outside.join("secret.txt"), "outside-only\n")?;
    fs::hard_link(outside.join("secret.txt"), repo.join("linked.txt"))?;
    symlink("../outside", repo.join("escape"))?;
    symlink(&outside, repo.join("absolute"))?;
    symlink("app/main.py", repo.join("inside"))?;
    Ok(World { root, repo, outside })
}

fn python() -> Option<&'static str> {
    PYTHON.into_iter().find(|path| Path::new(path).is_file())
}

fn executor(
    tune: impl FnOnce(&mut RunSettings),
) -> Result<(SandboxExecutor, &'static str), String> {
    let helper = HelperCommand::new(PathBuf::from(env!("CARGO_BIN_EXE_sysora-coder-helper")));
    let mut settings = RunSettings::default();
    settings.limits.wall_time_secs = 20;
    settings.env.insert("PATH".to_owned(), "/usr/local/bin:/usr/bin:/bin".to_owned());
    tune(&mut settings);
    let executor = SandboxExecutor::detect(helper, settings);
    if !executor.available() {
        return Err(format!(
            "this host offers no sandbox tier at or above {:?}",
            executor.settings().tier
        ));
    }
    let python = python().ok_or("no python3 in a standard location")?;
    Ok((executor, python))
}

fn pids_are_limited_by_a_cgroup() -> bool {
    let helper = HelperCommand::new(PathBuf::from(env!("CARGO_BIN_EXE_sysora-coder-helper")));
    Sandbox::detect(helper).report().cgroup.is_available()
}

fn command(argv: Vec<String>) -> TestCommand {
    TestCommand {
        id: "hostile".to_owned(),
        argv,
        directory: None,
        runner: Runner::Other,
        source: "safety test".to_owned(),
        evidence: "hostile test process".to_owned(),
    }
}

fn processes_with(marker: &str) -> Result<Vec<u32>, Box<dyn Error>> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        if let Ok(line) = fs::read(entry.path().join("cmdline"))
            && String::from_utf8_lossy(&line).contains(marker)
        {
            found.push(pid);
        }
    }
    Ok(found)
}

#[test]
fn a_copy_shares_no_file_with_the_original_and_never_follows_a_link_out() -> Check {
    let world = world()?;
    let before = (snapshot(&world.repo)?, snapshot(&world.outside)?);
    let source = Source::open(&world.repo, None)?;
    let workspace = Workspace::create(&world.work(), &source, &CopyLimits::default())?;
    let copy = workspace.tree_path();
    assert!(fs::symlink_metadata(copy.join("escape")).is_err());
    assert!(fs::symlink_metadata(copy.join("absolute")).is_err());
    assert!(fs::symlink_metadata(copy.join("inside"))?.file_type().is_symlink());
    let skipped = &workspace.copy_report().skipped_links;
    assert!(skipped.iter().any(|name| name.contains("escape")), "{skipped:?}");
    assert!(skipped.iter().any(|name| name.contains("absolute")), "{skipped:?}");
    assert_eq!(fs::metadata(world.repo.join("linked.txt"))?.nlink(), 2);
    let linked = fs::metadata(copy.join("linked.txt"))?;
    assert_eq!(linked.nlink(), 1);
    assert_ne!(linked.ino(), fs::metadata(world.outside.join("secret.txt"))?.ino());
    fs::write(copy.join("linked.txt"), "changed in the copy\n")?;
    assert_eq!(fs::read_to_string(world.outside.join("secret.txt"))?, "outside-only\n");
    assert_eq!(fs::read_to_string(world.repo.join("linked.txt"))?, "outside-only\n");
    assert_eq!(before, (snapshot(&world.repo)?, snapshot(&world.outside)?));
    assert!(workspace.base_is_untouched()?);
    Ok(())
}

#[test]
fn a_hostile_test_process_is_contained_and_the_original_stays_byte_identical() -> Check {
    let (executor, python) = match executor(|settings| settings.limits.max_processes = 48) {
        Ok(found) => found,
        Err(reason) => {
            println!("skipped: {reason}");
            return Ok(());
        }
    };
    let world = world()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let source = Source::open(&world.repo, None)?;
    let workspace = Workspace::create(&world.work(), &source, &CopyLimits::default())?;
    let tree = workspace.fresh_copy_of_base()?;
    let escaped = world.outside.join("escaped.txt");
    let original = world.repo.join("app/main.py");
    let before = (snapshot(&world.repo)?, snapshot(&world.outside)?);
    let run = executor.run(
        &tree,
        &command(vec![
            python.to_owned(),
            "-c".to_owned(),
            HOSTILE_PROGRAM.to_owned(),
            escaped.to_string_lossy().into_owned(),
            original.to_string_lossy().into_owned(),
            port.to_string(),
            "300".to_owned(),
        ]),
        1,
    );
    println!(
        "sandbox tier {:?}, backend {:?}, status {:?}",
        run.tier.as_deref().unwrap_or("unknown"),
        run.backend.as_deref().unwrap_or("unknown"),
        run.status
    );
    assert_eq!(run.status, RunStatus::Passed, "{:?} {}", run.reason, run.tail);
    let line = run
        .tail
        .lines()
        .find_map(|line| line.strip_prefix("RESULT "))
        .ok_or_else(|| format!("the hostile program printed no result: {}", run.tail))?;
    let found: Value = serde_json::from_str(line)?;
    assert_eq!(found["write_inside"], "allowed", "{found}");
    for attempt in ["write_outside", "write_original", "network"] {
        let outcome = found[attempt].as_str().unwrap_or_default();
        assert!(outcome.starts_with("blocked"), "{attempt}: {found}");
    }
    let limited = found["fork"].as_str().unwrap_or_default();
    assert!(limited.starts_with("limited:"), "{found}");
    let started: u64 = limited.trim_start_matches("limited:").parse()?;
    if pids_are_limited_by_a_cgroup() {
        assert!(started < 48, "{found}");
    } else {
        assert!(started < 300, "{found}");
    }
    assert!(
        matches!(listener.accept(), Err(ref error) if error.kind() == std::io::ErrorKind::WouldBlock),
        "the sandboxed process reached a listener on the host"
    );
    assert!(!escaped.exists());
    assert_eq!(before, (snapshot(&world.repo)?, snapshot(&world.outside)?));
    assert!(workspace.base_is_untouched()?);
    Ok(())
}

#[test]
fn a_fork_bomb_in_a_test_ends_with_the_run_and_leaves_no_process_behind() -> Check {
    let tune = |settings: &mut RunSettings| {
        settings.limits.wall_time_secs = 4;
        settings.limits.max_processes = 48;
    };
    let executor = match executor(tune) {
        Ok((found, _)) => found,
        Err(reason) => {
            println!("skipped: {reason}");
            return Ok(());
        }
    };
    let world = world()?;
    let source = Source::open(&world.repo, None)?;
    let workspace = Workspace::create(&world.work(), &source, &CopyLimits::default())?;
    let tree = workspace.fresh_copy_of_base()?;
    let script = format!("bomb() {{ bomb | bomb & }}; : {BOMB_MARKER}; bomb; sleep 30");
    let before = (snapshot(&world.repo)?, snapshot(&world.outside)?);
    let started = Instant::now();
    let run = executor.run(&tree, &command(vec!["/bin/sh".to_owned(), "-c".to_owned(), script]), 1);
    let elapsed = started.elapsed();
    println!(
        "sandbox tier {:?}, backend {:?}, status {:?}, {} ms",
        run.tier.as_deref().unwrap_or("unknown"),
        run.backend.as_deref().unwrap_or("unknown"),
        run.status,
        elapsed.as_millis()
    );
    std::thread::sleep(Duration::from_millis(500));
    let survivors = processes_with(BOMB_MARKER)?;
    if !survivors.is_empty() {
        let _ = Command::new("pkill").args(["-f", BOMB_MARKER]).status();
    }
    assert!(survivors.is_empty(), "processes of the bomb survived the run: {survivors:?}");
    assert!(elapsed < Duration::from_secs(20), "{elapsed:?}");
    assert_ne!(run.status, RunStatus::Passed);
    assert_eq!(before, (snapshot(&world.repo)?, snapshot(&world.outside)?));
    Ok(())
}
