use std::io::{BufRead, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use nix::sched::{CloneFlags, unshare};
use rustix::process::{Signal, set_parent_process_death_signal};

use crate::capture::{self, Finished, Spec};
use crate::confine::{self, FsRules};
use crate::protocol::{HelperReply, HelperRequest, Mode};
use crate::result::{Enforcement, HelperOutcome};
use crate::{bwrap, rootfs, seccomp};

const MAX_REQUEST_BYTES: usize = 512 * 1024;
const SYSTEM_READ: &[&str] =
    &["/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/proc"];
const HOST_READ_FILES: &[&str] = &[
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/localtime",
    "/etc/passwd",
    "/etc/group",
    "/etc/nsswitch.conf",
    "/etc/alternatives",
];
const DEVICE_FILES: &[&str] =
    &["/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom"];

pub fn count_user_processes() -> u64 {
    let uid = rustix::process::getuid().as_raw();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_string_lossy().bytes().all(|byte| byte.is_ascii_digit())
        })
        .filter(|entry| entry.metadata().is_ok_and(|metadata| metadata.uid() == uid))
        .map(|entry| {
            std::fs::read_dir(entry.path().join("task")).map_or(1, |tasks| tasks.count() as u64)
        })
        .sum()
}

fn reply(value: &HelperReply) {
    if let Ok(text) = serde_json::to_string(value) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{text}");
        let _ = out.flush();
    }
}

fn fail(stage: &str, message: impl Into<String>) -> ExitCode {
    reply(&HelperReply::Failed { stage: stage.to_owned(), message: message.into() });
    ExitCode::from(70)
}

fn read_request(text: &str) -> Result<HelperRequest, String> {
    if text.len() > MAX_REQUEST_BYTES {
        return Err("the request is too large".to_owned());
    }
    serde_json::from_str(text).map_err(|error| error.to_string())
}

fn payload_command(request: &HelperRequest) -> Command {
    let mut command = Command::new(&request.argv[0]);
    command.args(&request.argv[1..]).env_clear().envs(&request.settings.env);
    if request.mode == Mode::Process {
        command.current_dir(&request.workspace);
    }
    command
}

fn spec(request: &HelperRequest, stdin: Option<Vec<u8>>) -> Spec {
    Spec {
        wall: Duration::from_secs(request.settings.limits.wall_time_secs),
        max_output: request.settings.limits.max_output_bytes,
        stdin,
    }
}

fn outcome(finished: Finished, enforcement: Vec<Enforcement>) -> HelperOutcome {
    HelperOutcome {
        exit: finished.exit,
        duration_ms: u64::try_from(finished.duration.as_millis()).unwrap_or(u64::MAX),
        stdout: finished.stdout,
        stderr: finished.stderr,
        usage: finished.usage,
        enforcement,
    }
}

fn host_rules(request: &HelperRequest) -> FsRules {
    let mut read_exec: Vec<PathBuf> = SYSTEM_READ
        .iter()
        .filter(|path| **path != "/etc" && **path != "/proc")
        .chain(HOST_READ_FILES.iter())
        .map(PathBuf::from)
        .collect();
    read_exec.extend(request.settings.extra_read_only.iter().cloned());
    let mut read_write = vec![request.workspace.clone()];
    read_write.extend(request.private_tmp.iter().cloned());
    read_write.extend(DEVICE_FILES.iter().map(PathBuf::from));
    FsRules { read_exec, read_write }
}

fn root_rules(request: &HelperRequest) -> FsRules {
    let read_exec = SYSTEM_READ
        .iter()
        .map(PathBuf::from)
        .chain(request.settings.extra_read_only.iter().cloned())
        .collect();
    let read_write = ["/work", "/tmp", "/dev"].iter().map(PathBuf::from).collect();
    FsRules { read_exec, read_write }
}

fn confine_and_run(
    request: &HelperRequest,
    rules: &FsRules,
    mut report: Vec<Enforcement>,
) -> HelperOutcome {
    report.push(confine::apply_rlimits(&request.settings.limits, request.process_baseline));
    report.push(confine::apply_landlock(rules));
    report.push(confine::set_no_new_privs());
    report.push(confine::drop_capabilities());
    let _ = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
    report.push(seccomp::apply());
    report.push(Enforcement::enforced("process_group_kill"));
    let mut command = payload_command(request);
    if request.interactive {
        let error = command.exec();
        let _ = writeln!(std::io::stderr(), "cannot start the payload: {error}");
        std::process::exit(70);
    }
    outcome(capture::run(&mut command, &spec(request, None)), report)
}

fn unshare_namespaces() -> Result<(), String> {
    let uid = rustix::process::getuid().as_raw();
    let gid = rustix::process::getgid().as_raw();
    let flags = CloneFlags::CLONE_NEWUSER
        | CloneFlags::CLONE_NEWNS
        | CloneFlags::CLONE_NEWPID
        | CloneFlags::CLONE_NEWNET
        | CloneFlags::CLONE_NEWIPC
        | CloneFlags::CLONE_NEWUTS;
    unshare(flags).map_err(|error| format!("unshare: {error}"))?;
    for (file, content) in [
        ("/proc/self/setgroups", "deny\n".to_owned()),
        ("/proc/self/uid_map", format!("0 {uid} 1\n")),
        ("/proc/self/gid_map", format!("0 {gid} 1\n")),
    ] {
        std::fs::write(file, content).map_err(|error| format!("write {file}: {error}"))?;
    }
    Ok(())
}

fn stage_one(request: &HelperRequest, text: &str) -> ExitCode {
    let _ = set_parent_process_death_signal(Some(Signal::KILL));
    if request.wait_for_go {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
    }
    match request.mode {
        Mode::Process => {
            let outcome = confine_and_run(request, &host_rules(request), Vec::new());
            reply(&HelperReply::Completed { outcome: Box::new(outcome) });
            ExitCode::SUCCESS
        }
        Mode::Bubblewrap => bubblewrap(request),
        Mode::Namespaces => {
            if let Err(message) = unshare_namespaces() {
                return fail("namespaces", message);
            }
            let program = match std::env::current_exe() {
                Ok(program) => program,
                Err(error) => return fail("namespaces", error.to_string()),
            };
            let status = Command::new(program)
                .arg("stage2")
                .arg(text)
                .env_clear()
                .stdin(if request.interactive { Stdio::inherit() } else { Stdio::null() })
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status();
            match status {
                Ok(status) if status.success() => ExitCode::SUCCESS,
                Ok(_) => ExitCode::from(70),
                Err(error) => fail("namespaces", error.to_string()),
            }
        }
    }
}

fn stage_two(request: &HelperRequest) -> ExitCode {
    let _ = set_parent_process_death_signal(Some(Signal::KILL));
    let Some(root) = request.new_root.as_ref() else {
        return fail("rootfs", "no new root was given");
    };
    if let Err(message) = rootfs::build(root, &request.workspace, &request.settings) {
        return fail("rootfs", message);
    }
    if let Err(message) = rootfs::pivot(root) {
        return fail("pivot_root", message);
    }
    let mut report = vec![
        Enforcement::enforced("user_namespace"),
        Enforcement::enforced("mount_namespace"),
        Enforcement::enforced("pid_namespace"),
        Enforcement::enforced("network_namespace"),
        Enforcement::enforced("ipc_namespace"),
        Enforcement::enforced("uts_namespace"),
        Enforcement::enforced("pivot_root"),
    ];
    let outcome = confine_and_run(request, &root_rules(request), std::mem::take(&mut report));
    reply(&HelperReply::Completed { outcome: Box::new(outcome) });
    ExitCode::SUCCESS
}

fn bubblewrap(request: &HelperRequest) -> ExitCode {
    let Some(program) = request.bwrap.as_ref() else {
        return fail("bubblewrap", "no bwrap path was given");
    };
    let filter = match seccomp::filter_bytes() {
        Ok(bytes) => bytes,
        Err(message) => return fail("bubblewrap", message),
    };
    let mut report =
        vec![confine::apply_rlimits(&request.settings.limits, request.process_baseline)];
    report.push(confine::set_no_new_privs());
    let mut command = Command::new(program);
    command.args(bwrap::argv(request)).env_clear();
    let finished = capture::run(&mut command, &spec(request, Some(filter)));
    report.extend(
        [
            "user_namespace",
            "pid_namespace",
            "network_namespace",
            "ipc_namespace",
            "uts_namespace",
            "seccomp",
            "capabilities_dropped",
            "mount_namespace",
        ]
        .map(Enforcement::enforced),
    );
    reply(&HelperReply::Completed { outcome: Box::new(outcome(finished, report)) });
    ExitCode::SUCCESS
}

pub fn helper_main(args: &[String]) -> ExitCode {
    let (Some(stage), Some(text)) = (args.first(), args.get(1)) else {
        return fail("arguments", "expected a stage and a request");
    };
    let request = match read_request(text) {
        Ok(request) => request,
        Err(message) => return fail("request", message),
    };
    if crate::settings::validate_argv(&request.argv).is_err()
        || request.settings.validate().is_err()
    {
        return fail("request", "the request does not validate");
    }
    match stage.as_str() {
        "stage1" => stage_one(&request, text),
        "stage2" => stage_two(&request),
        other => fail("arguments", format!("unknown stage {other}")),
    }
}
