use std::io;
use std::path::Path;
use std::time::Instant;

use sysora_dbus::systemd::{
    self, PropertyFailure, ServiceReads, ServiceState, UnitEntry, UnitList,
};
use sysora_dbus::{Connection, ConnectionSettings, DbusError};
use sysora_telemetry::{CapabilityState, Labels, Reason, ReasonCode, Sample};

use super::SystemdUnitsSettings;
use super::tracker::{Choice, Summary, Tracker};
use crate::buffer::SampleBuffer;
use crate::sources_metric::{
    SYSTEMD_FAILED_UNITS, SYSTEMD_FAILED_UNITS_BY_RESULT, SYSTEMD_FLAPPING_UNITS,
    SYSTEMD_RESTARTING_UNITS, SYSTEMD_RESTARTS_IN_WINDOW, SYSTEMD_TRACKED_UNITS,
    SYSTEMD_UNIT_AGE_SECONDS, SYSTEMD_UNIT_FAILED, SYSTEMD_UNIT_RESTARTS, SYSTEMD_UNITS,
    SYSTEMD_UNITS_REFRESHED, SYSTEMD_UNITS_STARTED_RECENTLY,
};
use crate::{CollectContext, CollectError, Collector};

const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 128;
const STATES: [&str; 9] = [
    "active",
    "reloading",
    "inactive",
    "failed",
    "activating",
    "deactivating",
    "maintenance",
    "refreshing",
    "other",
];
const RESULTS: [&str; 11] = [
    "success",
    "resources",
    "timeout",
    "exit-code",
    "signal",
    "core-dump",
    "watchdog",
    "start-limit-hit",
    "protocol",
    "oom-kill",
    "skipped",
];
const SERVICE_UNKNOWN: [&str; 2] =
    ["org.freedesktop.DBus.Error.ServiceUnknown", "org.freedesktop.DBus.Error.NameHasNoOwner"];
const DENIED: [&str; 3] = [
    "org.freedesktop.DBus.Error.AccessDenied",
    "org.freedesktop.DBus.Error.AuthFailed",
    "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
];

fn state_index(state: &str) -> usize {
    STATES.iter().position(|known| *known == state).unwrap_or(STATES.len() - 1)
}

fn result_label(result: Option<&str>) -> &'static str {
    match result {
        None => "unknown",
        Some(text) => RESULTS.iter().find(|known| **known == text).copied().unwrap_or("other"),
    }
}

pub(crate) fn collect_error(error: DbusError, socket: &Path, limit: usize) -> CollectError {
    let read =
        |kind: io::ErrorKind, text: String| CollectError::read(socket, io::Error::new(kind, text));
    match error {
        DbusError::Connect { source, .. } => match source.kind() {
            io::ErrorKind::ConnectionRefused => {
                read(io::ErrorKind::NotFound, "nothing is listening on the socket".to_owned())
            }
            _ => CollectError::read(socket, source),
        },
        DbusError::Deadline => {
            read(io::ErrorKind::TimedOut, "no answer before the deadline".to_owned())
        }
        DbusError::AuthRejected(reason) => {
            read(io::ErrorKind::PermissionDenied, format!("authentication refused: {reason}"))
        }
        DbusError::Remote { name, message } if SERVICE_UNKNOWN.contains(&name.as_str()) => {
            read(io::ErrorKind::NotFound, format!("systemd is not on this bus: {message}"))
        }
        DbusError::Remote { name, message } if DENIED.contains(&name.as_str()) => {
            read(io::ErrorKind::PermissionDenied, format!("the bus refused the call: {message}"))
        }
        DbusError::Remote { name, message } => {
            read(io::ErrorKind::Other, format!("the bus answered {name}: {message}"))
        }
        DbusError::MessageTooLarge { .. } => {
            CollectError::too_large(socket, u64::try_from(limit).unwrap_or(u64::MAX))
        }
        DbusError::LimitExceeded(what) => {
            CollectError::parse(socket, format!("the reply exceeds a limit: {what}"))
        }
        DbusError::Malformed(reason)
        | DbusError::AuthProtocol(reason)
        | DbusError::UnexpectedReply(reason) => CollectError::parse(socket, reason),
        other => read(io::ErrorKind::Other, other.to_string()),
    }
}

#[derive(Debug, Default)]
struct Census {
    by_state: [u64; STATES.len()],
    failed: u64,
    restarting: u64,
}

fn census(entries: &[UnitEntry]) -> Census {
    let mut found = Census::default();
    for entry in entries {
        found.by_state[state_index(&entry.active_state)] += 1;
        if entry.active_state == "failed" {
            found.failed += 1;
        }
        if entry.sub_state == "auto-restart" {
            found.restarting += 1;
        }
    }
    found
}

#[derive(Debug, Default)]
struct Findings {
    code: Option<ReasonCode>,
    details: Vec<String>,
}

impl Findings {
    fn add(&mut self, code: ReasonCode, detail: String) {
        self.code.get_or_insert(code);
        self.details.push(detail);
    }

    fn report(self, context: &CollectContext<'_>) {
        if let Some(code) = self.code {
            context.notes().degrade(Reason::new(code, self.details.join("; ")));
        }
    }
}

fn displayable(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES && name.chars().all(|character| character.is_ascii_graphic())
}

#[derive(Debug, Default)]
struct ReadStats {
    refreshed: usize,
    denied: usize,
    restarts_unreadable: bool,
}

fn read_stats(reads: &ServiceReads) -> ReadStats {
    let states = &reads.states;
    let denied =
        states.iter().filter(|state| state.failure == Some(PropertyFailure::Denied)).count();
    let readable = states.iter().filter(|state| state.restarts.is_some()).count();
    let refreshed = states
        .iter()
        .filter(|state| {
            state.restarts.is_some()
                || state.result.is_some()
                || state.active_enter_micros.is_some()
        })
        .count();
    ReadStats {
        refreshed,
        denied,
        restarts_unreadable: !states.is_empty() && readable == 0 && denied == states.len(),
    }
}

struct Round {
    list: UnitList,
    counts: Census,
    choice: Choice,
    reads: ServiceReads,
    stats: ReadStats,
    now_millis: u64,
}

fn failure_counts(round: &Round) -> Vec<(&'static str, u64)> {
    let mut counts: Vec<(&'static str, u64)> = Vec::new();
    for (index, entry) in round.list.entries.iter().enumerate() {
        if entry.active_state != "failed" {
            continue;
        }
        let label = if entry.name.ends_with(".service") {
            let read = round.choice.indices.iter().position(|picked| *picked == index);
            let state: Option<&ServiceState> = read.and_then(|at| round.reads.states.get(at));
            result_label(state.and_then(|state| state.result.as_deref()))
        } else {
            "not_service"
        };
        match counts.iter_mut().find(|(known, _)| *known == label) {
            Some((_, count)) => *count += 1,
            None => counts.push((label, 1)),
        }
    }
    counts.sort_unstable();
    counts
}

fn to_count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

#[derive(Debug)]
pub struct SystemdUnitsCollector {
    settings: SystemdUnitsSettings,
    tracker: Tracker,
}

impl SystemdUnitsCollector {
    pub fn new(settings: SystemdUnitsSettings) -> Self {
        let tracker = Tracker::new(settings.max_tracked_units);
        Self { settings, tracker }
    }

    fn connection_settings(&self) -> ConnectionSettings {
        ConnectionSettings {
            max_message_bytes: MAX_MESSAGE_BYTES,
            deadline: self.settings.timeout,
            max_unrelated_messages: 64,
        }
    }

    fn note_limits(&self, list: &UnitList, choice: &Choice, findings: &mut Findings) {
        if list.total > list.entries.len() {
            findings.add(
                ReasonCode::Limited,
                format!(
                    "{} units are listed and only the first {} are classified",
                    list.total, self.settings.max_units
                ),
            );
        }
        if choice.priority_left_out > 0 {
            findings.add(
                ReasonCode::Limited,
                format!(
                    "{} failed or restarting services were not read, max_property_units is {}",
                    choice.priority_left_out, self.settings.max_property_units
                ),
            );
        }
        if choice.untracked > 0 {
            findings.add(
                ReasonCode::Limited,
                format!(
                    "{} services are not followed, max_tracked_units is {}",
                    choice.untracked, self.settings.max_tracked_units
                ),
            );
        }
    }

    fn record_reads(
        &mut self,
        list: &UnitList,
        choice: &Choice,
        reads: &ServiceReads,
        now_millis: u64,
        findings: &mut Findings,
    ) -> ReadStats {
        if let Some(error) = &reads.interrupted {
            let code = if matches!(error, DbusError::Deadline) {
                ReasonCode::DeadlineExceeded
            } else {
                ReasonCode::Faulted
            };
            findings.add(
                code,
                format!(
                    "unit properties were not read after {} units: {error}",
                    reads.states.len()
                ),
            );
        }
        let mut refused = 0;
        for (index, state) in choice.indices.iter().zip(&reads.states) {
            if !self.tracker.record(&list.entries[*index].name, now_millis, state) {
                refused += 1;
            }
        }
        if refused > 0 {
            findings.add(ReasonCode::Limited, format!("{refused} services could not be followed"));
        }
        let stats = read_stats(reads);
        if stats.denied > 0 {
            findings.add(
                ReasonCode::PermissionDenied,
                format!("reading the properties of {} units is denied", stats.denied),
            );
        }
        stats
    }

    fn census_samples(&self, buffer: &mut SampleBuffer, round: &Round) {
        for (index, state) in STATES.iter().enumerate() {
            buffer.labeled_count(
                &SYSTEMD_UNITS,
                &Labels::single("state", *state),
                round.counts.by_state[index],
            );
        }
        buffer.count(&SYSTEMD_FAILED_UNITS, round.counts.failed);
        buffer.count(&SYSTEMD_RESTARTING_UNITS, round.counts.restarting);
        buffer.count(&SYSTEMD_TRACKED_UNITS, to_count(self.tracker.len()));
        buffer.count(&SYSTEMD_UNITS_REFRESHED, to_count(round.stats.refreshed));
        for (label, count) in failure_counts(round) {
            buffer.labeled_count(
                &SYSTEMD_FAILED_UNITS_BY_RESULT,
                &Labels::single("result", label),
                count,
            );
        }
    }

    fn restart_samples(
        context: &CollectContext<'_>,
        buffer: &mut SampleBuffer,
        round: &Round,
        summary: &Summary,
    ) {
        if summary.measured > 0 {
            buffer.count(&SYSTEMD_FLAPPING_UNITS, to_count(summary.flapping.len()));
            buffer.count(&SYSTEMD_RESTARTS_IN_WINDOW, summary.restarts_in_window);
        } else if round.stats.restarts_unreadable {
            let reason = Reason::new(ReasonCode::PermissionDenied, "reading NRestarts is denied");
            for metric in [&SYSTEMD_FLAPPING_UNITS, &SYSTEMD_RESTARTS_IN_WINDOW] {
                context.notes().signal(
                    metric,
                    &Labels::new(),
                    CapabilityState::Denied,
                    reason.clone(),
                );
            }
        }
        if summary.tracked > 0 {
            buffer.count(&SYSTEMD_UNITS_STARTED_RECENTLY, to_count(summary.started_recently));
        }
    }

    fn named_samples(
        &self,
        buffer: &mut SampleBuffer,
        round: &Round,
        summary: &Summary,
        wall_micros: u64,
    ) {
        if !self.settings.unit_names {
            return;
        }
        let window = self.settings.flap_window;
        let mut interesting: Vec<&UnitEntry> = round
            .list
            .entries
            .iter()
            .filter(|entry| {
                entry.active_state == "failed"
                    || entry.sub_state == "auto-restart"
                    || summary.flapping.contains(&entry.name)
            })
            .filter(|entry| displayable(&entry.name))
            .collect();
        interesting.sort_by(|left, right| {
            let weight = |entry: &UnitEntry| {
                self.tracker.increase(&entry.name, round.now_millis, window).unwrap_or(0)
            };
            weight(right).cmp(&weight(left)).then_with(|| left.name.cmp(&right.name))
        });
        for entry in interesting.into_iter().take(self.settings.max_named_units) {
            let labels = Labels::single("unit", entry.name.clone());
            if entry.active_state == "failed" {
                buffer.labeled_count(&SYSTEMD_UNIT_FAILED, &labels, 1);
            }
            if let Some(restarts) = self.tracker.restarts(&entry.name) {
                buffer.labeled_count(&SYSTEMD_UNIT_RESTARTS, &labels, restarts);
            }
            let entered =
                self.tracker.active_enter_micros(&entry.name).filter(|micros| *micros > 0);
            if let Some(entered) = entered.filter(|micros| wall_micros >= *micros) {
                let seconds = sysora_telemetry::lossy_f64(wall_micros - entered) / 1_000_000.0;
                buffer.labeled(&SYSTEMD_UNIT_AGE_SECONDS, &labels, seconds);
            }
        }
    }

    fn samples(&self, context: &CollectContext<'_>, round: &Round) -> Vec<Sample> {
        let wall_micros = context.at.as_unix_millis().saturating_mul(1_000);
        let summary = self.tracker.summary(
            round.now_millis,
            wall_micros,
            self.settings.flap_window,
            self.settings.flap_restarts,
        );
        let mut buffer = SampleBuffer::new(context.at);
        self.census_samples(&mut buffer, round);
        Self::restart_samples(context, &mut buffer, round, &summary);
        self.named_samples(&mut buffer, round, &summary, wall_micros);
        buffer.finish()
    }
}

impl Collector for SystemdUnitsCollector {
    fn name(&self) -> &'static str {
        "systemd-units"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let socket = context.paths.host_path(&self.settings.socket);
        let deadline = Instant::now() + self.settings.timeout;
        let fail = |error| collect_error(error, &socket, MAX_MESSAGE_BYTES);
        let mut connection =
            Connection::open(&socket, self.connection_settings(), deadline).map_err(fail)?;
        let list = systemd::list_units(&mut connection, self.settings.max_units, deadline)
            .map_err(fail)?;
        let counts = census(&list.entries);
        self.tracker.forget_unlisted(&list.entries);
        let choice = self.tracker.choose(&list.entries, self.settings.max_property_units);
        let mut findings = Findings::default();
        self.note_limits(&list, &choice, &mut findings);
        let paths: Vec<&str> =
            choice.indices.iter().map(|index| list.entries[*index].object_path.as_str()).collect();
        let reads = systemd::read_service_states(&mut connection, &paths, deadline);
        let now_millis = u64::try_from(context.elapsed.as_millis()).unwrap_or(u64::MAX);
        let stats = self.record_reads(&list, &choice, &reads, now_millis, &mut findings);
        findings.report(context);
        let round = Round { list, counts, choice, reads, stats, now_millis };
        Ok(self.samples(context, &round))
    }
}
