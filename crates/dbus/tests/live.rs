use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use sysora_dbus::systemd;
use sysora_dbus::{Connection, ConnectionSettings};

const SYSTEM_BUS: &str = "/run/dbus/system_bus_socket";

#[test]
#[ignore = "needs a running systemd and a system bus"]
fn the_system_bus_lists_units_and_service_properties() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let started = Instant::now();
    let mut connection =
        Connection::open(Path::new(SYSTEM_BUS), ConnectionSettings::default(), deadline).unwrap();
    let connected = started.elapsed();
    let list = systemd::list_units(&mut connection, 100_000, deadline).unwrap();
    let listed = started.elapsed();
    let mut by_state: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in &list.entries {
        *by_state.entry(entry.active_state.as_str()).or_default() += 1;
    }
    let services: Vec<&str> = list
        .entries
        .iter()
        .filter(|entry| entry.name.ends_with(".service") && entry.active_state == "active")
        .take(48)
        .map(|entry| entry.object_path.as_str())
        .collect();
    let reads = systemd::read_service_states(&mut connection, &services, deadline);
    let finished = started.elapsed();
    let with_restarts = reads.states.iter().filter(|state| state.restarts.is_some()).count();
    let with_result = reads.states.iter().filter(|state| state.result.is_some()).count();
    let with_time = reads.states.iter().filter(|state| state.active_enter_micros.is_some()).count();
    println!("units listed: {} (kept {})", list.total, list.entries.len());
    println!("by active state: {by_state:?}");
    println!(
        "service states read: {} of {} requested (NRestarts {with_restarts}, Result {with_result}, ActiveEnterTimestamp {with_time}), interrupted: {:?}",
        reads.states.len(),
        services.len(),
        reads.interrupted.as_ref().map(ToString::to_string),
    );
    println!("connect {connected:?}, list {listed:?}, properties {finished:?}");
    assert!(list.total > 0);
    assert_eq!(list.total, list.entries.len());
    assert!(reads.interrupted.is_none());
    assert_eq!(reads.states.len(), services.len());
}
