use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_agent::{Config, ConfigError, LogFormat, SinkConfig};

const HOST: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/config/sysora.toml"));
const KUBERNETES: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/kubernetes/sysora.toml"));
const UNIT: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/systemd/sysora.service"));

fn host() -> Result<Config, ConfigError> {
    Config::from_toml(HOST)
}

fn kubernetes() -> Result<Config, ConfigError> {
    Config::from_toml(KUBERNETES)
}

fn unit_declares(line: &str) -> bool {
    UNIT.lines().any(|candidate| candidate == line)
}

#[test]
fn the_host_example_parses_and_validates() {
    let config = host().unwrap();
    assert!(config.validate().is_ok());
    assert_eq!(config.agent.interval, Duration::from_secs(10));
    assert_eq!(config.paths, Config::default().paths);
    assert_eq!(config.logging.format, LogFormat::Text);
}

#[test]
fn the_host_example_writes_to_stdout_and_to_a_rotating_file() {
    assert_eq!(
        host().unwrap().sinks,
        [
            SinkConfig::Stdout {},
            SinkConfig::File {
                path: PathBuf::from("/var/log/sysora/records.jsonl"),
                max_bytes: 33_554_432,
                keep: 5,
            },
        ]
    );
}

#[test]
fn the_host_example_stays_inside_the_directories_the_unit_provides() {
    let config = host().unwrap();
    assert!(unit_declares("RuntimeDirectory=sysora"));
    assert!(unit_declares("LogsDirectory=sysora"));
    assert!(UNIT.contains("--config /etc/sysora/sysora.toml"));
    assert!(config.status.enabled);
    assert!(config.status.path.starts_with("/run/sysora"));
    assert!(matches!(
        config.sinks.as_slice(),
        [_, SinkConfig::File { path, .. }] if path.starts_with("/var/log/sysora")
    ));
}

#[test]
fn the_host_example_keeps_its_baselines_in_the_state_directory_of_the_unit() {
    let config = host().unwrap();
    assert!(unit_declares("StateDirectory=sysora"));
    assert!(config.store.baselines.enabled);
    assert!(config.store.baselines.path.starts_with("/var/lib/sysora"));
}

#[test]
fn the_unit_reloads_the_agent_with_sighup() {
    assert!(unit_declares("ExecReload=/bin/kill -HUP $MAINPID"));
}

#[test]
fn the_kubernetes_example_parses_and_validates() {
    let config = kubernetes().unwrap();
    assert!(config.validate().is_ok());
    assert_eq!(config.agent.interval, Duration::from_secs(10));
}

#[test]
fn the_kubernetes_example_observes_the_node_through_the_host_mounts() {
    let config = kubernetes().unwrap();
    assert_eq!(config.paths.root(), Path::new("/host"));
    assert_eq!(config.paths.sys(), Path::new("/host/sys"));
    assert_eq!(config.paths.proc(), Path::new("/proc"));
    assert_eq!(config.collectors.filesystem.mounts_file, "1/mounts");
}

#[test]
fn the_kubernetes_example_logs_json_and_writes_records_to_stdout_only() {
    let config = kubernetes().unwrap();
    assert_eq!(config.logging.format, LogFormat::Json);
    assert_eq!(config.sinks, [SinkConfig::Stdout {}]);
}

#[test]
fn the_kubernetes_example_keeps_the_status_file_in_the_memory_volume() {
    let config = kubernetes().unwrap();
    assert!(config.status.enabled);
    assert_eq!(config.status.path, Path::new("/run/sysora/status.json"));
}
