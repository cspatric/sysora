use std::ffi::OsString;
use std::io::Read;
use std::net::TcpListener;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Resource, Rlimit, Signal, getrlimit, kill_process_group, prlimit};
use sysora_provider::{CallOptions, Cancel, ErrorKind, Provider, ProviderError, snippet};
use sysora_provider_openai::{OpenAiConfig, OpenAiProvider};
use sysora_secret::{Redactor, Resolver, Secret, SecretRef};

use crate::config::GgufConfig;
use crate::runtime::{RuntimeDir, new_key};

pub const TAIL_BYTES: usize = 4096;
const TAIL_SNIPPET: usize = 400;
const POLL: Duration = Duration::from_millis(50);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_BYTES: usize = 64 * 1024;
const SPAWN_ATTEMPTS: u32 = 5;
const DRAIN: Duration = Duration::from_millis(250);
const DRAIN_POLL: Duration = Duration::from_millis(5);
const SPAWN_RETRY: Duration = Duration::from_millis(25);

fn unavailable(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::Unavailable, message)
}

pub fn arguments(config: &GgufConfig, port: u16, key_file: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--model".into(),
        config.model_file.clone().into_os_string(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string().into(),
        "--api-key-file".into(),
        key_file.as_os_str().to_owned(),
        "--alias".into(),
        config.alias.clone().into(),
    ];
    if let Some(size) = config.context_size {
        args.push("--ctx-size".into());
        args.push(size.to_string().into());
    }
    if let Some(threads) = config.threads {
        args.push("--threads".into());
        args.push(threads.to_string().into());
    }
    args
}

fn free_port() -> Result<u16, ProviderError> {
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|_| unavailable("no free loopback port is available"))
}

fn lower(pid: Pid, resource: Resource, wanted: u64) -> Result<(), ProviderError> {
    let inherited = getrlimit(resource);
    let ceiling = inherited.maximum.map_or(wanted, |maximum| maximum.min(wanted));
    let soft = inherited.current.map_or(ceiling, |soft| soft.min(ceiling));
    prlimit(Some(pid), resource, Rlimit { current: Some(soft), maximum: Some(ceiling) })
        .map(|_| ())
        .map_err(|error| {
            unavailable(format!(
                "a resource limit could not be applied to the llama-server process (error {})",
                error.raw_os_error()
            ))
        })
}

fn apply_limits(pid: Pid, config: &GgufConfig) -> Result<(), ProviderError> {
    lower(pid, Resource::Core, 0)?;
    lower(pid, Resource::Nofile, config.max_open_files)?;
    if let Some(bytes) = config.max_address_space {
        lower(pid, Resource::As, bytes)?;
    }
    Ok(())
}

fn pid_of(child: &Child) -> Option<Pid> {
    Pid::from_raw(i32::try_from(child.id()).ok()?)
}

type Tail = Arc<Mutex<Vec<u8>>>;

fn capture(mut source: impl Read + Send + 'static, tail: Tail) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0_u8; 1024];
        while let Ok(read) = source.read(&mut buffer) {
            if read == 0 {
                break;
            }
            let mut kept = tail.lock().unwrap_or_else(PoisonError::into_inner);
            kept.extend_from_slice(&buffer[..read]);
            let excess = kept.len().saturating_sub(TAIL_BYTES);
            kept.drain(..excess);
        }
    })
}

fn spawn(config: &GgufConfig, port: u16, key_file: &Path) -> std::io::Result<Child> {
    let mut attempt = 1;
    loop {
        let started = Command::new(&config.binary)
            .env_clear()
            .args(arguments(config, port, key_file))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn();
        match started {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && attempt < SPAWN_ATTEMPTS =>
            {
                attempt += 1;
                thread::sleep(SPAWN_RETRY);
            }
            other => return other,
        }
    }
}

#[derive(Debug)]
pub struct Server {
    child: Child,
    port: u16,
    tail: Tail,
    reader: Option<JoinHandle<()>>,
    key: Secret,
    started: Instant,
    grace: Duration,
    runtime: RuntimeDir,
}

impl Server {
    pub fn start(config: &GgufConfig) -> Result<Self, ProviderError> {
        let base = config.runtime_dir.clone().unwrap_or_else(std::env::temp_dir);
        let runtime = RuntimeDir::create(&base)?;
        let key = new_key()?;
        let key_file = runtime.write_key(&key)?;
        let port = free_port()?;
        let mut child = spawn(config, port, &key_file)
            .map_err(|_| unavailable("the llama-server process could not be started"))?;
        let tail: Tail = Arc::default();
        let reader = child.stderr.take().map(|stderr| capture(stderr, Arc::clone(&tail)));
        let mut server = Self {
            child,
            port,
            tail,
            reader,
            key,
            started: Instant::now(),
            grace: config.stop_grace,
            runtime,
        };
        let limits = pid_of(&server.child)
            .ok_or_else(|| unavailable("the llama-server process id is not valid"))
            .and_then(|pid| apply_limits(pid, config));
        if let Err(error) = limits {
            server.terminate();
            return Err(error);
        }
        Ok(server)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    pub fn key_file(&self) -> std::path::PathBuf {
        self.runtime.key_file()
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn tail_text(&self) -> String {
        let bytes = self.tail.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let mut redactor = Redactor::new();
        redactor.watch(&self.key);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let cleaned = snippet(redactor.redact(&text).as_bytes(), TAIL_BYTES);
        let skip = cleaned.chars().count().saturating_sub(TAIL_SNIPPET);
        cleaned.chars().skip(skip).collect()
    }

    pub fn client(&self, resolver: &Resolver) -> Result<OpenAiProvider, ProviderError> {
        let reference = SecretRef::file(self.key_file())
            .map_err(|_| unavailable("the key file path is not valid"))?;
        let mut config = OpenAiConfig::new(format!("http://127.0.0.1:{}/v1", self.port));
        config.key = Some(reference);
        OpenAiProvider::new(config, resolver.clone())
    }

    pub fn wait_ready(
        &mut self,
        client: &OpenAiProvider,
        alias: &str,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<(), ProviderError> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Err(error) = cancel.check() {
                self.terminate();
                return Err(error);
            }
            match self.child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => {
                    self.drain_reader();
                    return Err(unavailable(format!(
                        "llama-server exited before it was ready ({status}): {}",
                        self.tail_text()
                    )));
                }
                Err(_) => return Err(unavailable("the llama-server process cannot be observed")),
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let options = CallOptions {
                timeout: PROBE_TIMEOUT.min(remaining.max(POLL)),
                max_response_bytes: PROBE_BYTES,
                cancel: cancel.clone(),
            };
            match client.health(alias, &options) {
                Ok(_) => return Ok(()),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::Unauthorized | ErrorKind::Credential | ErrorKind::Misconfigured
                    ) =>
                {
                    self.terminate();
                    return Err(error);
                }
                Err(_) => {}
            }
            if Instant::now() >= deadline {
                let tail = self.tail_text();
                self.terminate();
                return Err(ProviderError::new(
                    ErrorKind::Timeout,
                    format!(
                        "llama-server was not ready after {} seconds: {tail}",
                        timeout.as_secs()
                    ),
                ));
            }
            thread::sleep(POLL);
        }
    }

    pub fn terminate(&mut self) {
        let Some(pid) = pid_of(&self.child) else { return };
        if !matches!(self.child.try_wait(), Ok(None)) {
            self.join_reader();
            return;
        }
        let _ = kill_process_group(pid, Signal::TERM);
        let deadline = Instant::now() + self.grace;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                self.join_reader();
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = kill_process_group(pid, Signal::KILL);
        let _ = self.child.wait();
        self.join_reader();
    }

    fn drain_reader(&mut self) {
        let deadline = Instant::now() + DRAIN;
        while self.reader.as_ref().is_some_and(|reader| !reader.is_finished()) {
            if Instant::now() >= deadline {
                return;
            }
            thread::sleep(DRAIN_POLL);
        }
        self.join_reader();
    }

    fn join_reader(&mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use crate::config::GgufConfig;

    use super::arguments;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn texts(args: &[OsString]) -> Vec<&str> {
        args.iter().map(|arg| arg.to_str().unwrap()).collect()
    }

    #[test]
    fn the_command_line_is_fixed_loopback_only_and_carries_no_secret() {
        let config = GgufConfig::new("/opt/llama-server", "/models/m.gguf", DIGEST, "local");
        let args = arguments(&config, 4242, Path::new("/run/k/api-key"));
        assert_eq!(
            texts(&args),
            [
                "--model",
                "/models/m.gguf",
                "--host",
                "127.0.0.1",
                "--port",
                "4242",
                "--api-key-file",
                "/run/k/api-key",
                "--alias",
                "local"
            ]
        );
    }

    #[test]
    fn the_optional_sizes_are_added_only_when_configured() {
        let mut config = GgufConfig::new("/opt/llama-server", "/models/m.gguf", DIGEST, "local");
        config.context_size = Some(8192);
        config.threads = Some(4);
        let args = arguments(&config, 1, Path::new("/k"));
        let args = texts(&args);
        assert_eq!(&args[10..], ["--ctx-size", "8192", "--threads", "4"]);
        assert!(!args.iter().any(|arg| arg.starts_with("--api-key") && *arg != "--api-key-file"));
    }
}
