use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use sysora_dbus::fake::{FakeBus, FakeUnit, Session, serve_systemd, shared_units};
use sysora_dbus::systemd::{self, PropertyFailure};
use sysora_dbus::{Call, Connection, ConnectionSettings, DbusError};

fn socket(directory: &tempfile::TempDir) -> PathBuf {
    directory.path().join("run/dbus/system_bus_socket")
}

fn open(path: &std::path::Path, settings: ConnectionSettings) -> Result<Connection, DbusError> {
    Connection::open(path, settings, Instant::now() + Duration::from_secs(3))
}

fn quick(deadline_millis: u64) -> ConnectionSettings {
    ConnectionSettings {
        deadline: Duration::from_millis(deadline_millis),
        ..ConnectionSettings::default()
    }
}

fn units() -> Vec<FakeUnit> {
    vec![
        FakeUnit::service("ssh.service", "active", "running")
            .restarts(1)
            .entered_at(1_700_000_000_000_000),
        FakeUnit::service("worker.service", "activating", "auto-restart")
            .restarts(7)
            .result("exit-code"),
        FakeUnit::service("backup.service", "failed", "failed").restarts(0).result("timeout"),
        FakeUnit::service("proc-sys.mount", "active", "mounted").without_service_interface(),
    ]
}

fn list_units_call() -> Call {
    Call::list_units()
}

#[test]
fn units_and_their_properties_are_read_from_a_bus() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::systemd(&socket(&directory), units()).unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    assert_eq!(connection.unique_name(), ":1.7");
    let deadline = Instant::now() + Duration::from_secs(3);
    let list = systemd::list_units(&mut connection, 100, deadline).unwrap();
    assert_eq!((list.total, list.entries.len()), (4, 4));
    let paths: Vec<&str> = list.entries.iter().map(|entry| entry.object_path.as_str()).collect();
    let reads = systemd::read_service_states(&mut connection, &paths, deadline);
    assert!(reads.interrupted.is_none());
    assert_eq!(reads.states.len(), 4);
    assert_eq!(reads.states[0].restarts, Some(1));
    assert_eq!(reads.states[0].active_enter_micros, Some(1_700_000_000_000_000));
    assert_eq!(reads.states[1].restarts, Some(7));
    assert_eq!(reads.states[1].result.as_deref(), Some("exit-code"));
    assert_eq!(reads.states[2].result.as_deref(), Some("timeout"));
    assert_eq!(reads.states[3].restarts, None);
    assert_eq!(reads.states[3].failure, Some(PropertyFailure::Vanished));
    let calls = bus.calls();
    assert_eq!(calls[0], "org.freedesktop.DBus.Hello");
    assert_eq!(calls[1], "org.freedesktop.systemd1.Manager.ListUnits");
    assert_eq!(
        calls.iter().filter(|call| call.as_str() == "org.freedesktop.DBus.Properties.Get").count(),
        12
    );
    assert_eq!(bus.connections(), 1);
}

#[test]
fn many_units_are_read_in_batches_and_answered_in_order() {
    let directory = tempfile::tempdir().unwrap();
    let many: Vec<FakeUnit> = (0..40)
        .map(|index| {
            FakeUnit::service(&format!("u{index}.service"), "active", "running").restarts(index)
        })
        .collect();
    let bus = FakeBus::systemd(&socket(&directory), many).unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let list = systemd::list_units(&mut connection, 1000, deadline).unwrap();
    let paths: Vec<&str> = list.entries.iter().map(|entry| entry.object_path.as_str()).collect();
    let reads = systemd::read_service_states(&mut connection, &paths, deadline);
    assert_eq!(reads.states.len(), 40);
    for (index, state) in reads.states.iter().enumerate() {
        assert_eq!(state.restarts, Some(u64::try_from(index).unwrap()), "unit {index}");
    }
}

#[test]
fn a_batch_answered_in_reverse_order_is_matched_by_serial() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let mut calls = Vec::new();
        for _ in 0..3 {
            calls.push(session.read_call()?);
        }
        for call in calls.iter().rev() {
            let mut body = sysora_dbus::Encoder::new();
            let name = call.fields.path.clone().unwrap_or_default();
            body.signature("s").map_err(|error| io::Error::other(error.to_string()))?;
            body.string(&name).map_err(|error| io::Error::other(error.to_string()))?;
            session.reply(call, "v", body.bytes())?;
        }
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let calls: Vec<Call> = ["/a", "/b", "/c"]
        .iter()
        .map(|path| Call::get_property("org.example.Service", path, "org.example.I", "P").unwrap())
        .collect();
    let outcomes =
        connection.call_batch_until(&calls, Instant::now() + Duration::from_secs(3)).unwrap();
    let names: Vec<String> = outcomes
        .iter()
        .map(|outcome| {
            let values = outcome.as_ref().unwrap().values().unwrap();
            values[0].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(names, ["/a", "/b", "/c"]);
}

#[test]
fn a_method_outside_the_read_only_list_never_reaches_the_bus() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::systemd(&socket(&directory), units()).unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    for member in ["StartUnit", "StopUnit", "RestartUnit", "KillUnit", "Reload"] {
        let refused = Call::new(
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            member,
            "",
            Vec::new(),
        );
        assert!(matches!(refused, Err(DbusError::MethodNotAllowed { .. })), "{member}");
    }
    connection.call(&list_units_call()).unwrap();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        bus.calls(),
        ["org.freedesktop.DBus.Hello", "org.freedesktop.systemd1.Manager.ListUnits"]
    );
}

#[test]
fn a_remote_error_is_returned_and_the_connection_stays_usable() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::systemd(&socket(&directory), units()).unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let missing = Call::get_property(
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1/unit/nothing",
        "org.freedesktop.systemd1.Service",
        "NRestarts",
    )
    .unwrap();
    let error = connection.call(&missing).unwrap_err();
    assert!(error.is_remote("org.freedesktop.DBus.Error.UnknownObject"), "{error}");
    assert!(connection.call(&list_units_call()).is_ok());
}

#[test]
fn a_rejected_authentication_is_reported_as_such() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), Session::reject_authentication).unwrap();
    let error = open(bus.path(), ConnectionSettings::default()).unwrap_err();
    assert!(matches!(error, DbusError::AuthRejected(_)), "{error}");
}

#[test]
fn a_missing_socket_and_a_forbidden_one_are_told_apart() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("absent");
    let error = open(&missing, ConnectionSettings::default()).unwrap_err();
    assert_eq!(error.io_kind(), Some(io::ErrorKind::NotFound), "{error}");
    let bus = FakeBus::systemd(&socket(&directory), units()).unwrap();
    std::fs::set_permissions(bus.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let error = open(bus.path(), ConnectionSettings::default()).unwrap_err();
    if rustix::process::geteuid().is_root() {
        assert!(error.io_kind().is_none());
    } else {
        assert_eq!(error.io_kind(), Some(io::ErrorKind::PermissionDenied), "{error}");
    }
}

#[test]
fn a_socket_path_too_long_for_the_address_is_an_error_not_a_panic() {
    let long = PathBuf::from(format!("/tmp/{}", "x".repeat(200)));
    assert!(open(&long, ConnectionSettings::default()).is_err());
}

#[test]
fn a_server_that_never_answers_ends_at_the_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let _ = session.read_call()?;
        session.wait_for_close();
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), quick(300)).unwrap();
    let started = Instant::now();
    let error = connection.call(&list_units_call()).unwrap_err();
    assert!(matches!(error, DbusError::Deadline), "{error}");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert!(matches!(connection.call(&list_units_call()), Err(DbusError::Closed)));
}

#[test]
fn a_reply_that_never_ends_cannot_extend_the_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let call = session.read_call()?;
        let reply = sysora_dbus::fake::list_units_reply(&call, session.next_serial())?;
        for byte in reply {
            if session.send_raw(&[byte]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), quick(400)).unwrap();
    let started = Instant::now();
    let error = connection.call(&list_units_call()).unwrap_err();
    assert!(matches!(error, DbusError::Deadline), "{error}");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

#[test]
fn a_reply_that_claims_a_huge_body_is_refused_before_it_is_read() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let _ = session.read_call()?;
        let mut header = vec![b'l', 2, 0, 1];
        header.extend_from_slice(&(100_000_000_u32).to_le_bytes());
        header.extend_from_slice(&9_u32.to_le_bytes());
        header.extend_from_slice(&0_u32.to_le_bytes());
        session.send_raw(&header)?;
        session.wait_for_close();
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let started = Instant::now();
    let error = connection.call(&list_units_call()).unwrap_err();
    assert!(matches!(error, DbusError::MessageTooLarge { .. }), "{error}");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_message_limit_of_the_settings_applies() {
    let directory = tempfile::tempdir().unwrap();
    let many: Vec<FakeUnit> = (0..200)
        .map(|index| FakeUnit::service(&format!("u{index}.service"), "active", "running"))
        .collect();
    let bus = FakeBus::systemd(&socket(&directory), many).unwrap();
    let settings = ConnectionSettings { max_message_bytes: 4096, ..ConnectionSettings::default() };
    let mut connection = open(bus.path(), settings).unwrap();
    let error = systemd::list_units(&mut connection, 10, Instant::now() + Duration::from_secs(2))
        .unwrap_err();
    assert!(matches!(error, DbusError::MessageTooLarge { limit: 4096, .. }), "{error}");
}

#[test]
fn a_connection_cut_in_the_middle_of_a_reply_is_closed_not_hung() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let call = session.read_call()?;
        let reply = sysora_dbus::fake::list_units_reply(&call, session.next_serial())?;
        session.send_raw(&reply[..reply.len() / 2])?;
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let error = connection.call(&list_units_call()).unwrap_err();
    assert!(matches!(error, DbusError::Closed), "{error}");
}

#[test]
fn signals_are_skipped_up_to_a_limit() {
    let directory = tempfile::tempdir().unwrap();
    let flood = Arc::new(AtomicUsize::new(10));
    let shared = Arc::clone(&flood);
    let bus = FakeBus::spawn(&socket(&directory), move |session| {
        session.handshake()?;
        let call = session.read_call()?;
        for _ in 0..shared.load(Ordering::Relaxed) {
            let signal = sysora_dbus::fake::unrelated_signal(session.next_serial())?;
            session.send_raw(&signal)?;
        }
        session.reply(&call, "a(ssssssouso)", &[0, 0, 0, 0, 0, 0, 0, 0])
    })
    .unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    assert!(connection.call(&list_units_call()).is_ok());
    flood.store(500, Ordering::Relaxed);
    let mut second = open(bus.path(), ConnectionSettings::default()).unwrap();
    let error = second.call(&list_units_call()).unwrap_err();
    assert!(matches!(error, DbusError::LimitExceeded(_)), "{error}");
}

#[test]
fn a_reply_of_the_wrong_type_is_an_unexpected_reply() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let call = session.read_call()?;
        session.reply(&call, "u", &[1, 0, 0, 0])?;
        session.wait_for_close();
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let error = systemd::list_units(&mut connection, 10, Instant::now() + Duration::from_secs(2))
        .unwrap_err();
    assert!(matches!(error, DbusError::UnexpectedReply(_)), "{error}");
}

#[test]
fn a_unit_array_that_claims_more_than_it_holds_is_malformed() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let call = session.read_call()?;
        session.reply(&call, "a(ssssssouso)", &[0xff, 0xff, 0xff, 0x03, 0, 0, 0, 0])?;
        session.wait_for_close();
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let error = systemd::list_units(&mut connection, 10, Instant::now() + Duration::from_secs(2))
        .unwrap_err();
    assert!(matches!(error, DbusError::Malformed(_) | DbusError::LimitExceeded(_)), "{error}");
}

#[test]
fn a_property_with_deeply_nested_variants_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        let call = session.read_call()?;
        let mut body = Vec::new();
        for _ in 0..200 {
            body.extend_from_slice(&[1, b'v', 0]);
        }
        body.extend_from_slice(&[1, b'y', 0, 1]);
        session.reply(&call, "v", &body)?;
        session.wait_for_close();
        Ok(())
    })
    .unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let reads = systemd::read_service_states(&mut connection, &["/org/x"], deadline);
    assert!(reads.states.is_empty() || reads.states[0].restarts.is_none());
}

#[test]
fn a_server_that_closes_right_after_the_handshake_ends_the_exchange() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), Session::handshake).unwrap();
    let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
    let error = connection.call(&list_units_call()).unwrap_err();
    assert!(matches!(error, DbusError::Closed | DbusError::Io(_)), "{error}");
    assert!(matches!(connection.call(&list_units_call()), Err(DbusError::Closed)));
}

#[test]
fn an_authentication_line_that_never_ends_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        let junk = vec![b'A'; 8192];
        let _ = session.stream().write_all(&junk);
        session.wait_for_close();
        Ok(())
    })
    .unwrap();
    let error = open(bus.path(), ConnectionSettings::default()).unwrap_err();
    assert!(
        matches!(error, DbusError::AuthProtocol(_) | DbusError::Io(_) | DbusError::Closed),
        "{error}"
    );
}

#[test]
fn serving_stops_when_the_client_closes() {
    let directory = tempfile::tempdir().unwrap();
    let bus = FakeBus::spawn(&socket(&directory), |session| {
        session.handshake()?;
        serve_systemd(session, &shared_units(Vec::new()))
    })
    .unwrap();
    {
        let mut connection = open(bus.path(), ConnectionSettings::default()).unwrap();
        connection.call(&list_units_call()).unwrap();
    }
    let mut again = open(bus.path(), ConnectionSettings::default()).unwrap();
    assert!(again.call(&list_units_call()).is_ok());
    assert_eq!(bus.connections(), 2);
}
