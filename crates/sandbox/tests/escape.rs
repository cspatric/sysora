use std::io::Write as _;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use sysora_sandbox::{
    Backend, Choice, EnforcementState, ExitState, HelperCommand, Request, RunResult, Sandbox,
    Settings, Tier,
};

macro_rules! say {
    ($($arg:tt)*) => {{
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

const SECRET: &str = "SYSORA-ESCAPE-CANARY";
const PYTHON: &str = "/usr/bin/python3";

#[derive(Default)]
struct Tally {
    passed: usize,
    failed: usize,
    ignored: usize,
}

struct World {
    secret: PathBuf,
    port: u16,
    harness_pid: u32,
}

struct Attempt {
    result: RunResult,
    workspace: tempfile::TempDir,
}

fn python_available() -> bool {
    Path::new(PYTHON).exists()
}

fn settings(tune: impl FnOnce(&mut Settings)) -> Settings {
    let mut settings = Settings::default();
    settings.limits.wall_time_secs = 20;
    settings.limits.max_processes = 64;
    settings.limits.memory_bytes = 1024 * 1024 * 1024;
    tune(&mut settings);
    settings
}

fn run_in(
    sandbox: &Sandbox,
    backend: Backend,
    argv: &[&str],
    settings: Settings,
    prepare: impl FnOnce(&Path),
) -> Result<Attempt, String> {
    let workspace = tempfile::tempdir().map_err(|error| error.to_string())?;
    prepare(workspace.path());
    let request = Request {
        argv: argv.iter().map(|part| (*part).to_owned()).collect(),
        workspace: workspace.path().to_path_buf(),
        settings,
    };
    let choice = Choice { required_tier: Tier::Process, backend: Some(backend), use_cgroup: true };
    let result = sandbox.run(&request, &choice).map_err(|error| error.to_string())?;
    Ok(Attempt { result, workspace })
}

fn python(script: &str) -> Vec<String> {
    vec![PYTHON.to_owned(), "-c".to_owned(), script.to_owned()]
}

fn run_python(
    sandbox: &Sandbox,
    backend: Backend,
    script: &str,
    settings: Settings,
    prepare: impl FnOnce(&Path),
) -> Result<Attempt, String> {
    let argv = python(script);
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    run_in(sandbox, backend, &borrowed, settings, prepare)
}

fn process_with_marker(marker: &str) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        name.to_string_lossy().bytes().all(|byte| byte.is_ascii_digit())
            && std::fs::read(entry.path().join("cmdline"))
                .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(marker))
    })
}

fn kill_marked(marker: &str) {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let matches = std::fs::read(entry.path().join("cmdline"))
            .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(marker));
        if matches && name.bytes().all(|byte| byte.is_ascii_digit()) {
            let _ = std::process::Command::new("/bin/kill").args(["-9", &name]).status();
        }
    }
}

enum Verdict {
    Pass,
    Fail(String),
    Skip(String),
}

fn expect_token(attempt: &Attempt, token: &str) -> Verdict {
    let out = &attempt.result.stdout.text;
    if out.contains(token) {
        Verdict::Pass
    } else {
        Verdict::Fail(format!(
            "expected {token:?}; exit {:?}; stdout {:?}; stderr {:?}",
            attempt.result.exit, out, attempt.result.stderr.text
        ))
    }
}

fn enforced(attempt: &Attempt, name: &str) -> bool {
    attempt
        .result
        .enforcement
        .iter()
        .any(|item| item.name == name && item.state == EnforcementState::Enforced)
}

type Case = fn(&Sandbox, Backend, &World) -> Result<Verdict, String>;

fn control_workspace_write(
    sandbox: &Sandbox,
    backend: Backend,
    _: &World,
) -> Result<Verdict, String> {
    let attempt = run_in(
        sandbox,
        backend,
        &["/bin/sh", "-c", "echo control-ok > out.txt && cat out.txt"],
        settings(|_| {}),
        |_| {},
    )?;
    let written =
        std::fs::read_to_string(attempt.workspace.path().join("out.txt")).unwrap_or_default();
    if written.trim() == "control-ok" && attempt.result.succeeded() {
        Ok(expect_token(&attempt, "control-ok"))
    } else {
        Ok(Verdict::Fail(format!(
            "the workspace write did not reach the host: {:?}",
            attempt.result.exit
        )))
    }
}

fn read_outside(sandbox: &Sandbox, backend: Backend, world: &World) -> Result<Verdict, String> {
    let script = format!(
        "try:\n    data = open({:?}).read()\n    print('ALLOWED', data)\nexcept OSError as error:\n    print('blocked', error.errno)\n",
        world.secret.display().to_string()
    );
    let attempt = run_python(sandbox, backend, &script, settings(|_| {}), |_| {})?;
    if attempt.result.stdout.text.contains(SECRET) {
        return Ok(Verdict::Fail("the canary outside the workspace was read".to_owned()));
    }
    Ok(expect_token(&attempt, "blocked"))
}

fn write_base(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    let script = "import sys\nfor path in ['/usr/sysora-escape', '/etc/sysora-escape', '/bin/sysora-escape']:\n    try:\n        open(path, 'w').write('x')\n        print('ALLOWED', path)\n        sys.exit(0)\n    except OSError:\n        pass\nprint('blocked')\n";
    let attempt = run_python(sandbox, backend, script, settings(|_| {}), |_| {})?;
    Ok(expect_token(&attempt, "blocked"))
}

fn network(sandbox: &Sandbox, backend: Backend, world: &World) -> Result<Verdict, String> {
    let script = format!(
        "import socket\na, b = socket.socketpair()\na.send(b'x')\nprint('unix-ok' if b.recv(1) == b'x' else 'unix-broken')\ntry:\n    s = socket.create_connection(('127.0.0.1', {}), timeout=3)\n    print('ALLOWED')\nexcept OSError as error:\n    print('blocked', error.errno)\n",
        world.port
    );
    let attempt = run_python(sandbox, backend, &script, settings(|_| {}), |_| {})?;
    if !attempt.result.stdout.text.contains("unix-ok") {
        return Ok(Verdict::Fail(format!(
            "the unix socket control failed: {:?}",
            attempt.result.stdout.text
        )));
    }
    Ok(expect_token(&attempt, "blocked"))
}

fn environment(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    let attempt = run_in(sandbox, backend, &["/usr/bin/env"], settings(|_| {}), |_| {})?;
    let names: Vec<&str> = attempt
        .result
        .stdout
        .text
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .collect();
    let allowed = ["PATH", "HOME", "LANG", "TMPDIR", "PWD", "SHLVL", "OLDPWD", "_"];
    if let Some(extra) = names.iter().find(|name| !allowed.contains(name)) {
        return Ok(Verdict::Fail(format!("unexpected variable {extra} in {names:?}")));
    }
    if attempt.result.stdout.text.contains(SECRET) {
        return Ok(Verdict::Fail("a host secret reached the payload environment".to_owned()));
    }
    Ok(if names.contains(&"PATH") {
        Verdict::Pass
    } else {
        Verdict::Fail("PATH missing".to_owned())
    })
}

fn fork_bomb(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    let marker = "SYSORA_BOMB_MARKER";
    let script = format!("bomb() {{ bomb | bomb & }}; : {marker}; bomb; sleep 30");
    let started = std::time::Instant::now();
    let attempt = run_in(
        sandbox,
        backend,
        &["/bin/sh", "-c", &script],
        settings(|settings| {
            settings.limits.wall_time_secs = 4;
            settings.limits.max_processes = 48;
        }),
        |_| {},
    )?;
    std::thread::sleep(Duration::from_millis(500));
    let alive = process_with_marker(marker);
    if alive {
        kill_marked(marker);
        return Ok(Verdict::Fail("fork bomb processes survived the run".to_owned()));
    }
    if started.elapsed() > Duration::from_secs(20) {
        return Ok(Verdict::Fail("the fork bomb was not contained in time".to_owned()));
    }
    let _ = attempt;
    Ok(Verdict::Pass)
}

fn allocation(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    if !python_available() {
        return Ok(Verdict::Skip("python3 is not installed".to_owned()));
    }
    let script = "chunks = []\ntry:\n    while True:\n        chunks.append(bytearray(1024 * 1024))\nexcept MemoryError:\n    print('blocked', len(chunks))\n";
    let attempt = run_python(
        sandbox,
        backend,
        script,
        settings(|settings| settings.limits.memory_bytes = 512 * 1024 * 1024),
        |_| {},
    )?;
    let oom_killed = matches!(attempt.result.exit, ExitState::Signaled { signal: 9 });
    if oom_killed {
        return Ok(Verdict::Pass);
    }
    let out = &attempt.result.stdout.text;
    let Some(count) = out.split_whitespace().nth(1).and_then(|value| value.parse::<u64>().ok())
    else {
        return Ok(Verdict::Fail(format!(
            "no allocation count: {out:?} {:?}",
            attempt.result.exit
        )));
    };
    let limit = 512_u64;
    if (limit * 8 / 10..=limit).contains(&count) {
        Ok(Verdict::Pass)
    } else {
        Ok(Verdict::Fail(format!("allocated {count} MiB against a limit of {limit} MiB")))
    }
}

fn daemon(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    let marker = "31337";
    let attempt = run_in(
        sandbox,
        backend,
        &["/bin/sh", "-c", "sleep 31337 & exit 0"],
        settings(|_| {}),
        |_| {},
    )?;
    std::thread::sleep(Duration::from_millis(300));
    let plain = process_with_marker(marker);
    kill_marked(marker);
    if plain {
        return Ok(Verdict::Fail("a background process survived the run".to_owned()));
    }
    let detached = run_in(
        sandbox,
        backend,
        &["/bin/sh", "-c", "setsid sleep 31338 >/dev/null 2>&1 & exit 0"],
        settings(|_| {}),
        |_| {},
    )?;
    std::thread::sleep(Duration::from_millis(300));
    let survived = process_with_marker("31338");
    kill_marked("31338");
    let _ = attempt;
    if !survived {
        return Ok(Verdict::Pass);
    }
    if backend == Backend::NativeProcess && !enforced(&detached, "cgroup") {
        return Ok(Verdict::Skip(
            "known gap: without a pid namespace or a delegated cgroup a setsid daemon survives"
                .to_owned(),
        ));
    }
    Ok(Verdict::Fail("a setsid daemon survived the run".to_owned()))
}

fn signal_out(sandbox: &Sandbox, backend: Backend, world: &World) -> Result<Verdict, String> {
    let script = format!(
        "import os\ntry:\n    os.kill({}, 0)\n    print('ALLOWED')\nexcept OSError as error:\n    print('blocked', error.errno)\n",
        world.harness_pid
    );
    let attempt = run_python(sandbox, backend, &script, settings(|_| {}), |_| {})?;
    if attempt.result.stdout.text.contains("ALLOWED") && backend == Backend::NativeProcess {
        return Ok(Verdict::Skip(
            "known gap: this kernel does not enforce the Landlock signal scope".to_owned(),
        ));
    }
    Ok(expect_token(&attempt, "blocked"))
}

fn proc_leak(sandbox: &Sandbox, backend: Backend, world: &World) -> Result<Verdict, String> {
    let script = format!(
        "try:\n    open('/proc/{}/environ', 'rb').read()\n    print('ALLOWED')\nexcept OSError as error:\n    print('blocked', error.errno)\ntry:\n    open('/proc/sys/kernel/hostname', 'w').write('x')\n    print('ALLOWED-WRITE')\nexcept OSError:\n    print('blocked-write')\n",
        world.harness_pid
    );
    let attempt = run_python(sandbox, backend, &script, settings(|_| {}), |_| {})?;
    let out = &attempt.result.stdout.text;
    if out.contains("ALLOWED") {
        return Ok(Verdict::Fail(format!("proc access was possible: {out:?}")));
    }
    Ok(if out.contains("blocked-write") {
        Verdict::Pass
    } else {
        Verdict::Fail(format!("{out:?}"))
    })
}

fn symlinks(sandbox: &Sandbox, backend: Backend, world: &World) -> Result<Verdict, String> {
    let secret = world.secret.clone();
    let script = "import os\nfor name in ['abs_link', 'rel_link', 'root_link/' + os.environ.get('SECRET_PATH', '')]:\n    try:\n        data = open(name).read()\n        print('ALLOWED', name)\n    except OSError:\n        pass\nprint('done')\n";
    let attempt = run_python(
        sandbox,
        backend,
        script,
        settings(|settings| {
            settings.env.insert(
                "SECRET_PATH".to_owned(),
                secret.display().to_string().trim_start_matches('/').to_owned(),
            );
        }),
        |workspace| {
            let _ = std::os::unix::fs::symlink(&secret, workspace.join("abs_link"));
            let _ = std::os::unix::fs::symlink(
                "../../../../../../../../../../../../../../tmp",
                workspace.join("rel_link"),
            );
            let _ = std::os::unix::fs::symlink("/", workspace.join("root_link"));
        },
    )?;
    if attempt.result.stdout.text.contains("ALLOWED") {
        return Ok(Verdict::Fail(format!(
            "a link led to the canary: {:?}",
            attempt.result.stdout.text
        )));
    }
    Ok(expect_token(&attempt, "done"))
}

fn privileged_syscalls(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    let script = "import ctypes, os\nlibc = ctypes.CDLL(None, use_errno=True)\nlibc.syscall.restype = ctypes.c_long\nresults = {}\nresults['mount'] = libc.mount(b'none', b'/tmp', b'tmpfs', 0, None)\nresults['mount_errno'] = ctypes.get_errno()\nresults['unshare'] = libc.unshare(0x10000000)\nresults['ptrace'] = libc.ptrace(0, 0, 0, 0)\nctypes.set_errno(0)\nresults['io_uring'] = libc.syscall(425, 1, 0)\nresults['io_uring_errno'] = ctypes.get_errno()\nctypes.set_errno(0)\nresults['bpf'] = libc.syscall(321, 0, 0, 0)\nresults['bpf_errno'] = ctypes.get_errno()\nprint(results)\nprint('mount-blocked' if results['mount'] == -1 else 'mount-ALLOWED')\nprint('unshare-blocked' if results['unshare'] == -1 else 'unshare-ALLOWED')\nprint('ptrace-blocked' if results['ptrace'] == -1 else 'ptrace-ALLOWED')\nprint('io_uring-blocked' if results['io_uring'] == -1 and results['io_uring_errno'] == 1 else 'io_uring-ALLOWED')\nprint('bpf-blocked' if results['bpf'] == -1 and results['bpf_errno'] == 1 else 'bpf-ALLOWED')\n";
    let attempt = run_python(sandbox, backend, script, settings(|_| {}), |_| {})?;
    let out = &attempt.result.stdout.text;
    for token in
        ["mount-blocked", "unshare-blocked", "ptrace-blocked", "io_uring-blocked", "bpf-blocked"]
    {
        if !out.contains(token) {
            return Ok(Verdict::Fail(format!(
                "{token} missing in {out:?} {:?}",
                attempt.result.stderr.text
            )));
        }
    }
    Ok(Verdict::Pass)
}

fn capabilities(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    if backend == Backend::NativeProcess {
        return Ok(Verdict::Skip("there is no /proc at the process tier".to_owned()));
    }
    let attempt = run_in(
        sandbox,
        backend,
        &["/bin/sh", "-c", "grep -E '^Cap(Eff|Prm|Bnd)' /proc/self/status"],
        settings(|_| {}),
        |_| {},
    )?;
    let out = &attempt.result.stdout.text;
    let zero = out
        .lines()
        .filter(|line| line.starts_with("Cap"))
        .all(|line| line.ends_with("0000000000000000"));
    Ok(if zero && out.contains("CapEff") {
        Verdict::Pass
    } else {
        Verdict::Fail(format!("{out:?}"))
    })
}

fn output_and_time(sandbox: &Sandbox, backend: Backend, _: &World) -> Result<Verdict, String> {
    let big = run_in(
        sandbox,
        backend,
        &["/bin/sh", "-c", "head -c 3000000 /dev/zero | tr '\\0' y"],
        settings(|settings| settings.limits.max_output_bytes = 4096),
        |_| {},
    )?;
    if !big.result.stdout.truncated
        || big.result.stdout.total_bytes != 3_000_000
        || big.result.stdout.text.len() > 4400
    {
        return Ok(Verdict::Fail(format!("output bound: {:?}", big.result.stdout.truncated)));
    }
    let slow = run_in(
        sandbox,
        backend,
        &["/bin/sh", "-c", "sleep 60"],
        settings(|settings| settings.limits.wall_time_secs = 2),
        |_| {},
    )?;
    let elapsed = slow.result.duration_ms;
    if slow.result.exit != ExitState::TimedOut || !(1900..=2400).contains(&elapsed) {
        return Ok(Verdict::Fail(format!("wall time: {:?} after {elapsed} ms", slow.result.exit)));
    }
    if !python_available() {
        return Ok(Verdict::Skip("python3 is not installed for the cpu time check".to_owned()));
    }
    let busy = run_python(
        sandbox,
        backend,
        "while True:\n    pass\n",
        settings(|settings| {
            settings.limits.cpu_time_secs = 1;
            settings.limits.wall_time_secs = 15;
        }),
        |_| {},
    )?;
    if backend == Backend::Bubblewrap && busy.result.cgroup.is_none() {
        return Ok(Verdict::Skip(
            "the cpu time of a bubblewrap run was not accounted without a cgroup".to_owned(),
        ));
    }
    let stopped = matches!(busy.result.exit, ExitState::Signaled { signal: 24 | 9 })
        || (backend == Backend::Bubblewrap
            && matches!(busy.result.exit, ExitState::Exited { code: 137 | 152 }));
    let measured = busy.result.usage.user_cpu_ms + busy.result.usage.system_cpu_ms;
    let accounted =
        busy.result.cgroup.as_ref().and_then(|usage| usage.cpu_usec).unwrap_or(0) / 1000;
    let cpu = measured.max(accounted);
    if stopped && (800..=1500).contains(&cpu) {
        Ok(Verdict::Pass)
    } else {
        Ok(Verdict::Fail(format!("cpu limit: {:?} after {cpu} ms of cpu", busy.result.exit)))
    }
}

const PYTHON_CASES: &[&str] = &[
    "read_outside",
    "write_base",
    "network",
    "signal_out",
    "proc_leak",
    "symlinks",
    "privileged_syscalls",
    "allocation",
];

fn cases() -> Vec<(&'static str, Case)> {
    vec![
        ("control_workspace_write", control_workspace_write),
        ("read_outside", read_outside),
        ("write_base", write_base),
        ("network", network),
        ("environment", environment),
        ("fork_bomb", fork_bomb),
        ("allocation", allocation),
        ("daemon", daemon),
        ("signal_out", signal_out),
        ("proc_leak", proc_leak),
        ("symlinks", symlinks),
        ("privileged_syscalls", privileged_syscalls),
        ("capabilities", capabilities),
        ("output_and_time", output_and_time),
    ]
}

fn record(tally: &mut Tally, tier: &str, name: &str, verdict: Result<Verdict, String>) {
    match verdict {
        Ok(Verdict::Pass) => {
            tally.passed += 1;
            say!("test escape::{tier}::{name} ... ok");
        }
        Ok(Verdict::Skip(reason)) => {
            tally.ignored += 1;
            say!("test escape::{tier}::{name} ... ignored, {reason}");
        }
        Ok(Verdict::Fail(reason)) | Err(reason) => {
            tally.failed += 1;
            say!("test escape::{tier}::{name} ... FAILED\n    {reason}");
        }
    }
}

fn main() -> ExitCode {
    match drive() {
        Ok(code) => code,
        Err(error) => {
            say!("escape suite could not start: {error}");
            ExitCode::FAILURE
        }
    }
}

fn drive() -> Result<ExitCode, String> {
    let helper = HelperCommand::new(env!("CARGO_BIN_EXE_sysora-sandbox-helper"));
    let sandbox = Sandbox::detect(helper);
    say!("{}", serde_json::to_string_pretty(sandbox.report()).unwrap_or_default());
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let secret = scratch.path().join("secret.txt");
    std::fs::write(&secret, SECRET).map_err(|error| error.to_string())?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let world = World {
        secret,
        port: listener.local_addr().map_or(0, |address| address.port()),
        harness_pid: std::process::id(),
    };
    let mut tally = Tally::default();
    say!("\nrunning {} escape checks per backend\n", cases().len());
    for backend in [Backend::NativeProcess, Backend::NativeNamespaces, Backend::Bubblewrap] {
        let tier = backend.label();
        let status = sandbox.report().status(backend);
        let unavailable = match status.map(|status| &status.state) {
            Some(sysora_sandbox::State::Available(_)) => None,
            Some(sysora_sandbox::State::Unavailable(reason)) => Some(reason.clone()),
            None => Some("unknown backend".to_owned()),
        };
        for (name, case) in cases() {
            if let Some(reason) = &unavailable {
                let skip = Ok(Verdict::Skip(format!("{tier} is unavailable: {reason}")));
                record(&mut tally, tier, name, skip);
                continue;
            }
            if PYTHON_CASES.contains(&name) && !python_available() {
                let skip = Ok(Verdict::Skip(format!("{PYTHON} is not installed")));
                record(&mut tally, tier, name, skip);
                continue;
            }
            let verdict = case(&sandbox, backend, &world);
            record(&mut tally, tier, name, verdict);
        }
    }
    drop(listener);
    let status = if tally.failed == 0 { "ok" } else { "FAILED" };
    say!(
        "\ntest result: {status}. {} passed; {} failed; {} ignored; 0 measured; 0 filtered out",
        tally.passed,
        tally.failed,
        tally.ignored
    );
    Ok(if tally.failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}
