use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::Serialize;

const WRITE_FLAGS: [&str; 5] = ["O_WRONLY", "O_RDWR", "O_CREAT", "O_TRUNC", "O_APPEND"];
const ALWAYS_ALLOWED: [&str; 2] = ["/dev/null", "/dev/tty"];
const MAXIMUM_LISTED: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AuditReport {
    pub schema: u32,
    pub calls: usize,
    pub executed: Vec<String>,
    pub writes_outside: Vec<String>,
    pub writes_inside: usize,
    pub connects: Vec<String>,
    pub clean: bool,
}

fn strings(arguments: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut inside = false;
    let mut escaped = false;
    for character in arguments.chars() {
        if inside {
            if escaped {
                current.push(character);
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                found.push(std::mem::take(&mut current));
                inside = false;
            } else {
                current.push(character);
            }
        } else if character == '"' {
            inside = true;
        }
    }
    found
}

fn split(line: &str) -> Option<(&str, &str, &str)> {
    let body = line.trim_start();
    let body = match body.split_once(' ') {
        Some((pid, rest)) if pid.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => body,
    };
    let open = body.find('(')?;
    let name = &body[..open];
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let close = body.rfind(") = ")?;
    Some((name, &body[open + 1..close], &body[close + 4..]))
}

fn writes(name: &str, arguments: &str) -> Vec<String> {
    let paths = strings(arguments);
    match name {
        "openat" | "open" => {
            if WRITE_FLAGS.iter().any(|flag| arguments.contains(flag)) {
                paths.into_iter().take(1).collect()
            } else {
                Vec::new()
            }
        }
        "creat" | "mkdir" | "mkdirat" | "unlink" | "unlinkat" | "rename" | "renameat"
        | "renameat2" => paths,
        _ => Vec::new(),
    }
}

fn allowed(path: &str, roots: &[PathBuf]) -> bool {
    ALWAYS_ALLOWED.contains(&path)
        || roots.iter().any(|root| std::path::Path::new(path).starts_with(root))
}

pub fn analyze(log: &str, roots: &[PathBuf]) -> AuditReport {
    let mut calls = 0;
    let mut first_exec_seen = false;
    let mut executed = BTreeSet::new();
    let mut outside = BTreeSet::new();
    let mut connects = BTreeSet::new();
    let mut inside = 0;
    for line in log.lines() {
        let Some((name, arguments, result)) = split(line) else {
            continue;
        };
        calls += 1;
        let failed = result.starts_with('-');
        match name {
            "execve" | "execveat" => {
                if first_exec_seen && let Some(program) = strings(arguments).first() {
                    executed.insert(program.clone());
                }
                first_exec_seen = true;
            }
            "connect" if !failed || result.contains("EINPROGRESS") => {
                connects
                    .insert(arguments.split_once(", ").map_or(arguments, |pair| pair.1).to_owned());
            }
            _ => {
                for path in writes(name, arguments) {
                    if failed && !result.contains("EEXIST") {
                        continue;
                    }
                    if allowed(&path, roots) {
                        inside += 1;
                    } else {
                        outside.insert(path);
                    }
                }
            }
        }
    }
    let executed: Vec<String> = executed.into_iter().take(MAXIMUM_LISTED).collect();
    let writes_outside: Vec<String> = outside.into_iter().take(MAXIMUM_LISTED).collect();
    let clean = executed.is_empty() && writes_outside.is_empty();
    AuditReport {
        schema: 1,
        calls,
        executed,
        writes_outside,
        writes_inside: inside,
        connects: connects.into_iter().take(MAXIMUM_LISTED).collect(),
        clean,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::analyze;

    const LOG: &str = r#"100 execve("/usr/bin/sysora", ["sysora", "run"], 0x7ffe /* 20 vars */) = 0
100 openat(AT_FDCWD, "/proc/stat", O_RDONLY|O_CLOEXEC) = 3
100 openat(AT_FDCWD, "/work/trace.jsonl", O_WRONLY|O_CREAT|O_APPEND|O_CLOEXEC, 0666) = 4
101 openat(AT_FDCWD, "/etc/leak", O_WRONLY|O_CREAT|O_TRUNC, 0644) = 5
101 openat(AT_FDCWD, "/nope/x", O_WRONLY|O_CREAT, 0644) = -1 ENOENT (No such file or directory)
101 openat(AT_FDCWD, "/dev/null", O_RDWR) = 6
102 execve("/bin/sh", ["sh", "-c", "x"], 0x7ffe) = 0
102 connect(7, {sa_family=AF_UNIX, sun_path="/run/docker.sock"}, 110) = -1 ENOENT (No such file or directory)
102 connect(8, {sa_family=AF_INET, sin_port=htons(80), sin_addr=inet_addr("192.0.2.1")}, 16) = 0
102 rename("/work/a", "/tmp/b") = 0
102 unlink("/work/old") = 0
"#;

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from("/work")]
    }

    #[test]
    fn a_program_executed_after_the_agent_is_reported() {
        let report = analyze(LOG, &roots());
        assert_eq!(report.executed, ["/bin/sh"]);
        assert!(!report.clean);
    }

    #[test]
    fn writes_are_split_into_inside_and_outside_the_allowed_roots() {
        let report = analyze(LOG, &roots());
        assert_eq!(report.writes_outside, ["/etc/leak", "/tmp/b"]);
        assert_eq!(report.writes_inside, 4);
    }

    #[test]
    fn a_failed_open_is_not_a_write_and_reads_are_ignored() {
        let report = analyze(LOG, &roots());
        assert!(
            !report.writes_outside.iter().any(|path| path == "/nope/x" || path == "/proc/stat")
        );
    }

    #[test]
    fn only_connects_that_did_not_fail_are_listed() {
        let report = analyze(LOG, &roots());
        assert_eq!(report.connects.len(), 1);
        assert!(report.connects[0].contains("192.0.2.1"));
    }

    #[test]
    fn a_quiet_run_is_clean() {
        let quiet = "1 execve(\"/usr/bin/sysora\", [\"sysora\"], 0x1) = 0\n1 openat(AT_FDCWD, \"/proc/stat\", O_RDONLY) = 3\n1 openat(AT_FDCWD, \"/work/t\", O_WRONLY|O_CREAT, 0600) = 4\n";
        assert!(analyze(quiet, &roots()).clean);
        assert_eq!(analyze("", &roots()).calls, 0);
        assert!(analyze("not strace output at all\n\n", &roots()).clean);
    }
}
