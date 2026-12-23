use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use sysora_agent::{
    CalibrationMode, Config, Liveness, SinkConfig, StateFileStatus, StatusError, StatusFile,
    StatusReport,
};
use sysora_cloud::{Environment, Sources};
use sysora_collectors::CollectorHealth;
use sysora_models::{MemoryBudget, ModelPack};
use sysora_observers::CalibrationState;
use sysora_telemetry::{Timestamp, count_as_f64};

use super::governance;
use crate::{CliError, ConfigSource, Context, Outcome, render};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Pass,
    Info,
    Warn,
    Fail,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Self::Pass => " ok ",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Fail => "FAIL",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    pub(crate) level: Level,
    pub(crate) name: String,
    pub(crate) detail: String,
}

impl Check {
    pub(super) fn new(level: Level, name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { level, name: name.into(), detail: detail.into() }
    }
}

pub(crate) fn execute(context: &Context, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let checks = diagnose(context, Timestamp::now());
    write_report(out, &checks)?;
    Ok(Outcome::from_success(checks.iter().all(|check| check.level != Level::Fail)))
}

pub(crate) fn diagnose(context: &Context, at: Timestamp) -> Vec<Check> {
    let config = &context.config;
    let environment = Environment::detect(&Sources::from_process(config.paths.clone()));
    let mut checks = vec![
        configuration_check(&context.source),
        Check::new(Level::Pass, "environment", environment.summary()),
    ];
    checks.extend(collector_checks(config, at));
    checks.extend(names_check(config));
    checks.extend(model_checks(config));
    checks.push(status_check(config, at));
    checks.extend(agent_checks(config, at));
    checks.push(sink_check(config));
    checks
}

fn agent_checks(config: &Config, at: Timestamp) -> Vec<Check> {
    if !config.status.enabled {
        return Vec::new();
    }
    let Ok(report) = StatusFile::new(&config.status.path).read() else {
        return Vec::new();
    };
    match report.liveness(at) {
        Liveness::Alive => {
            let mut checks = governance::checks(&report, at);
            checks.extend(calibration_checks(&report));
            checks
        }
        Liveness::Stale | Liveness::Stopped => governance::stopped(&report).into_iter().collect(),
    }
}

fn configuration_check(source: &ConfigSource) -> Check {
    match source {
        ConfigSource::File(_) => {
            Check::new(Level::Pass, "configuration", format!("valid ({source})"))
        }
        ConfigSource::Defaults => Check::new(
            Level::Info,
            "configuration",
            "built-in defaults, no file found, `sysora init` creates one",
        ),
    }
}

fn collector_checks(config: &Config, at: Timestamp) -> Vec<Check> {
    let mut collectors = config.collectors.build();
    crate::commands::snapshot::collect(&mut collectors, &config.paths, at);
    let statuses = collectors.status();
    let mut checks: Vec<Check> = statuses
        .iter()
        .map(|status| {
            let name = format!("collector {}", status.name);
            let detail = status
                .last_error
                .clone()
                .or_else(|| status.reason.as_ref().map(ToString::to_string))
                .unwrap_or_default();
            match status.health {
                CollectorHealth::Healthy if status.last_samples > 0 => {
                    Check::new(Level::Pass, name, format!("{} samples", status.last_samples))
                }
                CollectorHealth::Healthy => {
                    Check::new(Level::Pass, name, "ready, rates start on the second round")
                }
                CollectorHealth::Unavailable => Check::new(Level::Info, name, detail),
                CollectorHealth::Degraded => Check::new(Level::Warn, name, detail),
            }
        })
        .collect();
    let available = statuses.iter().any(|status| status.health != CollectorHealth::Unavailable);
    if !available {
        checks.push(Check::new(
            Level::Fail,
            "collectors",
            format!(
                "no data source is available, is /proc mounted at {}?",
                config.paths.proc().display()
            ),
        ));
    }
    checks
}

fn names_check(config: &Config) -> Option<Check> {
    let names = &config.collectors.cgroup.names;
    names.enabled.then(|| {
        let owner = fs::metadata(&names.socket).ok().map(|metadata| metadata.uid());
        names_verdict(&names.socket, owner)
    })
}

fn names_verdict(socket: &Path, owner: Option<u32>) -> Check {
    let socket = socket.display();
    match owner {
        Some(0) => Check::new(
            Level::Warn,
            "container names",
            format!(
                "on, and {socket} belongs to root: whoever can open it controls the host, so the agent's user holds root-equivalent access. Keep the setting off, or point `socket` at a read-only proxy, see docs/deployment.md#container-names"
            ),
        ),
        Some(uid) => Check::new(
            Level::Info,
            "container names",
            format!("on, through {socket}, which belongs to user {uid}"),
        ),
        None => Check::new(
            Level::Info,
            "container names",
            format!(
                "on, but {socket} cannot be read from here, the cgroup collector reports what it saw"
            ),
        ),
    }
}

fn model_checks(config: &Config) -> Vec<Check> {
    let models = &config.models;
    if !models.enabled {
        return vec![Check::new(Level::Info, "models", "disabled in the configuration")];
    }
    let pack = match ModelPack::open(&models.dir) {
        Ok(pack) => pack,
        Err(error) if error.is_missing() => {
            return vec![Check::new(
                Level::Info,
                "models",
                format!(
                    "no pack at {}, the agent runs on its statistical observers only",
                    models.dir.display()
                ),
            )];
        }
        Err(error) => return vec![Check::new(Level::Fail, "models", error.to_string())],
    };
    let report =
        pack.load_at(MemoryBudget::from_megabytes(models.memory_budget_mb), config.agent.interval);
    let mut checks = vec![Check::new(
        Level::Pass,
        "models",
        format!(
            "{} loaded, {} rejected, {} of {} in use",
            report.loaded.len(),
            report.rejected.len(),
            render::bytes(count_as_f64(report.used_bytes)),
            render::bytes(count_as_f64(report.budget_bytes))
        ),
    )];
    for rejected in &report.rejected {
        checks.push(Check::new(
            Level::Warn,
            format!("model {}", rejected.id),
            rejected.reason.to_string(),
        ));
    }
    for loaded in report.loaded.iter().filter(|loaded| loaded.entry.mode.is_shadow()) {
        checks.push(Check::new(
            Level::Info,
            format!("model {}", loaded.entry.id),
            "in shadow mode: scored and recorded, never alerts; compare it before promoting it",
        ));
    }
    if models.calibration == CalibrationMode::Host {
        checks.push(Check::new(
            Level::Info,
            "calibration",
            format!(
                "host: findings are held back for the first {}, then need the score above the pack threshold and above the {} quantile times {} learned on this host; state file {}",
                render::duration(models.warmup),
                models.host_quantile,
                models.host_margin,
                models.state.display()
            ),
        ));
    }
    checks
}

fn calibration_checks(report: &StatusReport) -> Vec<Check> {
    let Some(calibration) = &report.calibration else {
        return Vec::new();
    };
    let mut checks: Vec<Check> = calibration
        .outputs
        .iter()
        .map(|output| {
            let name = if output.output.is_empty() {
                format!("calibration {}", output.model)
            } else {
                format!("calibration {}/{}", output.model, output.output)
            };
            let level = match (output.state, output.can_alert) {
                (CalibrationState::Warming, _) => Level::Info,
                (CalibrationState::Learned, true) => Level::Pass,
                (CalibrationState::Learned, false) => Level::Warn,
            };
            Check::new(level, name, output.describe())
        })
        .collect();
    if let StateFileStatus::Ignored { reason } = &calibration.file {
        checks.push(Check::new(
            Level::Warn,
            "calibration state",
            format!("the saved state was ignored ({reason}), the outputs start warming again"),
        ));
    }
    if let Some(error) = &calibration.last_error {
        checks.push(Check::new(
            Level::Warn,
            "calibration state",
            format!("the learned state could not be saved: {error}"),
        ));
    }
    if calibration.ignored_entries > 0
        && !matches!(calibration.file, StateFileStatus::Ignored { .. })
    {
        checks.push(Check::new(
            Level::Info,
            "calibration state",
            format!(
                "{} saved entries were not used: the model, the warm-up or the quantile changed",
                calibration.ignored_entries
            ),
        ));
    }
    checks
}

fn status_check(config: &Config, at: Timestamp) -> Check {
    if !config.status.enabled {
        return Check::new(Level::Info, "status", "the status file is disabled");
    }
    let path = &config.status.path;
    match StatusFile::new(path).read() {
        Ok(report) => {
            let age = render::duration(at.duration_since(report.updated_at));
            match report.liveness(at) {
                Liveness::Alive => Check::new(
                    Level::Pass,
                    "status",
                    format!("the agent is running, updated {age} ago"),
                ),
                Liveness::Stale => {
                    Check::new(Level::Warn, "status", format!("stale, last updated {age} ago"))
                }
                Liveness::Stopped => Check::new(Level::Info, "status", "the agent has stopped"),
            }
        }
        Err(StatusError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            Check::new(
                Level::Info,
                "status",
                format!("no status file at {}, the agent is not running", path.display()),
            )
        }
        Err(error) => Check::new(Level::Warn, "status", error.to_string()),
    }
}

fn sink_check(config: &Config) -> Check {
    if config.sinks.is_empty() {
        return Check::new(Level::Warn, "sinks", "none configured, records are discarded");
    }
    let described: Vec<String> = config
        .sinks
        .iter()
        .map(|sink| match sink {
            SinkConfig::Stdout {} => "stdout".to_owned(),
            SinkConfig::File { path, max_bytes, keep } => format!(
                "file {} ({} per file, {keep} kept)",
                path.display(),
                render::bytes(count_as_f64(usize::try_from(*max_bytes).unwrap_or(usize::MAX)))
            ),
        })
        .collect();
    Check::new(Level::Info, "sinks", described.join(", "))
}

fn write_report(out: &mut dyn Write, checks: &[Check]) -> io::Result<()> {
    let width = checks.iter().map(|check| check.name.chars().count()).max().unwrap_or(0);
    for check in checks {
        writeln!(out, "[{}] {:<width$}  {}", check.level.tag(), check.name, check.detail)?;
    }
    let count = |level| checks.iter().filter(|check| check.level == level).count();
    writeln!(
        out,
        "\n{} passed, {} informational, {} warnings, {} failures",
        count(Level::Pass),
        count(Level::Info),
        count(Level::Warn),
        count(Level::Fail)
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use sysora_agent::{Agent, Config, ModelsConfig, StatusConfig};
    use sysora_host::HostPaths;
    use sysora_telemetry::Timestamp;

    use super::{Check, Level, diagnose, execute, names_check, names_verdict, write_report};
    use crate::testing::{Host, at, write_paced_pack, write_pack};
    use crate::{ConfigSource, Context, Outcome};

    fn context_for(dir: &Path) -> Context {
        Context {
            config: Config {
                paths: HostPaths::under(dir),
                status: StatusConfig { enabled: true, path: dir.join("status.json") },
                models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
                ..Config::default()
            },
            source: ConfigSource::Defaults,
        }
    }

    fn with_memory(dir: &Path) {
        fs::create_dir_all(dir.join("proc")).unwrap();
        fs::write(
            dir.join("proc/meminfo"),
            "MemTotal: 1000 kB\nMemAvailable: 500 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        )
        .unwrap();
    }

    fn with_cgroup(dir: &Path) {
        fs::create_dir_all(dir.join("sys/fs/cgroup")).unwrap();
        fs::write(dir.join("sys/fs/cgroup/cgroup.controllers"), "memory\n").unwrap();
        fs::create_dir_all(dir.join("proc/self")).unwrap();
        fs::write(dir.join("proc/self/cgroup"), "0::/\n").unwrap();
    }

    fn find<'a>(checks: &'a [Check], name: &str) -> &'a Check {
        checks.iter().find(|check| check.name == name).unwrap_or_else(|| panic!("no check {name}"))
    }

    #[test]
    fn a_host_with_memory_data_passes_and_skips_what_it_lacks() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let checks = diagnose(&context_for(dir.path()), Timestamp::from_unix_millis(1_000));
        assert_eq!(find(&checks, "configuration").level, Level::Info);
        assert_eq!(find(&checks, "collector memory").level, Level::Pass);
        assert_eq!(find(&checks, "collector pressure").level, Level::Info);
        assert_eq!(find(&checks, "models").level, Level::Info);
        assert_eq!(find(&checks, "status").level, Level::Info);
        assert!(checks.iter().all(|check| check.level != Level::Fail));
    }

    #[test]
    fn a_missing_file_points_to_the_setup_and_a_loaded_file_is_simply_valid() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let mut context = context_for(dir.path());
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        let defaults = find(&checks, "configuration");
        assert_eq!(defaults.level, Level::Info);
        assert!(defaults.detail.contains("sysora init"), "{}", defaults.detail);
        context.source = ConfigSource::File(dir.path().join("sysora.toml"));
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        let loaded = find(&checks, "configuration");
        assert_eq!(loaded.level, Level::Pass);
        assert_eq!(loaded.detail, format!("valid ({})", dir.path().join("sysora.toml").display()));
    }

    #[test]
    fn a_degraded_collector_is_a_warning_that_says_why() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        with_cgroup(dir.path());
        let mut context = context_for(dir.path());
        context.config.collectors.cgroup.paths = vec!["system.slice/docker-gone.scope".to_owned()];
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        let cgroup = find(&checks, "collector cgroup");
        assert_eq!(cgroup.level, Level::Warn);
        assert_eq!(
            cgroup.detail,
            "not_present: 1 configured cgroup directory not found: system.slice/docker-gone.scope"
        );
    }

    #[test]
    fn a_host_without_any_data_source_fails() {
        let dir = tempfile::tempdir().unwrap();
        let checks = diagnose(&context_for(dir.path()), Timestamp::from_unix_millis(1_000));
        assert_eq!(find(&checks, "collectors").level, Level::Fail);
        let mut out = Vec::new();
        assert_eq!(execute(&context_for(dir.path()), &mut out).unwrap(), Outcome::Failure);
    }

    #[test]
    fn container_names_add_a_check_only_when_on_and_a_root_socket_is_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        assert!(names_check(&config).is_none());
        let root = names_verdict(Path::new("/var/run/docker.sock"), Some(0));
        assert_eq!(root.level, Level::Warn);
        assert!(root.detail.contains("root-equivalent"), "{}", root.detail);
        let own = names_verdict(Path::new("/run/user/1000/podman/podman.sock"), Some(1000));
        assert_eq!(own.level, Level::Info);
        assert!(own.detail.contains("user 1000"), "{}", own.detail);
        config.collectors.cgroup.names.enabled = true;
        config.collectors.cgroup.names.socket = dir.path().join("absent.sock");
        let missing = names_check(&config).unwrap();
        assert_eq!((missing.level, missing.name.as_str()), (Level::Info, "container names"));
        fs::write(dir.path().join("present.sock"), "").unwrap();
        config.collectors.cgroup.names.socket = dir.path().join("present.sock");
        assert!(names_check(&config).unwrap().detail.contains("belongs to user"));
    }

    #[test]
    fn a_missing_pack_is_a_fact_and_a_good_pack_passes() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let mut context = context_for(dir.path());
        context.config.models = ModelsConfig {
            enabled: true,
            dir: dir.path().join("models"),
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        };
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        assert_eq!(find(&checks, "models").level, Level::Info);
        fs::create_dir_all(dir.path().join("models")).unwrap();
        write_pack(&dir.path().join("models"), false);
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        assert_eq!(find(&checks, "models").level, Level::Pass);
        assert!(find(&checks, "models").detail.starts_with("1 loaded, 0 rejected"));
    }

    #[test]
    fn host_calibration_is_described_in_the_configuration_checks() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let mut context = context_for(dir.path());
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ml/tests/fixtures/pack2");
        context.config.models = ModelsConfig {
            enabled: true,
            dir: pack,
            calibration: sysora_agent::CalibrationMode::Host,
            ..ModelsConfig::default()
        };
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        let calibration = find(&checks, "calibration");
        assert_eq!(calibration.level, Level::Info);
        assert!(
            calibration.detail.contains("held back for the first 1d"),
            "{}",
            calibration.detail
        );
        assert!(calibration.detail.contains("model-state.json"), "{}", calibration.detail);
        context.config.models.calibration = sysora_agent::CalibrationMode::Pack;
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        assert!(checks.iter().all(|check| check.name != "calibration"));
    }

    #[test]
    fn a_shadow_model_is_reported_as_scored_but_never_alerting() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let mut context = context_for(dir.path());
        context.config.agent.interval = std::time::Duration::from_secs(1);
        context.config.models = ModelsConfig {
            enabled: true,
            dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ml/tests/fixtures/pack2"),
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        };
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        assert!(find(&checks, "models").detail.starts_with("4 loaded, 0 rejected"));
        let shadow = find(&checks, "model gru-shadow");
        assert_eq!(shadow.level, Level::Info);
        assert!(shadow.detail.contains("shadow mode"), "{}", shadow.detail);
        assert!(checks.iter().all(|check| check.name != "model tcn-active"));
    }

    #[test]
    fn a_tampered_model_is_a_warning_naming_the_model() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let pack = dir.path().join("models");
        fs::create_dir_all(&pack).unwrap();
        write_pack(&pack, true);
        let mut context = context_for(dir.path());
        context.config.models = ModelsConfig {
            enabled: true,
            dir: pack,
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        };
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        assert_eq!(find(&checks, "model nano-memory").level, Level::Warn);
    }

    #[test]
    fn a_model_trained_for_another_interval_is_a_warning_with_both_intervals() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let pack = dir.path().join("models");
        fs::create_dir_all(&pack).unwrap();
        write_paced_pack(&pack, 1_000);
        let mut context = context_for(dir.path());
        context.config.models = ModelsConfig {
            enabled: true,
            dir: pack,
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        };
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        assert!(find(&checks, "models").detail.starts_with("0 loaded, 1 rejected"));
        let model = find(&checks, "model nano-memory");
        assert_eq!(model.level, Level::Warn);
        assert!(model.detail.contains("1000 ms apart"), "{}", model.detail);
        assert!(model.detail.contains("every 10000 ms"), "{}", model.detail);
    }

    #[test]
    fn a_running_agent_that_degraded_itself_is_a_warning_with_its_paused_sources() {
        let host = Host::new();
        let config = host.agent_config();
        let mut agent = Agent::new(config.clone()).unwrap();
        for round in 0..8 {
            host.set_cpu_ticks(round * 5_000);
            agent.tick(at(round));
        }
        let context = Context { config, source: ConfigSource::Defaults };
        let checks = diagnose(&context, at(8));
        assert_eq!(find(&checks, "status").level, Level::Pass);
        let governor = find(&checks, "governor");
        assert_eq!(governor.level, Level::Warn);
        assert!(governor.detail.starts_with("safe for "), "{}", governor.detail);
        assert_eq!(find(&checks, "source cgroup").level, Level::Warn);
        assert!(checks.iter().all(|check| check.level != Level::Fail));
    }

    #[test]
    fn a_calm_running_agent_adds_a_passing_governor_check_and_no_pause() {
        let host = Host::new();
        let config = host.run_agent(&[(30, 3)]);
        let context = Context { config, source: ConfigSource::Defaults };
        let checks = diagnose(&context, at(3));
        assert_eq!(find(&checks, "governor").level, Level::Pass);
        assert!(checks.iter().all(|check| !check.name.starts_with("source ")));
    }

    #[test]
    fn a_broken_manifest_fails_the_check() {
        let dir = tempfile::tempdir().unwrap();
        with_memory(dir.path());
        let pack = dir.path().join("models");
        fs::create_dir_all(&pack).unwrap();
        fs::write(pack.join("manifest.toml"), "schema = [").unwrap();
        let mut context = context_for(dir.path());
        context.config.models = ModelsConfig {
            enabled: true,
            dir: pack,
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        };
        let checks = diagnose(&context, Timestamp::from_unix_millis(1_000));
        assert_eq!(find(&checks, "models").level, Level::Fail);
    }

    #[test]
    fn the_report_aligns_names_and_counts_levels() {
        let checks = vec![
            Check::new(Level::Pass, "configuration", "valid"),
            Check::new(Level::Warn, "models", "none"),
            Check::new(Level::Fail, "collectors", "nothing"),
        ];
        let mut out = Vec::new();
        write_report(&mut out, &checks).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[ ok ] configuration  valid\n[warn] models         none\n[FAIL] collectors     nothing\n\n1 passed, 0 informational, 1 warnings, 1 failures\n"
        );
    }
}
