use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::capture::kill_group;
use crate::cgroup::{self, Cgroup};
use crate::error::SandboxError;
use crate::helper::count_user_processes;
use crate::protocol::{HelperReply, HelperRequest, Mode};
use crate::report::{BackendStatus, Report};
use crate::result::{Enforcement, EnforcementState, RunResult};
use crate::settings::{Settings, validate_argv};
use crate::tier::{Backend, State, Tier};
use crate::{bwrap, seccomp};

const GRACE: Duration = Duration::from_secs(10);
const STDERR_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct HelperCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl HelperCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self { program: program.into(), args: Vec::new() }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub argv: Vec<String>,
    pub workspace: PathBuf,
    pub settings: Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub required_tier: Tier,
    pub backend: Option<Backend>,
    pub use_cgroup: bool,
}

impl Choice {
    pub fn untrusted() -> Self {
        Self { required_tier: Tier::Namespace, backend: None, use_cgroup: true }
    }
}

#[derive(Debug)]
pub struct Sandbox {
    helper: HelperCommand,
    report: Report,
}

fn mode_of(backend: Backend) -> Option<Mode> {
    match backend {
        Backend::NativeProcess => Some(Mode::Process),
        Backend::NativeNamespaces => Some(Mode::Namespaces),
        Backend::Bubblewrap => Some(Mode::Bubblewrap),
        Backend::Container | Backend::MicroVm => None,
    }
}

fn read_bounded(mut stream: impl Read, limit: usize) -> Vec<u8> {
    let mut data = Vec::new();
    let _ = stream.by_ref().take(limit as u64 + 1).read_to_end(&mut data);
    let mut sink = [0_u8; 8192];
    while stream.read(&mut sink).is_ok_and(|count| count > 0) {}
    data
}

fn last_json_line(bytes: &[u8]) -> Option<&[u8]> {
    bytes.split(|byte| *byte == b'\n').rfind(|line| !line.is_empty())
}

impl Sandbox {
    pub fn with_report(helper: HelperCommand, report: Report) -> Self {
        Self { helper, report }
    }

    pub fn detect(helper: HelperCommand) -> Self {
        let sandbox = Self {
            helper,
            report: Report {
                architecture: std::env::consts::ARCH.to_owned(),
                backends: Vec::new(),
                cgroup: State::Unavailable("not probed".to_owned()),
                notes: Vec::new(),
            },
        };
        let mut report = sandbox.report.clone();
        for backend in Backend::ALL {
            let state = sandbox.probe_backend(backend);
            report.backends.push(BackendStatus { backend, tier: backend.tier(), state });
        }
        report.cgroup = match cgroup::probe() {
            Ok(detail) => State::Available(detail),
            Err(reason) => State::Unavailable(reason),
        };
        Self { report, ..sandbox }
    }

    pub fn report(&self) -> &Report {
        &self.report
    }

    fn probe_backend(&self, backend: Backend) -> State {
        match backend {
            Backend::MicroVm => State::Unavailable("not implemented".to_owned()),
            Backend::Container => State::Unavailable(
                "no container image is configured, the backend only builds the command line"
                    .to_owned(),
            ),
            Backend::Bubblewrap if bwrap::find().is_none() => {
                State::Unavailable("bwrap is not installed".to_owned())
            }
            _ if !seccomp::supported() => {
                State::Unavailable("the syscall allowlist is only defined for x86_64".to_owned())
            }
            _ => self.self_test(backend),
        }
    }

    fn self_test(&self, backend: Backend) -> State {
        let workspace = match tempfile::tempdir() {
            Ok(directory) => directory,
            Err(error) => return State::Unavailable(error.to_string()),
        };
        let mut settings = Settings::default();
        settings.limits.wall_time_secs = 20;
        let request = Request {
            argv: vec!["/bin/true".to_owned()],
            workspace: workspace.path().to_path_buf(),
            settings,
        };
        let choice =
            Choice { required_tier: Tier::Process, backend: Some(backend), use_cgroup: false };
        let forced = Report {
            architecture: String::new(),
            backends: vec![BackendStatus {
                backend,
                tier: backend.tier(),
                state: State::Available("probe".to_owned()),
            }],
            cgroup: State::Unavailable(String::new()),
            notes: Vec::new(),
        };
        let probe = Self { helper: self.helper.clone(), report: forced };
        match probe.run(&request, &choice) {
            Ok(result) if result.succeeded() => {
                let state = summarize(&result, backend);
                match (backend, state, bwrap::find()) {
                    (Backend::Bubblewrap, State::Available(detail), Some(program)) => {
                        let version = bwrap::version(&program).unwrap_or_default();
                        State::Available(format!("{version}; {detail}"))
                    }
                    (_, state, _) => state,
                }
            }
            Ok(result) => State::Unavailable(format!("the self test ended with {:?}", result.exit)),
            Err(error) => State::Unavailable(error.to_string()),
        }
    }

    pub fn run(&self, request: &Request, choice: &Choice) -> Result<RunResult, SandboxError> {
        request.settings.validate()?;
        validate_argv(&request.argv)?;
        let workspace =
            request.workspace.canonicalize().ok().filter(|path| path.is_dir()).ok_or_else(
                || SandboxError::BadWorkspace(request.workspace.display().to_string()),
            )?;
        let backend =
            self.report.select(choice.required_tier, choice.backend).ok_or_else(|| match choice
                .backend
            {
                Some(forced) => SandboxError::BackendUnavailable(
                    forced.label().to_owned(),
                    self.report.status(forced).map_or_else(
                        || "unknown backend".to_owned(),
                        |status| match &status.state {
                            State::Unavailable(reason) => reason.clone(),
                            State::Available(_) => format!(
                                "its tier {} is below the required {}",
                                forced.tier().label(),
                                choice.required_tier.label()
                            ),
                        },
                    ),
                ),
                None => SandboxError::TierTooWeak {
                    required: choice.required_tier,
                    best: self.report.describe_best(),
                },
            })?;
        let Some(mode) = mode_of(backend) else {
            return Err(SandboxError::BackendUnavailable(
                backend.label().to_owned(),
                "this backend cannot run commands here".to_owned(),
            ));
        };
        self.launch(request, &workspace, backend, mode, *choice)
    }

    fn launch(
        &self,
        request: &Request,
        workspace: &Path,
        backend: Backend,
        mode: Mode,
        choice: Choice,
    ) -> Result<RunResult, SandboxError> {
        let scratch = tempfile::Builder::new().prefix("sysora-sbx-").tempdir()?;
        let (group, group_error) =
            match choice.use_cgroup.then(|| Cgroup::create(&request.settings.limits)) {
                Some(Ok(group)) => (Some(group), None),
                Some(Err(error)) => (None, Some(error)),
                None => (None, None),
            };
        let helper_request = plan(request, workspace, mode, scratch.path(), group.is_some())?;
        let supervised = self.supervise(&helper_request, group.as_ref())?;
        let outcome = interpret(&supervised)?;
        let mut enforcement = outcome.enforcement;
        enforcement.push(match (&group, supervised.add_error.clone()) {
            (Some(group), None) if group.notes.is_empty() => Enforcement::enforced("cgroup"),
            (Some(group), None) => Enforcement::partial("cgroup", group.notes.join("; ")),
            (Some(_), Some(note)) => Enforcement::not_enforced("cgroup", note),
            (None, _) => Enforcement::not_enforced(
                "cgroup",
                group_error.unwrap_or_else(|| "not requested".to_owned()),
            ),
        });
        Ok(RunResult {
            command: request.argv.clone(),
            backend,
            tier: backend.tier(),
            exit: outcome.exit,
            duration_ms: outcome.duration_ms,
            stdout: outcome.stdout,
            stderr: outcome.stderr,
            usage: outcome.usage,
            cgroup: supervised.usage,
            enforcement,
            leftover_processes_killed: supervised.leftover,
        })
    }

    pub fn spawn_interactive(
        &self,
        request: &Request,
        choice: &Choice,
    ) -> Result<InteractiveChild, SandboxError> {
        request.settings.validate()?;
        validate_argv(&request.argv)?;
        let workspace =
            request.workspace.canonicalize().ok().filter(|path| path.is_dir()).ok_or_else(
                || SandboxError::BadWorkspace(request.workspace.display().to_string()),
            )?;
        let backend =
            self.report.select(choice.required_tier, choice.backend).ok_or_else(|| {
                SandboxError::TierTooWeak {
                    required: choice.required_tier,
                    best: self.report.describe_best(),
                }
            })?;
        let mode = match backend {
            Backend::NativeNamespaces => Mode::Namespaces,
            Backend::NativeProcess => Mode::Process,
            other => {
                return Err(SandboxError::BackendUnavailable(
                    other.label().to_owned(),
                    "interactive runs are only supported by the native backends".to_owned(),
                ));
            }
        };
        let scratch = tempfile::Builder::new().prefix("sysora-sbx-").tempdir()?;
        let mut helper_request = plan(request, &workspace, mode, scratch.path(), false)?;
        helper_request.interactive = true;
        let text = serde_json::to_string(&helper_request)
            .map_err(|error| SandboxError::Setup(error.to_string()))?;
        let mut command = Command::new(&self.helper.program);
        command
            .args(&self.helper.args)
            .arg("stage1")
            .arg(&text)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let child =
            command.spawn().map_err(|error| SandboxError::HelperStart(error.to_string()))?;
        Ok(InteractiveChild { child, backend, _scratch: scratch })
    }

    fn supervise(
        &self,
        helper_request: &HelperRequest,
        group: Option<&Cgroup>,
    ) -> Result<Supervised, SandboxError> {
        let text = serde_json::to_string(helper_request)
            .map_err(|error| SandboxError::Setup(error.to_string()))?;
        let mut command = Command::new(&self.helper.program);
        command
            .args(&self.helper.args)
            .arg("stage1")
            .arg(&text)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child =
            command.spawn().map_err(|error| SandboxError::HelperStart(error.to_string()))?;
        let pid = child.id();
        let add_error = group.and_then(|group| group.add(pid).err());
        if let Some(mut input) = child.stdin.take() {
            let _ = input.write_all(b"go\n");
        }
        let limits = &helper_request.settings.limits;
        let cap = limits.max_output_bytes.saturating_mul(14).saturating_add(256 * 1024);
        let stdout =
            child.stdout.take().map(|stream| thread::spawn(move || read_bounded(stream, cap)));
        let stderr = child
            .stderr
            .take()
            .map(|stream| thread::spawn(move || read_bounded(stream, STDERR_BYTES)));
        let deadline = Instant::now() + Duration::from_secs(limits.wall_time_secs) + GRACE;
        let mut hung = false;
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) if Instant::now() >= deadline => {
                    hung = true;
                    kill_group(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                Ok(None) => thread::sleep(Duration::from_millis(5)),
            }
        }
        let leftover = group.is_some_and(Cgroup::kill);
        kill_group(pid);
        let supervised = Supervised {
            out: stdout.and_then(|handle| handle.join().ok()).unwrap_or_default(),
            err: stderr.and_then(|handle| handle.join().ok()).unwrap_or_default(),
            hung,
            leftover,
            usage: group.map(Cgroup::usage),
            add_error,
        };
        if let Some(group) = group {
            group.remove();
        }
        Ok(supervised)
    }
}

#[derive(Debug)]
pub struct InteractiveChild {
    pub child: std::process::Child,
    pub backend: Backend,
    _scratch: tempfile::TempDir,
}

impl InteractiveChild {
    pub fn kill(&mut self) {
        kill_group(self.child.id());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for InteractiveChild {
    fn drop(&mut self) {
        self.kill();
    }
}

struct Supervised {
    out: Vec<u8>,
    err: Vec<u8>,
    hung: bool,
    leftover: bool,
    usage: Option<crate::result::CgroupUsage>,
    add_error: Option<String>,
}

fn plan(
    request: &Request,
    workspace: &Path,
    mode: Mode,
    scratch: &Path,
    wait_for_go: bool,
) -> Result<HelperRequest, SandboxError> {
    let mut settings = request.settings.clone();
    let (new_root, private_tmp) = match mode {
        Mode::Namespaces => (Some(scratch.join("root")), None),
        Mode::Process => {
            let directory = scratch.join("tmp");
            std::fs::create_dir(&directory)?;
            settings.env.insert("TMPDIR".to_owned(), directory.to_string_lossy().into_owned());
            settings.env.insert("HOME".to_owned(), workspace.to_string_lossy().into_owned());
            (None, Some(directory))
        }
        Mode::Bubblewrap => (None, None),
    };
    if let Some(root) = &new_root {
        std::fs::create_dir(root)?;
    }
    Ok(HelperRequest {
        mode,
        argv: request.argv.clone(),
        workspace: workspace.to_path_buf(),
        new_root,
        private_tmp,
        settings,
        process_baseline: count_user_processes(),
        wait_for_go,
        interactive: false,
        bwrap: if mode == Mode::Bubblewrap { bwrap::find() } else { None },
    })
}

fn interpret(supervised: &Supervised) -> Result<crate::result::HelperOutcome, SandboxError> {
    if supervised.hung {
        return Err(SandboxError::Setup(
            "the sandbox helper did not finish and was killed".to_owned(),
        ));
    }
    let reply: HelperReply = last_json_line(&supervised.out)
        .and_then(|line| serde_json::from_slice(line).ok())
        .ok_or_else(|| {
            SandboxError::BadReply(format!(
                "no reply from the helper; its stderr was: {}",
                String::from_utf8_lossy(&supervised.err).trim()
            ))
        })?;
    match reply {
        HelperReply::Completed { outcome } => Ok(*outcome),
        HelperReply::Failed { stage, message } => {
            Err(SandboxError::Setup(format!("{stage}: {message}")))
        }
    }
}

fn summarize(result: &RunResult, backend: Backend) -> State {
    let weak = |name: &str| {
        result
            .enforcement
            .iter()
            .any(|item| item.name == name && matches!(item.state, EnforcementState::NotEnforced(_)))
    };
    if weak("seccomp") || weak("no_new_privs") {
        return State::Unavailable("seccomp or no_new_privs could not be enforced".to_owned());
    }
    if backend == Backend::NativeProcess && weak("landlock") {
        return State::Unavailable("Landlock could not be enforced".to_owned());
    }
    let detail: Vec<String> = result
        .enforcement
        .iter()
        .map(|item| match &item.state {
            EnforcementState::Enforced => format!("{} enforced", item.name),
            EnforcementState::Partial(note) => format!("{} partial ({note})", item.name),
            EnforcementState::NotEnforced(note) => format!("{} not enforced ({note})", item.name),
        })
        .collect();
    State::Available(detail.join(", "))
}

#[cfg(test)]
mod tests {
    use super::{Choice, HelperCommand, Request, Sandbox};
    use crate::error::SandboxError;
    use crate::report::{BackendStatus, Report};
    use crate::settings::Settings;
    use crate::tier::{Backend, State, Tier};

    fn weak_report() -> Report {
        Report {
            architecture: "test".to_owned(),
            backends: Backend::ALL
                .into_iter()
                .map(|backend| BackendStatus {
                    backend,
                    tier: backend.tier(),
                    state: if backend == Backend::NativeProcess {
                        State::Available("only this".to_owned())
                    } else {
                        State::Unavailable("not here".to_owned())
                    },
                })
                .collect(),
            cgroup: State::Unavailable("none".to_owned()),
            notes: Vec::new(),
        }
    }

    fn request(directory: &std::path::Path) -> Request {
        Request {
            argv: vec!["/bin/true".to_owned()],
            workspace: directory.to_path_buf(),
            settings: Settings::default(),
        }
    }

    #[test]
    fn untrusted_code_is_refused_when_only_a_weaker_tier_exists() {
        let directory = tempfile::tempdir().unwrap();
        let sandbox =
            Sandbox::with_report(HelperCommand::new("/nonexistent/helper"), weak_report());
        let refused = sandbox.run(&request(directory.path()), &Choice::untrusted());
        assert!(matches!(
            refused,
            Err(SandboxError::TierTooWeak { required: Tier::Namespace, ref best }) if best == "process"
        ));
        let forced = Choice {
            required_tier: Tier::Namespace,
            backend: Some(Backend::NativeProcess),
            use_cgroup: false,
        };
        assert!(matches!(
            sandbox.run(&request(directory.path()), &forced),
            Err(SandboxError::BackendUnavailable(..))
        ));
        let weak_ok = Choice { required_tier: Tier::Process, backend: None, use_cgroup: false };
        assert!(matches!(
            sandbox.run(&request(directory.path()), &weak_ok),
            Err(SandboxError::HelperStart(_))
        ));
    }

    #[test]
    fn invalid_requests_are_rejected_before_anything_starts() {
        let directory = tempfile::tempdir().unwrap();
        let sandbox =
            Sandbox::with_report(HelperCommand::new("/nonexistent/helper"), weak_report());
        let choice = Choice { required_tier: Tier::Process, backend: None, use_cgroup: false };
        let mut bad = request(directory.path());
        bad.argv.clear();
        assert!(matches!(sandbox.run(&bad, &choice), Err(SandboxError::InvalidSettings(_))));
        let mut bad = request(directory.path());
        bad.settings.limits.wall_time_secs = 0;
        assert!(matches!(sandbox.run(&bad, &choice), Err(SandboxError::InvalidSettings(_))));
        let mut bad = request(directory.path());
        bad.workspace = directory.path().join("missing");
        assert!(matches!(sandbox.run(&bad, &choice), Err(SandboxError::BadWorkspace(_))));
    }
}
