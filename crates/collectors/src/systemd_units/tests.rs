#![cfg(feature = "dbus")]

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use sysora_dbus::DbusError;
use sysora_dbus::fake::{FakeBus, FakeUnit, Session};
use sysora_telemetry::{CapabilityState, Reason, ReasonCode, Sample};

use super::SystemdUnitsCollector;
use super::SystemdUnitsSettings;
use super::collect::collect_error;
use crate::testing::{FakeHost, count, has, value, value_where};
use crate::{CollectContext, Collector, Note};

const SOCKET: &str = "/run/dbus/system_bus_socket";
const ACCESS_DENIED: &str = "org.freedesktop.DBus.Error.AccessDenied";

fn socket(host: &FakeHost) -> PathBuf {
    host.paths().host_path(SOCKET)
}

fn settings() -> SystemdUnitsSettings {
    SystemdUnitsSettings { timeout: Duration::from_secs(2), ..SystemdUnitsSettings::default() }
}

fn unit(name: &str, active: &str, sub: &str) -> FakeUnit {
    FakeUnit::service(name, active, sub)
}

#[derive(Default)]
struct Taken {
    signals: Vec<(String, CapabilityState)>,
    degradations: Vec<Reason>,
}

fn taken(context: &CollectContext<'_>) -> Taken {
    let mut found = Taken::default();
    for note in context.notes().take() {
        match note {
            Note::Signal { key, state, .. } => found.signals.push((key.name().to_owned(), state)),
            Note::Degrade(reason) => found.degradations.push(reason),
            Note::Interrupt { .. } => {}
        }
    }
    found
}

fn round(
    collector: &mut SystemdUnitsCollector,
    host: &FakeHost,
    seconds: u64,
) -> (Vec<Sample>, Taken) {
    let context = host.context(seconds);
    let samples = collector.collect(&context).unwrap();
    (samples, taken(&context))
}

fn mixed_units() -> Vec<FakeUnit> {
    vec![
        unit("a.service", "active", "running"),
        unit("b.service", "failed", "failed").result("exit-code"),
        unit("c.service", "activating", "auto-restart").restarts(2).entered_at(970_000_000),
        unit("d.socket", "active", "listening"),
        unit("e.mount", "inactive", "dead"),
        unit("f.service", "inactive", "dead"),
        unit("g.target", "active", "active"),
        unit("h.service", "failed", "failed").result("timeout"),
        unit("i.timer", "failed", "failed"),
        unit("j.device", "weird", "plugged"),
    ]
}

#[test]
fn a_census_counts_units_by_state_and_failures_by_result() {
    let host = FakeHost::new();
    let _bus = FakeBus::systemd(&socket(&host), mixed_units()).unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let (samples, notes) = round(&mut collector, &host, 1_000);
    let state = |name| value_where(&samples, "systemd.units", "state", name);
    assert_eq!(state("active"), 3.0);
    assert_eq!(state("inactive"), 2.0);
    assert_eq!(state("failed"), 3.0);
    assert_eq!(state("activating"), 1.0);
    assert_eq!(state("other"), 1.0);
    assert_eq!(state("reloading"), 0.0);
    assert_eq!(count(&samples, "systemd.units"), 9);
    assert_eq!(value(&samples, "systemd.failed_units"), 3.0);
    assert_eq!(value(&samples, "systemd.restarting_units"), 1.0);
    assert_eq!(value(&samples, "systemd.tracked_units"), 5.0);
    assert_eq!(value(&samples, "systemd.units_refreshed"), 5.0);
    let result = |name| value_where(&samples, "systemd.failed_units_by_result", "result", name);
    assert_eq!(result("exit-code"), 1.0);
    assert_eq!(result("timeout"), 1.0);
    assert_eq!(result("not_service"), 1.0);
    assert_eq!(count(&samples, "systemd.failed_units_by_result"), 3);
    assert_eq!(value(&samples, "systemd.units_started_recently"), 1.0);
    assert_eq!(notes.degradations, Vec::<Reason>::new());
    assert_eq!(notes.signals, Vec::<(String, CapabilityState)>::new());
}

#[test]
fn unit_names_never_appear_unless_the_operator_asks_for_them() {
    let host = FakeHost::new();
    let _bus = FakeBus::systemd(&socket(&host), mixed_units()).unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let (samples, _) = round(&mut collector, &host, 1_000);
    for name in ["systemd.unit_failed", "systemd.unit_restarts", "systemd.unit_age_seconds"] {
        assert!(!has(&samples, name), "{name}");
    }
    assert!(samples.iter().all(|sample| sample.labels.get("unit").is_none()));
}

#[test]
fn named_units_are_failed_restarting_or_flapping_and_carry_their_counters() {
    let host = FakeHost::new();
    let _bus = FakeBus::systemd(&socket(&host), mixed_units()).unwrap();
    let mut collector =
        SystemdUnitsCollector::new(SystemdUnitsSettings { unit_names: true, ..settings() });
    let (samples, _) = round(&mut collector, &host, 1_000);
    let failed = |name| value_where(&samples, "systemd.unit_failed", "unit", name);
    assert_eq!(failed("b.service"), 1.0);
    assert_eq!(failed("h.service"), 1.0);
    assert_eq!(failed("i.timer"), 1.0);
    assert_eq!(count(&samples, "systemd.unit_failed"), 3);
    assert_eq!(value_where(&samples, "systemd.unit_restarts", "unit", "c.service"), 2.0);
    assert_eq!(value_where(&samples, "systemd.unit_restarts", "unit", "b.service"), 0.0);
    assert_eq!(count(&samples, "systemd.unit_restarts"), 3);
    let age = value_where(&samples, "systemd.unit_age_seconds", "unit", "c.service");
    assert!((age - 30.0).abs() < 1e-6, "{age}");
    assert_eq!(count(&samples, "systemd.unit_age_seconds"), 1);
}

#[test]
fn named_units_are_capped_and_names_that_are_not_plain_text_are_left_out() {
    let host = FakeHost::new();
    let mut units: Vec<FakeUnit> =
        (1..=5).map(|index| unit(&format!("u{index}.service"), "failed", "failed")).collect();
    units.push(unit("bad name.service", "failed", "failed"));
    let _bus = FakeBus::systemd(&socket(&host), units).unwrap();
    let mut collector = SystemdUnitsCollector::new(SystemdUnitsSettings {
        unit_names: true,
        max_named_units: 2,
        ..settings()
    });
    let (samples, _) = round(&mut collector, &host, 1_000);
    assert_eq!(value(&samples, "systemd.failed_units"), 6.0);
    assert_eq!(count(&samples, "systemd.unit_failed"), 2);
    assert!(samples.iter().all(|sample| sample.labels.get("unit") != Some("bad name.service")));
}

#[test]
fn restart_counters_become_flapping_units_across_rounds() {
    let host = FakeHost::new();
    let bus = FakeBus::systemd(
        &socket(&host),
        vec![unit("a.service", "active", "running"), unit("b.service", "active", "running")],
    )
    .unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());

    let (samples, _) = round(&mut collector, &host, 0);
    assert!(!has(&samples, "systemd.flapping_units"));
    assert!(!has(&samples, "systemd.restarts_in_window"));

    bus.update_units(|units| units[0].restarts = Some(1));
    let (samples, _) = round(&mut collector, &host, 60);
    assert_eq!(value(&samples, "systemd.flapping_units"), 0.0);
    assert_eq!(value(&samples, "systemd.restarts_in_window"), 1.0);

    bus.update_units(|units| units[0].restarts = Some(4));
    let (samples, _) = round(&mut collector, &host, 120);
    assert_eq!(value(&samples, "systemd.flapping_units"), 1.0);
    assert_eq!(value(&samples, "systemd.restarts_in_window"), 4.0);

    let (samples, _) = round(&mut collector, &host, 1_000);
    assert!(!has(&samples, "systemd.flapping_units"));
    assert!(!has(&samples, "systemd.restarts_in_window"));
}

#[test]
fn a_restart_counter_that_goes_down_starts_a_new_history() {
    let host = FakeHost::new();
    let bus =
        FakeBus::systemd(&socket(&host), vec![unit("a.service", "active", "running").restarts(50)])
            .unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    round(&mut collector, &host, 0);
    bus.update_units(|units| units[0].restarts = Some(2));
    let (samples, _) = round(&mut collector, &host, 60);
    assert!(!has(&samples, "systemd.restarts_in_window"));
    bus.update_units(|units| units[0].restarts = Some(3));
    let (samples, _) = round(&mut collector, &host, 120);
    assert_eq!(value(&samples, "systemd.restarts_in_window"), 1.0);
}

#[test]
fn services_that_started_inside_the_window_are_counted() {
    let host = FakeHost::new();
    let units = vec![
        unit("a.service", "active", "running").entered_at(990_000_000),
        unit("b.service", "active", "running").entered_at(100_000_000),
        unit("c.service", "active", "running"),
    ];
    let _bus = FakeBus::systemd(&socket(&host), units).unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let (samples, _) = round(&mut collector, &host, 1_000);
    assert_eq!(value(&samples, "systemd.units_started_recently"), 1.0);
}

#[test]
fn only_read_only_methods_reach_the_bus_and_every_round_connects_again() {
    let host = FakeHost::new();
    let bus = FakeBus::systemd(&socket(&host), mixed_units()).unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    round(&mut collector, &host, 0);
    round(&mut collector, &host, 10);
    assert_eq!(bus.connections(), 2);
    let calls = bus.calls();
    let allowed = [
        "org.freedesktop.DBus.Hello",
        "org.freedesktop.systemd1.Manager.ListUnits",
        "org.freedesktop.DBus.Properties.Get",
    ];
    assert!(calls.iter().all(|call| allowed.contains(&call.as_str())), "{calls:?}");
    let listed = calls.iter().filter(|call| call.ends_with("ListUnits")).count();
    assert_eq!(listed, 2);
}

#[test]
fn a_unit_list_over_the_limit_is_classified_in_part_and_says_so() {
    let host = FakeHost::new();
    let units: Vec<FakeUnit> =
        (0..10).map(|index| unit(&format!("u{index}.service"), "active", "running")).collect();
    let _bus = FakeBus::systemd(&socket(&host), units).unwrap();
    let mut collector =
        SystemdUnitsCollector::new(SystemdUnitsSettings { max_units: 4, ..settings() });
    let (samples, notes) = round(&mut collector, &host, 0);
    assert_eq!(value_where(&samples, "systemd.units", "state", "active"), 4.0);
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(notes.degradations[0].detail.contains("10 units are listed"));
    assert!(notes.degradations[0].detail.contains("first 4"));
}

#[test]
fn failed_services_beyond_the_property_budget_are_counted_not_hidden() {
    let host = FakeHost::new();
    let units: Vec<FakeUnit> = (0..6)
        .map(|index| unit(&format!("u{index}.service"), "failed", "failed").result("exit-code"))
        .collect();
    let bus = FakeBus::systemd(&socket(&host), units).unwrap();
    let mut collector =
        SystemdUnitsCollector::new(SystemdUnitsSettings { max_property_units: 4, ..settings() });
    let (samples, notes) = round(&mut collector, &host, 0);
    assert_eq!(value(&samples, "systemd.failed_units"), 6.0);
    assert_eq!(value(&samples, "systemd.units_refreshed"), 4.0);
    let result = |name| value_where(&samples, "systemd.failed_units_by_result", "result", name);
    assert_eq!(result("exit-code"), 4.0);
    assert_eq!(result("unknown"), 2.0);
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(notes.degradations[0].detail.contains("2 failed or restarting services"));
    let reads = bus.calls().iter().filter(|call| call.ends_with("Properties.Get")).count();
    assert_eq!(reads, 12);
}

#[test]
fn services_beyond_the_tracked_capacity_are_reported() {
    let host = FakeHost::new();
    let units: Vec<FakeUnit> =
        (0..5).map(|index| unit(&format!("u{index}.service"), "active", "running")).collect();
    let _bus = FakeBus::systemd(&socket(&host), units).unwrap();
    let mut collector =
        SystemdUnitsCollector::new(SystemdUnitsSettings { max_tracked_units: 2, ..settings() });
    let (samples, notes) = round(&mut collector, &host, 0);
    assert_eq!(value(&samples, "systemd.tracked_units"), 2.0);
    assert_eq!(value(&samples, "systemd.units_refreshed"), 2.0);
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(notes.degradations[0].detail.contains("3 services are not followed"));
}

#[test]
fn services_are_visited_in_rotation_when_the_budget_is_smaller_than_the_list() {
    let host = FakeHost::new();
    let units: Vec<FakeUnit> =
        (0..10).map(|index| unit(&format!("u{index}.service"), "active", "running")).collect();
    let _bus = FakeBus::systemd(&socket(&host), units).unwrap();
    let mut collector =
        SystemdUnitsCollector::new(SystemdUnitsSettings { max_property_units: 4, ..settings() });
    let mut tracked = Vec::new();
    for seconds in [0, 10, 20] {
        let (samples, notes) = round(&mut collector, &host, seconds);
        assert_eq!(value(&samples, "systemd.units_refreshed"), 4.0);
        assert_eq!(notes.degradations, Vec::<Reason>::new());
        tracked.push(value(&samples, "systemd.tracked_units"));
    }
    assert_eq!(tracked, [4.0, 8.0, 10.0]);
}

#[test]
fn units_that_leave_the_list_stop_being_tracked() {
    let host = FakeHost::new();
    let bus = FakeBus::systemd(
        &socket(&host),
        vec![unit("a.service", "active", "running"), unit("b.service", "active", "running")],
    )
    .unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let (samples, _) = round(&mut collector, &host, 0);
    assert_eq!(value(&samples, "systemd.tracked_units"), 2.0);
    bus.update_units(|units| units.truncate(1));
    let (samples, _) = round(&mut collector, &host, 10);
    assert_eq!(value(&samples, "systemd.tracked_units"), 1.0);
}

#[test]
fn refused_property_reads_still_give_the_census_and_signal_the_restart_metrics() {
    let host = FakeHost::new();
    let _bus = FakeBus::systemd_refusing_properties(
        &socket(&host),
        vec![unit("a.service", "active", "running"), unit("b.service", "failed", "failed")],
        ACCESS_DENIED,
    )
    .unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let (samples, notes) = round(&mut collector, &host, 0);
    assert_eq!(value_where(&samples, "systemd.units", "state", "failed"), 1.0);
    assert_eq!(value(&samples, "systemd.units_refreshed"), 0.0);
    assert_eq!(value(&samples, "systemd.tracked_units"), 0.0);
    assert_eq!(value_where(&samples, "systemd.failed_units_by_result", "result", "unknown"), 1.0);
    assert!(!has(&samples, "systemd.flapping_units"));
    assert!(!has(&samples, "systemd.restarts_in_window"));
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::PermissionDenied);
    let denied = |name: &str| {
        notes.signals.iter().any(|(key, state)| key == name && *state == CapabilityState::Denied)
    };
    assert!(denied("systemd.flapping_units"));
    assert!(denied("systemd.restarts_in_window"));
}

#[test]
fn a_missing_socket_is_unsupported() {
    let host = FakeHost::new();
    let mut collector = SystemdUnitsCollector::new(settings());
    let context = host.context(0);
    let error = collector.collect(&context).unwrap_err();
    assert_eq!(error.capability(), (CapabilityState::Unsupported, ReasonCode::NotPresent));
    assert!(error.is_unavailable());
}

#[test]
fn a_bus_without_systemd_is_unsupported() {
    let host = FakeHost::new();
    let _bus = FakeBus::spawn(&socket(&host), |session| {
        session.handshake()?;
        loop {
            let call = session.read_call()?;
            session.error(&call, "org.freedesktop.DBus.Error.ServiceUnknown", "no such service")?;
        }
    })
    .unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let context = host.context(0);
    let error = collector.collect(&context).unwrap_err();
    assert_eq!(error.capability(), (CapabilityState::Unsupported, ReasonCode::NotPresent));
}

#[test]
fn a_refused_authentication_is_denied() {
    let host = FakeHost::new();
    let _bus = FakeBus::spawn(&socket(&host), Session::reject_authentication).unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let context = host.context(0);
    let error = collector.collect(&context).unwrap_err();
    assert_eq!(error.capability(), (CapabilityState::Denied, ReasonCode::PermissionDenied));
}

#[test]
fn a_bus_that_never_answers_ends_at_the_deadline() {
    let host = FakeHost::new();
    let _bus = FakeBus::spawn(&socket(&host), |session| {
        session.handshake()?;
        session.wait_for_close();
        Ok(())
    })
    .unwrap();
    let mut collector = SystemdUnitsCollector::new(SystemdUnitsSettings {
        timeout: Duration::from_millis(200),
        ..settings()
    });
    let context = host.context(0);
    let started = Instant::now();
    let error = collector.collect(&context).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(error.capability(), (CapabilityState::Stuck, ReasonCode::DeadlineExceeded));
}

#[test]
fn bytes_that_are_not_a_message_are_malformed() {
    let host = FakeHost::new();
    let _bus = FakeBus::spawn(&socket(&host), |session| {
        session.authenticate()?;
        session.read_call()?;
        session.send_raw(&[b'x'; 64])
    })
    .unwrap();
    let mut collector = SystemdUnitsCollector::new(settings());
    let context = host.context(0);
    let error = collector.collect(&context).unwrap_err();
    assert_eq!(error.capability(), (CapabilityState::Degraded, ReasonCode::Malformed));
}

#[test]
fn every_bus_error_maps_to_a_capability() {
    let connect = |kind| DbusError::Connect {
        path: SOCKET.to_owned(),
        source: io::Error::new(kind, "connect"),
    };
    let remote =
        |name: &str| DbusError::Remote { name: name.to_owned(), message: "text".to_owned() };
    let cases = vec![
        (connect(io::ErrorKind::NotFound), CapabilityState::Unsupported, ReasonCode::NotPresent),
        (
            connect(io::ErrorKind::ConnectionRefused),
            CapabilityState::Unsupported,
            ReasonCode::NotPresent,
        ),
        (
            connect(io::ErrorKind::PermissionDenied),
            CapabilityState::Denied,
            ReasonCode::PermissionDenied,
        ),
        (DbusError::Deadline, CapabilityState::Stuck, ReasonCode::DeadlineExceeded),
        (
            DbusError::AuthRejected("no".to_owned()),
            CapabilityState::Denied,
            ReasonCode::PermissionDenied,
        ),
        (
            remote("org.freedesktop.DBus.Error.ServiceUnknown"),
            CapabilityState::Unsupported,
            ReasonCode::NotPresent,
        ),
        (
            remote("org.freedesktop.DBus.Error.NameHasNoOwner"),
            CapabilityState::Unsupported,
            ReasonCode::NotPresent,
        ),
        (remote(ACCESS_DENIED), CapabilityState::Denied, ReasonCode::PermissionDenied),
        (
            remote("org.freedesktop.DBus.Error.Failed"),
            CapabilityState::Degraded,
            ReasonCode::Faulted,
        ),
        (
            DbusError::MessageTooLarge { size: 9, limit: 8 },
            CapabilityState::Degraded,
            ReasonCode::Limited,
        ),
        (DbusError::LimitExceeded("values"), CapabilityState::Degraded, ReasonCode::Malformed),
        (
            DbusError::Malformed("bytes".to_owned()),
            CapabilityState::Degraded,
            ReasonCode::Malformed,
        ),
        (
            DbusError::AuthProtocol("line".to_owned()),
            CapabilityState::Degraded,
            ReasonCode::Malformed,
        ),
        (
            DbusError::UnexpectedReply("kind".to_owned()),
            CapabilityState::Degraded,
            ReasonCode::Malformed,
        ),
        (DbusError::Closed, CapabilityState::Degraded, ReasonCode::Faulted),
        (DbusError::Io(io::Error::other("broken")), CapabilityState::Degraded, ReasonCode::Faulted),
        (DbusError::InvalidCall("x".to_owned()), CapabilityState::Degraded, ReasonCode::Faulted),
    ];
    let path = PathBuf::from(SOCKET);
    for (error, state, code) in cases {
        let shown = error.to_string();
        let mapped = collect_error(error, &path, 1_024);
        assert_eq!(mapped.capability(), (state, code), "{shown}");
    }
}
