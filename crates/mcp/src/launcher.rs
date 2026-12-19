use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use sysora_sandbox::{Choice, Request, Sandbox, Settings, Tier};

use crate::config::SandboxMode;
use crate::error::McpError;
use crate::transport::ChildIo;

#[derive(Clone, Debug)]
pub struct StdioSpec {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub read_only_paths: Vec<PathBuf>,
    pub sandbox: SandboxMode,
}

pub trait ServerLauncher: Send + Sync {
    fn launch(&self, name: &str, spec: &StdioSpec) -> Result<ChildIo, McpError>;
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub struct DefaultLauncher {
    pub sandbox: Option<Arc<Sandbox>>,
    pub required_tier: Tier,
    pub workspace: PathBuf,
}

impl ServerLauncher for DefaultLauncher {
    fn launch(&self, name: &str, spec: &StdioSpec) -> Result<ChildIo, McpError> {
        match spec.sandbox {
            SandboxMode::Disabled => {
                let child = Command::new(&spec.command)
                    .args(&spec.args)
                    .env_clear()
                    .envs(&spec.env)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|error| {
                        McpError::Transport(format!("cannot start {name}: {error}"))
                    })?;
                take_io_from_ref(child)
            }
            SandboxMode::Required => {
                let sandbox = self.sandbox.as_ref().ok_or_else(|| {
                    McpError::Refused(format!("{name} must run in a sandbox and none is available"))
                })?;
                let mut settings = Settings::default();
                settings.env.extend(spec.env.clone());
                settings.extra_read_only.clone_from(&spec.read_only_paths);
                settings.limits.wall_time_secs = 3600;
                settings.limits.max_output_bytes = 1024 * 1024;
                let mut argv = vec![spec.command.clone()];
                argv.extend(spec.args.iter().cloned());
                let request = Request { argv, workspace: self.workspace.clone(), settings };
                let choice =
                    Choice { required_tier: self.required_tier, backend: None, use_cgroup: false };
                let mut running = sandbox.spawn_interactive(&request, &choice)?;
                let stdin = running.child.stdin.take();
                let stdout = running.child.stdout.take();
                let stderr = running.child.stderr.take();
                match (stdin, stdout, stderr) {
                    (Some(stdin), Some(stdout), Some(stderr)) => Ok(ChildIo {
                        stdin: Box::new(stdin),
                        stdout: Box::new(stdout),
                        stderr: Box::new(stderr),
                        guard: Box::new(running),
                    }),
                    _ => Err(McpError::Transport("the sandboxed server has no pipes".to_owned())),
                }
            }
        }
    }
}

fn take_io_from_ref(child: Child) -> Result<ChildIo, McpError> {
    let mut child = child;
    let stdin = child.stdin.take().ok_or_else(|| McpError::Transport("no stdin".to_owned()))?;
    let stdout = child.stdout.take().ok_or_else(|| McpError::Transport("no stdout".to_owned()))?;
    let stderr = child.stderr.take().ok_or_else(|| McpError::Transport("no stderr".to_owned()))?;
    Ok(ChildIo {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        guard: Box::new(KillOnDrop(child)),
    })
}

opaque_debug!(DefaultLauncher);
