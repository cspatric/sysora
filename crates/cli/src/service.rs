use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use rustix::process::geteuid;
use sysora_agent::StatusFile;
use sysora_telemetry::Timestamp;
use thiserror::Error;

use crate::args::{ServiceCommand, ServiceInstallArgs, ServiceUninstallArgs};
use crate::backup::backup_path;
use crate::control::{ControlError, Lookup, ensure_status_writable, lookup};
use crate::process::Proc;
use crate::{CliError, ConfigSource, Context, Locations, Outcome};

pub const UNIT_NAME: &str = "sysora.service";
const DESCRIPTION: &str = "Sysora observer agent (installed by sysora service install)";
const MEMORY_MAX: &str = "256M";
const TASKS_MAX: u32 = 64;
const UNIT_MODE: u32 = 0o644;

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error(
        "the service runs as the user who installs it, so run this command as that user and not as root: for a service of the whole host use deploy/systemd/sysora.service"
    )]
    Root,
    #[error(
        "a service needs a configuration file to read again after a reboot: pass --config <file>, or run `sysora init` first"
    )]
    NeedsConfigFile,
    #[error("there is no directory for user units, set HOME or XDG_CONFIG_HOME")]
    NoUnitDirectory,
    #[error("{what} cannot go into a unit file: {value}")]
    Unsafe { what: &'static str, value: String },
    #[error("cannot resolve {}", .path.display())]
    Path {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot find the sysora binary that is running")]
    Executable(#[source] io::Error),
    #[error(
        "{} exists and was not written by `sysora service install`, pass --force to replace it (a backup is kept)",
        .0.display()
    )]
    Foreign(PathBuf),
    #[error("cannot write {}", .path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(
        "{0} was not found, so this host has no systemd to install a service into: use `sysora agent start`, or run `sysora run` under your own supervisor"
    )]
    Missing(&'static str),
    #[error("cannot run {program}")]
    Spawn {
        program: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("{program} {arguments} failed: {message}{}", hint(.program))]
    Failed { program: &'static str, arguments: String, message: String },
}

fn hint(program: &str) -> &'static str {
    if program == "systemctl" {
        ". This needs the systemd user manager: log in through a normal session, or ask an administrator to run `loginctl enable-linger` for your user"
    } else {
        ""
    }
}

pub(crate) trait Manager {
    fn systemctl(&self, arguments: &[&str]) -> Result<String, ServiceError>;
    fn loginctl(&self, arguments: &[&str]) -> Result<String, ServiceError>;
}

pub(crate) struct System;

impl Manager for System {
    fn systemctl(&self, arguments: &[&str]) -> Result<String, ServiceError> {
        run("systemctl", &[&["--user"][..], arguments].concat())
    }

    fn loginctl(&self, arguments: &[&str]) -> Result<String, ServiceError> {
        run("loginctl", arguments)
    }
}

fn run(program: &'static str, arguments: &[&str]) -> Result<String, ServiceError> {
    let output =
        Command::new(program).args(arguments).stdin(Stdio::null()).output().map_err(|source| {
            match source.kind() {
                io::ErrorKind::NotFound => ServiceError::Missing(program),
                _ => ServiceError::Spawn { program, source },
            }
        })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(ServiceError::Failed {
        program,
        arguments: arguments.join(" "),
        message: failure_text(&output),
    })
}

fn failure_text(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text =
        [stderr.trim(), stdout.trim()].into_iter().find(|text| !text.is_empty()).map_or_else(
            || output.status.to_string(),
            |text| text.lines().next().unwrap_or("").to_owned(),
        );
    text.chars().filter(|character| !character.is_control()).collect()
}

pub(crate) fn execute(
    command: &ServiceCommand,
    config: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let locations = Locations::from_process();
    match command {
        ServiceCommand::Install(args) => {
            install(&Context::load(config)?, args, &locations, &System, out)
        }
        ServiceCommand::Uninstall(args) => uninstall(args, &locations, &System, out),
        ServiceCommand::Status => status(&locations, &System, out),
    }
}

fn unit_path(locations: &Locations) -> Result<PathBuf, ServiceError> {
    locations
        .user_units()
        .map(|directory| directory.join(UNIT_NAME))
        .ok_or(ServiceError::NoUnitDirectory)
}

fn quote(path: &Path, what: &'static str) -> Result<String, ServiceError> {
    let text =
        path.to_str().filter(|text| !text.chars().any(char::is_control)).ok_or_else(|| {
            ServiceError::Unsafe { what, value: path.to_string_lossy().escape_debug().to_string() }
        })?;
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '%' => quoted.push_str("%%"),
            '$' => quoted.push_str("$$"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    Ok(quoted)
}

fn render(executable: &Path, config: &Path) -> Result<String, ServiceError> {
    let start = format!(
        "{} run --config {}",
        quote(executable, "the path of the sysora binary")?,
        quote(config, "the path of the configuration file")?
    );
    let mut unit = String::new();
    let _ = write!(
        unit,
        "[Unit]\nDescription={DESCRIPTION}\nDocumentation=https://github.com/cspatric/sysora\n\n\
         [Service]\nType=simple\nExecStart={start}\nExecReload=/bin/kill -HUP $MAINPID\n\
         Restart=on-failure\nRestartSec=5s\nTimeoutStopSec=15s\n\
         NoNewPrivileges=yes\nLockPersonality=yes\nRestrictRealtime=yes\nRestrictSUIDSGID=yes\n\
         MemoryMax={MEMORY_MAX}\nTasksMax={TASKS_MAX}\n\n\
         [Install]\nWantedBy=default.target\n"
    );
    Ok(unit)
}

fn written_by_us(text: &str) -> bool {
    text.lines().any(|line| line.strip_prefix("Description=") == Some(DESCRIPTION))
}

fn read_unit(path: &Path) -> Result<Option<String>, ServiceError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ServiceError::Write { path: path.to_path_buf(), source }),
    }
}

fn write_unit(path: &Path, text: &str) -> Result<(), ServiceError> {
    let failure = |source| ServiceError::Write { path: path.to_path_buf(), source };
    let directory = path.parent().ok_or(ServiceError::NoUnitDirectory)?;
    fs::create_dir_all(directory).map_err(failure)?;
    let temporary = directory.join(format!(".{UNIT_NAME}.{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(UNIT_MODE)
        .open(&temporary)
        .map_err(failure)?;
    if let Err(source) = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&temporary);
        return Err(failure(source));
    }
    fs::rename(&temporary, path).map_err(|source| {
        let _ = fs::remove_file(&temporary);
        failure(source)
    })
}

fn linger(manager: &dyn Manager, uid: &str) -> Option<bool> {
    manager
        .loginctl(&["show-user", uid, "--property=Linger", "--value"])
        .ok()
        .map(|text| text.trim() == "yes")
}

fn describe_linger(out: &mut dyn Write, lingering: Option<bool>) -> io::Result<()> {
    match lingering {
        Some(true) => writeln!(
            out,
            "Lingering is on, so the service starts at boot and keeps running when you log out."
        ),
        Some(false) => writeln!(
            out,
            "Lingering is off, so the service stops when you log out and does not start at boot. Run `loginctl enable-linger` once to change that, or run this command again with --enable-linger. Some hosts let only an administrator do it."
        ),
        None => writeln!(
            out,
            "Could not tell whether lingering is on: `loginctl show-user` shows it, and without it the service does not start at boot."
        ),
    }
}

pub(crate) fn install(
    context: &Context,
    args: &ServiceInstallArgs,
    locations: &Locations,
    manager: &dyn Manager,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if locations.is_root() {
        return Err(ServiceError::Root.into());
    }
    let ConfigSource::File(config) = &context.source else {
        return Err(ServiceError::NeedsConfigFile.into());
    };
    let config = std::path::absolute(config)
        .map_err(|source| ServiceError::Path { path: config.clone(), source })?;
    let executable = std::env::current_exe().map_err(ServiceError::Executable)?;
    let unit = render(&executable, &config)?;
    let path = unit_path(locations)?;
    let existing = read_unit(&path)?;
    let replaces_foreign =
        existing.as_deref().is_some_and(|text| text != unit && !written_by_us(text));
    if replaces_foreign && !args.force {
        return Err(ServiceError::Foreign(path).into());
    }
    if args.dry_run {
        writeln!(out, "Would write {}:\n\n{unit}", path.display())?;
        writeln!(out, "Then run: systemctl --user daemon-reload")?;
        writeln!(out, "          systemctl --user enable {UNIT_NAME}")?;
        if !args.no_start {
            writeln!(out, "          systemctl --user restart {UNIT_NAME}")?;
        }
        if args.enable_linger {
            writeln!(out, "          loginctl enable-linger")?;
        }
        return Ok(Outcome::Success);
    }
    if context.config.status.enabled {
        let file = StatusFile::new(&context.config.status.path);
        ensure_status_writable(&file)?;
        if !args.no_start {
            let found = lookup(&file, &Proc::system(), Timestamp::now())?;
            refuse_second_agent(found, file.path(), || service_pid(manager))?;
        }
    }
    if replaces_foreign {
        let backup = backup_path(&path, Timestamp::now());
        fs::copy(&path, &backup)
            .map_err(|source| ServiceError::Write { path: backup.clone(), source })?;
        writeln!(out, "Kept the unit that was there as {}.", backup.display())?;
    }
    write_unit(&path, &unit)?;
    manager.systemctl(&["daemon-reload"])?;
    manager.systemctl(&["enable", UNIT_NAME])?;
    if !args.no_start {
        manager.systemctl(&["restart", UNIT_NAME])?;
    }
    let uid = geteuid().as_raw().to_string();
    let mut lingering = linger(manager, &uid);
    if args.enable_linger && lingering != Some(true) {
        manager.loginctl(&["enable-linger", &uid])?;
        lingering = Some(true);
    }
    writeln!(out, "Installed {}.", path.display())?;
    writeln!(out, "  runs     {} run --config {}", executable.display(), config.display())?;
    writeln!(out, "  limits   {MEMORY_MAX} of memory and {TASKS_MAX} tasks")?;
    writeln!(
        out,
        "  started  {}",
        if args.no_start {
            "no, run `systemctl --user start sysora` when you want it"
        } else {
            "yes"
        }
    )?;
    writeln!(out, "  next     sysora service status")?;
    describe_linger(out, lingering)?;
    Ok(Outcome::Success)
}

pub(crate) fn uninstall(
    args: &ServiceUninstallArgs,
    locations: &Locations,
    manager: &dyn Manager,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let path = unit_path(locations)?;
    let Some(text) = read_unit(&path)? else {
        writeln!(out, "No user service is installed at {}.", path.display())?;
        return Ok(Outcome::Success);
    };
    if !written_by_us(&text) {
        return Err(ServiceError::Foreign(path).into());
    }
    if args.dry_run {
        writeln!(out, "Would run: systemctl --user disable --now {UNIT_NAME}")?;
        writeln!(out, "Would remove {}", path.display())?;
        writeln!(out, "Then run:  systemctl --user daemon-reload")?;
        return Ok(Outcome::Success);
    }
    manager.systemctl(&["disable", "--now", UNIT_NAME])?;
    fs::remove_file(&path).map_err(|source| ServiceError::Write { path: path.clone(), source })?;
    manager.systemctl(&["daemon-reload"])?;
    writeln!(out, "Stopped the service and removed {}.", path.display())?;
    Ok(Outcome::Success)
}

fn property<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')).unwrap_or("")
}

fn service_pid(manager: &dyn Manager) -> Option<u32> {
    let shown = manager.systemctl(&["show", UNIT_NAME, "--property=MainPID"]).ok()?;
    property(&shown, "MainPID").trim().parse::<u32>().ok().filter(|pid| *pid != 0)
}

fn refuse_second_agent(
    found: Lookup,
    status: &Path,
    service: impl FnOnce() -> Option<u32>,
) -> Result<(), ControlError> {
    match found {
        Lookup::Running { pid, .. } if Some(pid) != service() => {
            Err(ControlError::AlreadyRunning { pid })
        }
        Lookup::Unverified { reason } => {
            Err(ControlError::Unverified { path: status.to_path_buf(), reason })
        }
        _ => Ok(()),
    }
}

pub(crate) fn status(
    locations: &Locations,
    manager: &dyn Manager,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let path = unit_path(locations)?;
    let Some(text) = read_unit(&path)? else {
        writeln!(out, "unit     none at {}, `sysora service install` creates it", path.display())?;
        return Ok(Outcome::Failure);
    };
    let origin = if written_by_us(&text) {
        "written by sysora service install"
    } else {
        "not written by sysora"
    };
    writeln!(out, "unit     {} ({origin})", path.display())?;
    let shown = manager.systemctl(&[
        "show",
        UNIT_NAME,
        "--property=ActiveState",
        "--property=SubState",
        "--property=UnitFileState",
        "--property=MainPID",
    ])?;
    let active = property(&shown, "ActiveState");
    writeln!(
        out,
        "state    {active} ({}), {}, pid {}",
        property(&shown, "SubState"),
        property(&shown, "UnitFileState"),
        property(&shown, "MainPID")
    )?;
    let lingering = linger(manager, &geteuid().as_raw().to_string());
    describe_linger(out, lingering)?;
    Ok(Outcome::from_success(active == "active"))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};

    use sysora_agent::Config;

    use super::{
        DESCRIPTION, Manager, ServiceError, UNIT_NAME, install, quote, refuse_second_agent, render,
        service_pid, status, uninstall,
    };
    use crate::args::{ServiceInstallArgs, ServiceUninstallArgs};
    use crate::control::{ControlError, Lookup};
    use crate::process::Stat;
    use crate::{CliError, ConfigSource, Context, Locations, Outcome};

    struct Fake {
        calls: RefCell<Vec<String>>,
        linger: &'static str,
        failing: Option<&'static str>,
        active: &'static str,
    }

    impl Fake {
        fn new(linger: &'static str) -> Self {
            Self { calls: RefCell::new(Vec::new()), linger, failing: None, active: "active" }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl Manager for Fake {
        fn systemctl(&self, arguments: &[&str]) -> Result<String, ServiceError> {
            self.calls.borrow_mut().push(format!("systemctl {}", arguments.join(" ")));
            if self.failing == Some(arguments[0]) {
                return Err(ServiceError::Failed {
                    program: "systemctl",
                    arguments: arguments.join(" "),
                    message: "Failed to connect to bus".to_owned(),
                });
            }
            Ok(format!(
                "ActiveState={}\nSubState=running\nUnitFileState=enabled\nMainPID=4242\n",
                self.active
            ))
        }

        fn loginctl(&self, arguments: &[&str]) -> Result<String, ServiceError> {
            self.calls.borrow_mut().push(format!("loginctl {}", arguments.join(" ")));
            Ok(format!("{}\n", self.linger))
        }
    }

    fn locations(home: &Path) -> Locations {
        Locations::from_lookup(|name| (name == "HOME").then(|| home.to_path_buf()), false)
    }

    fn context(dir: &Path) -> Context {
        let mut config = Config::default();
        config.status.path = dir.join("status.json");
        Context { config, source: ConfigSource::File(dir.join("sysora.toml")) }
    }

    fn unit_file(home: &Path) -> PathBuf {
        home.join(".config/systemd/user").join(UNIT_NAME)
    }

    fn arguments() -> ServiceInstallArgs {
        ServiceInstallArgs { dry_run: false, no_start: false, force: false, enable_linger: false }
    }

    fn output(out: Vec<u8>) -> String {
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn an_agent_that_is_not_the_service_stops_the_install_and_the_service_itself_does_not() {
        let running = |pid| Lookup::Running { pid, stat: Stat { state: 'S', start_ticks: 1 } };
        let status = Path::new("/run/sysora/status.json");
        assert!(matches!(
            refuse_second_agent(running(77), status, || None),
            Err(ControlError::AlreadyRunning { pid: 77 })
        ));
        assert!(matches!(
            refuse_second_agent(running(77), status, || Some(78)),
            Err(ControlError::AlreadyRunning { pid: 77 })
        ));
        assert!(refuse_second_agent(running(77), status, || Some(77)).is_ok());
        assert!(refuse_second_agent(Lookup::Absent, status, || None).is_ok());
        assert!(refuse_second_agent(Lookup::Dead { pid: 5 }, status, || None).is_ok());
        let unverified = Lookup::Unverified { reason: "in another namespace".to_owned() };
        assert!(matches!(
            refuse_second_agent(unverified, status, || None),
            Err(ControlError::Unverified { .. })
        ));
    }

    #[test]
    fn the_main_pid_of_the_service_is_read_from_systemd_and_zero_means_none() {
        assert_eq!(service_pid(&Fake::new("yes")), Some(4242));
        let mut broken = Fake::new("yes");
        broken.failing = Some("show");
        assert_eq!(service_pid(&broken), None);
    }

    #[test]
    fn paths_are_quoted_so_that_spaces_percent_signs_and_variables_stay_literal() {
        assert_eq!(
            quote(Path::new("/opt/my tools/sysora"), "x").unwrap(),
            "\"/opt/my tools/sysora\""
        );
        assert_eq!(
            quote(Path::new("/a/%h/$HOME/\"q\"\\"), "x").unwrap(),
            "\"/a/%%h/$$HOME/\\\"q\\\"\\\\\""
        );
        let newline = quote(Path::new("/a\nExecStartPre=/bin/false"), "the path").unwrap_err();
        assert!(matches!(newline, ServiceError::Unsafe { .. }), "{newline}");
    }

    #[test]
    fn the_unit_runs_the_given_binary_with_the_given_file_and_limits_the_agent() {
        let unit =
            render(Path::new("/usr/bin/sysora"), Path::new("/home/ana/.config/sysora/sysora.toml"))
                .unwrap();
        assert!(unit.contains(
            "ExecStart=\"/usr/bin/sysora\" run --config \"/home/ana/.config/sysora/sysora.toml\"\n"
        ));
        for line in [
            "Restart=on-failure",
            "NoNewPrivileges=yes",
            "MemoryMax=256M",
            "TasksMax=64",
            "WantedBy=default.target",
        ] {
            assert!(unit.lines().any(|candidate| candidate == line), "{line}");
        }
        assert!(unit.contains(DESCRIPTION));
        assert!(!unit.contains("User="), "a user unit must not name a user");
    }

    #[test]
    fn install_writes_the_unit_reloads_enables_and_starts_it_and_says_how_lingering_stands() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Fake::new("no");
        let mut out = Vec::new();
        let outcome =
            install(&context(dir.path()), &arguments(), &locations(dir.path()), &manager, &mut out)
                .unwrap();
        assert_eq!(outcome, Outcome::Success);
        let text = fs::read_to_string(unit_file(dir.path())).unwrap();
        assert!(text.contains(DESCRIPTION) && text.contains("sysora.toml"));
        assert_eq!(
            manager
                .calls()
                .iter()
                .filter(|call| call.starts_with("systemctl"))
                .cloned()
                .collect::<Vec<_>>(),
            [
                "systemctl daemon-reload",
                "systemctl enable sysora.service",
                "systemctl restart sysora.service"
            ]
        );
        let printed = output(out);
        assert!(
            printed.contains("Installed ") && printed.contains("Lingering is off"),
            "{printed}"
        );
        assert!(!manager.calls().iter().any(|call| call.contains("enable-linger")));
    }

    #[test]
    fn a_dry_run_prints_the_unit_and_the_steps_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Fake::new("no");
        let mut args = arguments();
        args.dry_run = true;
        args.enable_linger = true;
        let mut out = Vec::new();
        install(&context(dir.path()), &args, &locations(dir.path()), &manager, &mut out).unwrap();
        let printed = output(out);
        assert!(
            printed.contains("[Service]") && printed.contains("loginctl enable-linger"),
            "{printed}"
        );
        assert_eq!(manager.calls(), Vec::<String>::new());
        assert!(!unit_file(dir.path()).exists());
    }

    #[test]
    fn no_start_enables_without_starting_and_enable_linger_asks_logind_only_when_it_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let mut args = arguments();
        args.no_start = true;
        args.enable_linger = true;
        let off = Fake::new("no");
        install(&context(dir.path()), &args, &locations(dir.path()), &off, &mut Vec::new())
            .unwrap();
        assert!(!off.calls().iter().any(|call| call.contains("restart")));
        assert!(off.calls().iter().any(|call| call.starts_with("loginctl enable-linger ")));
        let on = Fake::new("yes");
        let mut out = Vec::new();
        install(&context(dir.path()), &args, &locations(dir.path()), &on, &mut out).unwrap();
        assert!(!on.calls().iter().any(|call| call.contains("enable-linger")));
        assert!(output(out).contains("Lingering is on"));
    }

    #[test]
    fn defaults_without_a_file_and_root_are_refused_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Fake::new("no");
        let mut bare = context(dir.path());
        bare.source = ConfigSource::Defaults;
        let refused =
            install(&bare, &arguments(), &locations(dir.path()), &manager, &mut Vec::new())
                .unwrap_err();
        assert!(matches!(refused, CliError::Service(ServiceError::NeedsConfigFile)), "{refused}");
        let root =
            Locations::from_lookup(|name| (name == "HOME").then(|| dir.path().to_path_buf()), true);
        let refused = install(&context(dir.path()), &arguments(), &root, &manager, &mut Vec::new())
            .unwrap_err();
        assert!(matches!(refused, CliError::Service(ServiceError::Root)), "{refused}");
        assert_eq!(manager.calls(), Vec::<String>::new());
        assert!(!unit_file(dir.path()).exists());
    }

    #[test]
    fn a_unit_that_another_tool_wrote_is_kept_unless_forced_and_then_it_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = unit_file(dir.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[Unit]\nDescription=mine\n").unwrap();
        let manager = Fake::new("yes");
        let refused = install(
            &context(dir.path()),
            &arguments(),
            &locations(dir.path()),
            &manager,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(refused, CliError::Service(ServiceError::Foreign(_))), "{refused}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "[Unit]\nDescription=mine\n");
        let mut args = arguments();
        args.force = true;
        let mut out = Vec::new();
        install(&context(dir.path()), &args, &locations(dir.path()), &manager, &mut out).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(DESCRIPTION));
        let backups: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.contains(".bak-"))
            .collect();
        assert_eq!(backups.len(), 1, "{backups:?}");
        assert!(output(out).contains("Kept the unit that was there"));
    }

    #[test]
    fn running_install_again_replaces_its_own_unit_without_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Fake::new("yes");
        for _ in 0..2 {
            install(
                &context(dir.path()),
                &arguments(),
                &locations(dir.path()),
                &manager,
                &mut Vec::new(),
            )
            .unwrap();
        }
        let entries = fs::read_dir(unit_file(dir.path()).parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1);
    }

    #[test]
    fn a_systemctl_failure_names_the_command_and_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut manager = Fake::new("no");
        manager.failing = Some("enable");
        let error = install(
            &context(dir.path()),
            &arguments(),
            &locations(dir.path()),
            &manager,
            &mut Vec::new(),
        )
        .unwrap_err();
        let text = crate::report(&error);
        assert!(
            text.contains("systemctl enable sysora.service failed: Failed to connect to bus"),
            "{text}"
        );
        assert!(text.contains("systemd user manager"), "{text}");
    }

    #[test]
    fn uninstall_stops_removes_and_reloads_and_refuses_a_unit_it_did_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Fake::new("yes");
        let mut out = Vec::new();
        uninstall(
            &ServiceUninstallArgs { dry_run: false },
            &locations(dir.path()),
            &manager,
            &mut out,
        )
        .unwrap();
        assert!(output(out).contains("No user service is installed"));
        install(
            &context(dir.path()),
            &arguments(),
            &locations(dir.path()),
            &manager,
            &mut Vec::new(),
        )
        .unwrap();
        let removing = Fake::new("yes");
        uninstall(
            &ServiceUninstallArgs { dry_run: true },
            &locations(dir.path()),
            &removing,
            &mut Vec::new(),
        )
        .unwrap();
        assert!(removing.calls().is_empty() && unit_file(dir.path()).exists());
        uninstall(
            &ServiceUninstallArgs { dry_run: false },
            &locations(dir.path()),
            &removing,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(
            removing.calls(),
            ["systemctl disable --now sysora.service", "systemctl daemon-reload"]
        );
        assert!(!unit_file(dir.path()).exists());
        fs::create_dir_all(unit_file(dir.path()).parent().unwrap()).unwrap();
        fs::write(unit_file(dir.path()), "[Unit]\nDescription=mine\n").unwrap();
        let refused = uninstall(
            &ServiceUninstallArgs { dry_run: false },
            &locations(dir.path()),
            &removing,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(refused, CliError::Service(ServiceError::Foreign(_))), "{refused}");
        assert!(unit_file(dir.path()).exists());
    }

    #[test]
    fn status_reports_the_unit_the_state_and_lingering_and_fails_unless_it_is_active() {
        let dir = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        let missing = status(&locations(dir.path()), &Fake::new("no"), &mut out).unwrap();
        assert_eq!(missing, Outcome::Failure);
        assert!(output(out).contains("unit     none at"));
        install(
            &context(dir.path()),
            &arguments(),
            &locations(dir.path()),
            &Fake::new("yes"),
            &mut Vec::new(),
        )
        .unwrap();
        let mut out = Vec::new();
        let running = status(&locations(dir.path()), &Fake::new("yes"), &mut out).unwrap();
        assert_eq!(running, Outcome::Success);
        let printed = output(out);
        assert!(printed.contains("state    active (running), enabled, pid 4242"), "{printed}");
        assert!(
            printed.contains("written by sysora service install")
                && printed.contains("Lingering is on"),
            "{printed}"
        );
        let mut stopped = Fake::new("no");
        stopped.active = "inactive";
        assert_eq!(
            status(&locations(dir.path()), &stopped, &mut Vec::new()).unwrap(),
            Outcome::Failure
        );
    }
}
