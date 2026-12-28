use std::fs;
use std::path::Path;

use sysora_host::HostPaths;

use super::*;

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn quiet_host(root: &Path) {
    write(root, "etc/machine-id", "0123456789abcdef0123456789abcdef\n");
    write(root, "proc/loadavg", "0.10 0.10 0.10 1/100 1\n");
    write(root, "proc/meminfo", "MemTotal: 16000000 kB\nMemAvailable: 12000000 kB\n");
    write(root, "sys/devices/system/cpu/online", "0-7\n");
    write(root, "sys/fs/cgroup/system.slice/cron.service/cgroup.events", "populated 1\n");
}

fn guard(root: &Path) -> Guard {
    let marker = root.join("marker.toml");
    Marker::create(&marker, &HostPaths::under(root), "test").unwrap();
    Guard::new(true, marker)
}

#[test]
fn a_quiet_marked_host_passes() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let report = guard(dir.path()).check(&HostPaths::under(dir.path())).unwrap();
    assert!(report.observations.iter().all(|observation| !observation.tripped));
    assert_eq!(report.state.running_services, 1);
}

#[test]
fn the_flag_is_required() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let mut guard = guard(dir.path());
    guard.flagged = false;
    assert!(matches!(guard.check(&HostPaths::under(dir.path())), Err(GuardError::NotFlagged)));
}

#[test]
fn the_marker_is_required() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let guard = Guard::new(true, dir.path().join("absent.toml"));
    assert!(matches!(guard.check(&HostPaths::under(dir.path())), Err(GuardError::NoMarker(_))));
}

#[test]
fn a_marker_from_another_host_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let guard = guard(dir.path());
    write(dir.path(), "etc/machine-id", "ffffffffffffffffffffffffffffffff\n");
    assert!(matches!(
        guard.check(&HostPaths::under(dir.path())),
        Err(GuardError::MarkerForAnotherHost(_))
    ));
}

#[test]
fn a_marker_with_unknown_keys_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let host = host_identity(&HostPaths::under(dir.path()));
    let marker = dir.path().join("marker.toml");
    fs::write(&marker, format!("schema = 1\nhost = \"{host}\"\nnote = \"x\"\nextra = 1\n"))
        .unwrap();
    assert!(matches!(
        Guard::new(true, marker).check(&HostPaths::under(dir.path())),
        Err(GuardError::BadMarker { .. })
    ));
}

#[test]
fn a_marker_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let marker = dir.path().join("marker.toml");
    let paths = HostPaths::under(dir.path());
    Marker::create(&marker, &paths, "first").unwrap();
    assert!(matches!(Marker::create(&marker, &paths, "second"), Err(GuardError::MarkerExists(_))));
    assert!(fs::read_to_string(&marker).unwrap().contains("first"));
}

#[test]
fn container_scopes_with_processes_refuse_the_host() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let id = "a".repeat(64);
    write(
        dir.path(),
        &format!("sys/fs/cgroup/system.slice/docker-{id}.scope/cgroup.events"),
        "populated 1\n",
    );
    let error = guard(dir.path()).check(&HostPaths::under(dir.path())).unwrap_err();
    assert!(error.to_string().contains("container-runtime"));
}

#[test]
fn stopped_container_scopes_do_not_count() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let id = "b".repeat(64);
    write(
        dir.path(),
        &format!("sys/fs/cgroup/system.slice/docker-{id}.scope/cgroup.events"),
        "populated 0\n",
    );
    assert!(guard(dir.path()).check(&HostPaths::under(dir.path())).is_ok());
}

#[test]
fn kubernetes_pods_refuse_the_host() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    write(dir.path(), "sys/fs/cgroup/kubepods.slice/cgroup.events", "populated 1\n");
    assert!(guard(dir.path()).check(&HostPaths::under(dir.path())).is_err());
}

#[test]
fn many_services_refuse_the_host() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    for index in 0..70 {
        write(
            dir.path(),
            &format!("sys/fs/cgroup/system.slice/unit{index}.service/cgroup.events"),
            "populated 1\n",
        );
    }
    let error = guard(dir.path()).check(&HostPaths::under(dir.path())).unwrap_err();
    assert!(error.to_string().contains("service-count"));
}

#[test]
fn public_listeners_refuse_the_host_but_loopback_does_not() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    let guard = guard(dir.path());
    let header = "  sl  local_address rem_address   st\n";
    let loopback = "   0: 0100007F:1F90 00000000:0000 0A 0:0 00:00000000 0 0 1 1 0\n";
    write(dir.path(), "proc/net/tcp", &format!("{header}{loopback}"));
    assert!(guard.check(&HostPaths::under(dir.path())).is_ok());
    let mut rows = String::new();
    for port in ["0050", "01BB", "1F90", "0016"] {
        rows.extend(["   0: 00000000:", port, " 00000000:0000 0A 0:0 00:00000000 0 0 1 1 0\n"]);
    }
    let lines = format!("{header}{rows}");
    write(dir.path(), "proc/net/tcp", &lines);
    let error = guard.check(&HostPaths::under(dir.path())).unwrap_err();
    assert!(error.to_string().contains("public-listeners"));
}

#[test]
fn high_load_refuses_the_host() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    write(dir.path(), "proc/loadavg", "9.00 5.00 3.00 1/100 1\n");
    let error = guard(dir.path()).check(&HostPaths::under(dir.path())).unwrap_err();
    assert!(error.to_string().contains("high-load"));
}

#[test]
fn unreadable_state_refuses_the_host() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "etc/machine-id", "0123456789abcdef0123456789abcdef\n");
    let error = guard(dir.path()).check(&HostPaths::under(dir.path())).unwrap_err();
    assert!(error.to_string().contains("high-load"));
    assert!(error.to_string().contains("low-memory"));
}

#[test]
fn low_memory_refuses_the_host() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    write(dir.path(), "proc/meminfo", "MemTotal: 16000000 kB\nMemAvailable: 900000 kB\n");
    let error = guard(dir.path()).check(&HostPaths::under(dir.path())).unwrap_err();
    assert!(error.to_string().contains("low-memory"));
}

#[test]
fn an_acceptance_with_a_reason_lets_the_rule_pass_and_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    quiet_host(dir.path());
    write(dir.path(), "proc/loadavg", "9.00 5.00 3.00 1/100 1\n");
    let mut guard = guard(dir.path());
    guard.accepted.push(Acceptance::parse("high-load=shared laptop").unwrap());
    let report = guard.check(&HostPaths::under(dir.path())).unwrap();
    assert_eq!(report.accepted.len(), 1);
    assert_eq!(report.accepted[0].reason, "shared laptop");
}

#[test]
fn an_acceptance_needs_a_known_rule_and_a_reason() {
    assert!(matches!(Acceptance::parse("high-load"), Err(GuardError::AcceptanceWithoutReason(_))));
    assert!(matches!(
        Acceptance::parse("high-load= "),
        Err(GuardError::AcceptanceWithoutReason(_))
    ));
    assert!(matches!(Acceptance::parse("marker=ok"), Err(GuardError::NotAcceptable(_))));
}

#[test]
fn cpu_lists_are_counted() {
    assert_eq!(observe(&HostPaths::under("/nonexistent-root-for-test")).cpus, 0);
}
