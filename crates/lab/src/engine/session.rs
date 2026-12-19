use std::collections::BTreeMap;
use std::fs::File;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, kill_process_group};

use super::exec::output;
use crate::LabError;
use crate::plan::{Place, Process};

const STOP_GRACE: Duration = Duration::from_secs(5);

enum Running {
    Unit(String),
    Child(Child),
}

#[derive(Debug)]
pub struct Isolation {
    pub holder: u32,
    pub network: bool,
}

pub struct Session {
    prefix: String,
    exe: PathBuf,
    work: PathBuf,
    isolation: Option<Isolation>,
    running: BTreeMap<String, Running>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Session").field("prefix", &self.prefix).finish_non_exhaustive()
    }
}

fn pid_of(raw: u32) -> Option<Pid> {
    i32::try_from(raw).ok().and_then(Pid::from_raw)
}

pub fn terminate_group(child: &mut Child) {
    if let Some(pid) = pid_of(child.id()) {
        let _ = kill_process_group(pid, Signal::TERM);
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = kill_process_group(pid, Signal::KILL);
    }
    let _ = child.wait();
}

pub fn signal(pid: u32, signal: Signal) {
    if let Some(pid) = pid_of(pid) {
        let _ = kill_process(pid, signal);
    }
}

impl Session {
    pub fn new(prefix: &str, exe: &Path, work: &Path) -> Self {
        Self {
            prefix: prefix.to_owned(),
            exe: exe.to_path_buf(),
            work: work.to_path_buf(),
            isolation: None,
            running: BTreeMap::new(),
        }
    }

    pub fn set_isolation(&mut self, isolation: Isolation) {
        self.isolation = Some(isolation);
    }

    pub fn unit_name(&self, role: &str) -> String {
        format!("{}-{role}", self.prefix)
    }

    fn quiet_log(&self, role: &str) -> Result<File, LabError> {
        let path = self.work.join(format!("{role}.err"));
        File::create(&path).map_err(|error| LabError::io(path, error))
    }

    fn nsenter(&self) -> Result<Vec<String>, LabError> {
        let isolation = self
            .isolation
            .as_ref()
            .ok_or_else(|| LabError::invalid("a namespace step needs the agent's namespaces"))?;
        let mut argv = vec![
            "nsenter".to_owned(),
            "--target".to_owned(),
            isolation.holder.to_string(),
            "--user".to_owned(),
            "--mount".to_owned(),
        ];
        if isolation.network {
            argv.push("--net".to_owned());
        }
        argv.push("--preserve-credentials".to_owned());
        argv.push("--".to_owned());
        Ok(argv)
    }

    fn lab_argv(&self, args: &[String]) -> Vec<String> {
        let mut command = vec![self.exe.to_string_lossy().into_owned(), "workload".to_owned()];
        command.extend(args.iter().cloned());
        command
    }

    pub fn run(&self, place: Place, argv: &[String]) -> Result<(), LabError> {
        let mut full = match place {
            Place::Host => Vec::new(),
            Place::Namespace => self.nsenter()?,
        };
        full.extend(argv.iter().cloned());
        let (program, rest) =
            full.split_first().ok_or_else(|| LabError::invalid("empty command"))?;
        output(program, rest).map(|_| ())
    }

    pub fn run_lab(&self, place: Place, args: &[String]) -> Result<(), LabError> {
        self.run(place, &self.lab_argv(args))
    }

    pub fn start(&mut self, process: &Process, lifetime_seconds: u64) -> Result<(), LabError> {
        let key = process.role.clone();
        if let Some(properties) = &process.unit {
            let unit = self.unit_name(&process.role);
            let mut argv = vec![
                "--user".to_owned(),
                "--quiet".to_owned(),
                "--collect".to_owned(),
                format!("--unit={unit}"),
                "-p".to_owned(),
                format!("RuntimeMaxSec={lifetime_seconds}"),
                "-p".to_owned(),
                "StandardOutput=null".to_owned(),
                "-p".to_owned(),
                format!("StandardError=file:{}", self.work.join(format!("{unit}.err")).display()),
            ];
            for property in properties {
                argv.push("-p".to_owned());
                argv.push(property.clone());
            }
            argv.push("--".to_owned());
            argv.extend(self.lab_argv(&process.args));
            output("systemd-run", &argv)?;
            self.running.insert(key, Running::Unit(unit));
            return Ok(());
        }
        let mut full = match process.place {
            Place::Host => Vec::new(),
            Place::Namespace => self.nsenter()?,
        };
        full.extend(self.lab_argv(&process.args));
        let (program, rest) =
            full.split_first().ok_or_else(|| LabError::invalid("empty command"))?;
        let child = Command::new(program)
            .args(rest)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(self.quiet_log(&process.role)?)
            .process_group(0)
            .spawn()
            .map_err(|error| LabError::Command {
                program: program.clone(),
                detail: error.to_string(),
            })?;
        self.running.insert(key, Running::Child(child));
        Ok(())
    }

    pub fn stop(&mut self, role: &str) {
        match self.running.remove(role) {
            Some(Running::Unit(unit)) => stop_unit(&unit),
            Some(Running::Child(mut child)) => terminate_group(&mut child),
            None => {}
        }
    }

    pub fn stop_all(&mut self) {
        let roles: Vec<String> = self.running.keys().cloned().collect();
        for role in roles {
            self.stop(&role);
        }
    }
}

pub fn stop_unit(unit: &str) {
    let _ =
        output("systemctl", &["--user".to_owned(), "stop".to_owned(), format!("{unit}.service")]);
    let _ = output(
        "systemctl",
        &["--user".to_owned(), "reset-failed".to_owned(), format!("{unit}.service")],
    );
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop_all();
    }
}
