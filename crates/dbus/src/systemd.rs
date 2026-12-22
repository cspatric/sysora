use std::time::Instant;

use crate::connection::Connection;
use crate::error::DbusError;
use crate::message::{Call, Reply};
use crate::value::Value;

pub const DESTINATION: &str = "org.freedesktop.systemd1";
pub const SERVICE_INTERFACE: &str = "org.freedesktop.systemd1.Service";
pub const UNIT_INTERFACE: &str = "org.freedesktop.systemd1.Unit";
pub const LIST_UNITS_SIGNATURE: &str = "a(ssssssouso)";
const UNITS_PER_BATCH: usize = 16;
const CALLS_PER_UNIT: usize = 3;
const ACCESS_DENIED: [&str; 3] = [
    "org.freedesktop.DBus.Error.AccessDenied",
    "org.freedesktop.DBus.Error.AuthFailed",
    "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
];
const GONE: [&str; 4] = [
    "org.freedesktop.DBus.Error.UnknownObject",
    "org.freedesktop.DBus.Error.UnknownInterface",
    "org.freedesktop.DBus.Error.UnknownProperty",
    "org.freedesktop.systemd1.NoSuchUnit",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitEntry {
    pub name: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub object_path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnitList {
    pub entries: Vec<UnitEntry>,
    pub total: usize,
}

pub fn list_units(
    connection: &mut Connection,
    keep: usize,
    deadline: Instant,
) -> Result<UnitList, DbusError> {
    let reply = connection.call_until(&Call::list_units(), deadline)?;
    reply.expect_signature(LIST_UNITS_SIGNATURE)?;
    decode_units(&reply, keep)
}

pub fn decode_units(reply: &Reply, keep: usize) -> Result<UnitList, DbusError> {
    let mut decoder = reply.decoder();
    let cursor = decoder.array(8)?;
    let mut list = UnitList::default();
    while decoder.has_more(cursor) {
        decoder.align(8)?;
        let name = decoder.string()?;
        decoder.string()?;
        let load_state = decoder.string()?;
        let active_state = decoder.string()?;
        let sub_state = decoder.string()?;
        decoder.string()?;
        let object_path = decoder.object_path()?;
        decoder.u32()?;
        decoder.string()?;
        decoder.object_path()?;
        list.total += 1;
        if list.entries.len() < keep {
            list.entries.push(UnitEntry {
                name: name.to_owned(),
                load_state: load_state.to_owned(),
                active_state: active_state.to_owned(),
                sub_state: sub_state.to_owned(),
                object_path: object_path.to_owned(),
            });
        }
    }
    decoder.finish_array(cursor)?;
    if !decoder.is_finished() {
        return Err(DbusError::malformed("the unit list has bytes after its last entry"));
    }
    Ok(list)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PropertyFailure {
    Vanished,
    Other,
    Denied,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServiceState {
    pub restarts: Option<u64>,
    pub result: Option<String>,
    pub active_enter_micros: Option<u64>,
    pub failure: Option<PropertyFailure>,
}

#[derive(Debug, Default)]
pub struct ServiceReads {
    pub states: Vec<ServiceState>,
    pub interrupted: Option<DbusError>,
}

fn classify(error: &DbusError) -> PropertyFailure {
    match error {
        DbusError::Remote { name, .. } if ACCESS_DENIED.contains(&name.as_str()) => {
            PropertyFailure::Denied
        }
        DbusError::Remote { name, .. } if GONE.contains(&name.as_str()) => {
            PropertyFailure::Vanished
        }
        _ => PropertyFailure::Other,
    }
}

fn property(
    outcome: &Result<Reply, DbusError>,
    failure: &mut Option<PropertyFailure>,
) -> Option<Value> {
    let decoded = outcome.as_ref().map_err(classify).and_then(|reply| {
        reply.expect_signature("v").map_err(|_| PropertyFailure::Other)?;
        reply.values().map_err(|_| PropertyFailure::Other)
    });
    match decoded {
        Ok(mut values) => values.pop().map(|value| value.peel().clone()),
        Err(found) => {
            *failure = Some(failure.map_or(found, |known| known.max(found)));
            None
        }
    }
}

fn service_state(outcomes: &[Result<Reply, DbusError>]) -> ServiceState {
    let mut state = ServiceState::default();
    let mut failure = None;
    if let [restarts, result, entered] = outcomes {
        state.restarts = property(restarts, &mut failure).and_then(|value| value.as_u64());
        state.result =
            property(result, &mut failure).and_then(|value| value.as_str().map(str::to_owned));
        state.active_enter_micros =
            property(entered, &mut failure).and_then(|value| value.as_u64());
    }
    state.failure = failure;
    state
}

pub fn read_service_states(
    connection: &mut Connection,
    object_paths: &[&str],
    deadline: Instant,
) -> ServiceReads {
    let mut reads = ServiceReads::default();
    for group in object_paths.chunks(UNITS_PER_BATCH) {
        let mut calls = Vec::with_capacity(group.len() * CALLS_PER_UNIT);
        for path in group {
            let built = Call::get_property(DESTINATION, path, SERVICE_INTERFACE, "NRestarts")
                .and_then(|restarts| {
                    Ok((
                        restarts,
                        Call::get_property(DESTINATION, path, SERVICE_INTERFACE, "Result")?,
                        Call::get_property(
                            DESTINATION,
                            path,
                            UNIT_INTERFACE,
                            "ActiveEnterTimestamp",
                        )?,
                    ))
                });
            match built {
                Ok((restarts, result, entered)) => calls.extend([restarts, result, entered]),
                Err(error) => {
                    reads.interrupted = Some(error);
                    return reads;
                }
            }
        }
        match connection.call_batch_until(&calls, deadline) {
            Ok(outcomes) => {
                reads.states.extend(outcomes.chunks(CALLS_PER_UNIT).map(service_state));
            }
            Err(error) => {
                reads.interrupted = Some(error);
                return reads;
            }
        }
    }
    reads
}

#[cfg(test)]
mod tests {
    use super::{PropertyFailure, ServiceState, decode_units, service_state};
    use crate::decode::Endian;
    use crate::encode::Encoder;
    use crate::error::DbusError;
    use crate::message::Reply;

    fn units_reply(entries: &[(&str, &str, &str)]) -> Reply {
        let mut body = Encoder::new();
        let start = body.begin_array(8);
        for (name, active, sub) in entries {
            body.align(8);
            for text in [name, "A unit", "loaded", active, sub, ""] {
                body.string(text).unwrap();
            }
            body.string(&format!("/org/freedesktop/systemd1/unit/{}", name.replace('.', "_2e")))
                .unwrap();
            body.u32(0);
            body.string("").unwrap();
            body.string("/").unwrap();
        }
        body.end_array(start).unwrap();
        Reply {
            signature: "a(ssssssouso)".to_owned(),
            endian: Endian::Little,
            body: body.into_bytes(),
        }
    }

    fn variant(signature: &str, write: impl FnOnce(&mut Encoder)) -> Reply {
        let mut body = Encoder::new();
        body.signature(signature).unwrap();
        write(&mut body);
        Reply { signature: "v".to_owned(), endian: Endian::Little, body: body.into_bytes() }
    }

    #[test]
    fn the_unit_list_keeps_only_the_fields_the_collector_needs() {
        let reply = units_reply(&[
            ("ssh.service", "active", "running"),
            ("cron.service", "failed", "failed"),
        ]);
        let list = decode_units(&reply, 10).unwrap();
        assert_eq!(list.total, 2);
        assert_eq!(list.entries[0].name, "ssh.service");
        assert_eq!(list.entries[0].active_state, "active");
        assert_eq!(list.entries[0].sub_state, "running");
        assert_eq!(list.entries[0].load_state, "loaded");
        assert_eq!(list.entries[1].object_path, "/org/freedesktop/systemd1/unit/cron_2eservice");
    }

    #[test]
    fn the_unit_list_counts_the_units_it_does_not_keep() {
        let entries: Vec<(String, &str, &str)> =
            (0..50).map(|index| (format!("u{index}.service"), "active", "running")).collect();
        let borrowed: Vec<(&str, &str, &str)> =
            entries.iter().map(|(name, active, sub)| (name.as_str(), *active, *sub)).collect();
        let list = decode_units(&units_reply(&borrowed), 8).unwrap();
        assert_eq!(list.total, 50);
        assert_eq!(list.entries.len(), 8);
        let none = decode_units(&units_reply(&borrowed), 0).unwrap();
        assert_eq!((none.total, none.entries.len()), (50, 0));
    }

    #[test]
    fn an_empty_list_is_valid() {
        let list = decode_units(&units_reply(&[]), 4).unwrap();
        assert_eq!((list.total, list.entries.len()), (0, 0));
    }

    #[test]
    fn a_unit_list_cut_anywhere_is_refused() {
        let reply =
            units_reply(&[("a.service", "active", "running"), ("b.service", "failed", "failed")]);
        for cut in 0..reply.body.len() {
            let broken = Reply { body: reply.body[..cut].to_vec(), ..reply.clone() };
            assert!(decode_units(&broken, 4).is_err(), "cut at {cut}");
        }
        let mut trailing = reply.clone();
        trailing.body.push(0);
        assert!(decode_units(&trailing, 4).is_err());
    }

    #[test]
    fn a_unit_list_with_a_wrong_type_is_refused() {
        let mut body = Encoder::new();
        let start = body.begin_array(8);
        body.align(8);
        body.u32(1);
        body.end_array(start).unwrap();
        let reply = Reply {
            signature: "a(ssssssouso)".to_owned(),
            endian: Endian::Little,
            body: body.into_bytes(),
        };
        assert!(decode_units(&reply, 4).is_err());
    }

    #[test]
    fn the_three_properties_of_a_service_are_read_together() {
        let outcomes = [
            Ok(variant("u", |body| body.u32(4))),
            Ok(variant("s", |body| body.string("exit-code").unwrap())),
            Ok(variant("t", |body| body.u64(1_700_000_000_000_000))),
        ];
        assert_eq!(
            service_state(&outcomes),
            ServiceState {
                restarts: Some(4),
                result: Some("exit-code".to_owned()),
                active_enter_micros: Some(1_700_000_000_000_000),
                failure: None,
            }
        );
    }

    #[test]
    fn a_missing_property_is_none_with_the_most_serious_failure_kept() {
        let remote =
            |name: &str| Err(DbusError::Remote { name: name.to_owned(), message: String::new() });
        let outcomes = [
            remote("org.freedesktop.DBus.Error.UnknownInterface"),
            remote("org.freedesktop.DBus.Error.AccessDenied"),
            remote("org.example.Unexpected"),
        ];
        let state = service_state(&outcomes);
        assert_eq!(state.restarts, None);
        assert_eq!(state.result, None);
        assert_eq!(state.failure, Some(PropertyFailure::Denied));
        let gone = [
            remote("org.freedesktop.systemd1.NoSuchUnit"),
            Ok(variant("s", |body| body.string("success").unwrap())),
            Ok(variant("t", |body| body.u64(0))),
        ];
        let state = service_state(&gone);
        assert_eq!(state.failure, Some(PropertyFailure::Vanished));
        assert_eq!(state.result.as_deref(), Some("success"));
        assert_eq!(state.active_enter_micros, Some(0));
    }

    #[test]
    fn a_property_with_the_wrong_type_is_not_a_value() {
        let outcomes = [
            Ok(variant("s", |body| body.string("many").unwrap())),
            Ok(variant("u", |body| body.u32(1))),
            Ok(variant("t", |body| body.u64(5))),
        ];
        let state = service_state(&outcomes);
        assert_eq!(state.restarts, None);
        assert_eq!(state.result, None);
        assert_eq!(state.active_enter_micros, Some(5));
    }
}
