use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_redact::Redactor;
use sysora_telemetry::{Labels, Reason, ReasonCode, Sample, Timestamp};

use super::JournalSettings;
use super::entry::{Entry, Signal, parse_line, valid_cursor};
use super::event::{JournalEvent, PRIORITIES};
use super::runner::{Ending, Finished, Flow, Limits, run};
use crate::buffer::SampleBuffer;
use crate::events::HostEvent;
use crate::sources_metric::{
    JOURNAL_CURSOR_RESETS_TOTAL, JOURNAL_ENTRIES_PER_SECOND, JOURNAL_ENTRIES_TOTAL,
    JOURNAL_JOB_FAILURES_TOTAL, JOURNAL_MALFORMED_TOTAL, JOURNAL_ROUNDS_TRUNCATED_TOTAL,
    JOURNAL_UNIT_ENTRIES_TOTAL, JOURNAL_UNIT_FAILURES_TOTAL, JOURNAL_UNIT_RESTARTS_TOTAL,
    JOURNAL_UNLABELED_ENTRIES_TOTAL,
};
use crate::{CollectContext, CollectError, Collector};

const FIELDS: &str = "PRIORITY,_SYSTEMD_UNIT,MESSAGE_ID";
const CAPTURE_INPUT_BYTES: usize = 4_096;
const MAX_UNIT_LABEL_BYTES: usize = 128;
const NO_PRIORITY: usize = 8;
const OTHER_USERS_HINT: &str = "not seeing messages from other users";
const NO_FILES_HINT: &str = "No journal files were found";
const PERMISSION_HINTS: [&str; 2] = ["Permission denied", "Operation not permitted"];
const CURSOR_HINT: &str = "Failed to seek to cursor";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hint {
    Quiet,
    OtherUsers,
    NoFiles,
    Permission,
    Cursor,
}

fn classify(stderr: &[u8]) -> Hint {
    let text = String::from_utf8_lossy(stderr);
    if text.contains(CURSOR_HINT) {
        Hint::Cursor
    } else if PERMISSION_HINTS.iter().any(|hint| text.contains(hint)) {
        Hint::Permission
    } else if text.contains(NO_FILES_HINT) {
        Hint::NoFiles
    } else if text.contains(OTHER_USERS_HINT) {
        Hint::OtherUsers
    } else {
        Hint::Quiet
    }
}

fn displayable(unit: &str) -> bool {
    unit.len() <= MAX_UNIT_LABEL_BYTES && unit.chars().all(|character| character.is_ascii_graphic())
}

fn clean(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end)
        .unwrap_or_default()
        .chars()
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect()
}

fn executable(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|path| {
            fs::metadata(path)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .cloned()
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

#[derive(Debug, Default)]
struct Totals {
    priorities: [u64; 9],
    unlabeled: u64,
    unit_failures: u64,
    job_failures: u64,
    restarts: u64,
    malformed: u64,
    truncated_rounds: u64,
    cursor_resets: u64,
}

struct Tally<'a> {
    settings: &'a JournalSettings,
    redactor: &'a Redactor,
    known_units: &'a BTreeMap<String, u64>,
    at: Timestamp,
    baseline: bool,
    seen: u64,
    cursor: Option<String>,
    delta: Delta,
}

#[derive(Debug, Default)]
struct Delta {
    malformed: u64,
    priorities: [u64; 9],
    units: BTreeMap<String, u64>,
    unlabeled: u64,
    unit_failures: u64,
    job_failures: u64,
    restarts: u64,
    events: Vec<HostEvent>,
}

impl Tally<'_> {
    fn unit_room(&self, unit: &str) -> bool {
        self.known_units.contains_key(unit)
            || self.delta.units.contains_key(unit)
            || self.known_units.len() + self.delta.units.len() < self.settings.max_units
    }

    fn capture(&mut self, entry: &Entry) {
        let settings = self.settings;
        if !settings.capture_messages || self.delta.events.len() >= settings.max_messages_per_round
        {
            return;
        }
        let (Some(priority), Some(message)) = (entry.priority, entry.message.as_deref()) else {
            return;
        };
        if priority > settings.capture_max_priority {
            return;
        }
        let redacted = self.redactor.redact(message);
        self.delta.events.push(HostEvent::Journal(JournalEvent {
            at: self.at,
            priority,
            unit: entry.unit.clone().filter(|unit| displayable(unit)),
            message: clean(&redacted.text, settings.message_bytes),
            redactions: redacted.report.total(),
            entry_micros: entry.realtime_micros,
        }));
    }

    fn absorb(&mut self, entry: &Entry) {
        self.seen += 1;
        self.delta.priorities[entry.priority.map_or(NO_PRIORITY, usize::from)] += 1;
        if self.settings.unit_labels {
            match entry.unit.as_deref().filter(|unit| displayable(unit)) {
                Some(unit) if self.unit_room(unit) => {
                    *self.delta.units.entry(unit.to_owned()).or_default() += 1;
                }
                _ => self.delta.unlabeled += 1,
            }
        }
        match entry.signal {
            Some(Signal::UnitFailed) => self.delta.unit_failures += 1,
            Some(Signal::JobFailed) => self.delta.job_failures += 1,
            Some(Signal::RestartScheduled) => self.delta.restarts += 1,
            None => {}
        }
        self.capture(entry);
    }

    fn line(&mut self, line: &[u8]) -> Flow {
        match parse_line(line, self.settings.capture_messages) {
            Ok(entry) => {
                if self.baseline {
                    self.cursor = Some(entry.cursor);
                    return Flow::Stop;
                }
                if usize::try_from(self.seen).unwrap_or(usize::MAX)
                    >= self.settings.max_entries_per_round
                {
                    return Flow::Stop;
                }
                self.cursor = Some(entry.cursor.clone());
                self.absorb(&entry);
            }
            Err(_) if line.starts_with(b"-- ") => {}
            Err(_) => self.delta.malformed += 1,
        }
        Flow::Continue
    }
}

#[derive(Debug)]
pub struct JournalCollector {
    settings: JournalSettings,
    redactor: Redactor,
    cursor: Option<String>,
    program: Option<PathBuf>,
    totals: Totals,
    units: BTreeMap<String, u64>,
    previous: Option<Duration>,
    events: Vec<HostEvent>,
}

impl JournalCollector {
    pub fn new(settings: JournalSettings) -> Self {
        Self {
            settings,
            redactor: Redactor::default().with_max_input(CAPTURE_INPUT_BYTES),
            cursor: None,
            program: None,
            totals: Totals::default(),
            units: BTreeMap::new(),
            previous: None,
            events: Vec::new(),
        }
    }

    fn program(&mut self) -> Result<PathBuf, CollectError> {
        if let Some(program) = &self.program {
            return Ok(program.clone());
        }
        let Some(found) = executable(&self.settings.executables) else {
            let first = self
                .settings
                .executables
                .first()
                .map_or_else(|| PathBuf::from("journalctl"), Clone::clone);
            return Err(CollectError::read(
                &first,
                io::Error::new(io::ErrorKind::NotFound, "no journalctl in the configured paths"),
            ));
        };
        self.program = Some(found.clone());
        Ok(found)
    }

    fn arguments(&self, context: &CollectContext<'_>) -> Vec<OsString> {
        let mut fields = FIELDS.to_owned();
        if self.settings.capture_messages {
            fields.push_str(",MESSAGE");
        }
        let mut arguments: Vec<OsString> = vec![
            "--no-pager".into(),
            "--output=json".into(),
            format!("--output-fields={fields}").into(),
        ];
        if let Some(directory) = &self.settings.directory {
            let mut flag = OsString::from("--directory=");
            flag.push(context.paths.host_path(directory));
            arguments.push(flag);
        }
        match &self.cursor {
            Some(cursor) if valid_cursor(cursor) => {
                arguments.push(format!("--after-cursor={cursor}").into());
            }
            _ => arguments.push("--lines=1".into()),
        }
        arguments
    }

    fn samples(&self, context: &CollectContext<'_>, rate: Option<f64>) -> Vec<Sample> {
        let mut buffer = SampleBuffer::new(context.at);
        for (index, name) in PRIORITIES.iter().chain(["none"].iter()).enumerate() {
            buffer.labeled_count(
                &JOURNAL_ENTRIES_TOTAL,
                &Labels::single("priority", *name),
                self.totals.priorities[index],
            );
        }
        if let Some(rate) = rate {
            buffer.gauge(&JOURNAL_ENTRIES_PER_SECOND, rate);
        }
        if self.settings.unit_labels {
            for (unit, count) in &self.units {
                buffer.labeled_count(
                    &JOURNAL_UNIT_ENTRIES_TOTAL,
                    &Labels::single("unit", unit.clone()),
                    *count,
                );
            }
            buffer.count(&JOURNAL_UNLABELED_ENTRIES_TOTAL, self.totals.unlabeled);
        }
        buffer.count(&JOURNAL_UNIT_FAILURES_TOTAL, self.totals.unit_failures);
        buffer.count(&JOURNAL_JOB_FAILURES_TOTAL, self.totals.job_failures);
        buffer.count(&JOURNAL_UNIT_RESTARTS_TOTAL, self.totals.restarts);
        buffer.count(&JOURNAL_MALFORMED_TOTAL, self.totals.malformed);
        buffer.count(&JOURNAL_ROUNDS_TRUNCATED_TOTAL, self.totals.truncated_rounds);
        buffer.count(&JOURNAL_CURSOR_RESETS_TOTAL, self.totals.cursor_resets);
        buffer.finish()
    }

    fn merge(&mut self, delta: Delta) -> Vec<HostEvent> {
        for (total, add) in self.totals.priorities.iter_mut().zip(delta.priorities) {
            *total += add;
        }
        for (unit, add) in delta.units {
            *self.units.entry(unit).or_default() += add;
        }
        self.totals.unlabeled += delta.unlabeled;
        self.totals.unit_failures += delta.unit_failures;
        self.totals.job_failures += delta.job_failures;
        self.totals.restarts += delta.restarts;
        self.totals.malformed += delta.malformed;
        delta.events
    }

    fn judge(
        &mut self,
        program: &Path,
        finished: &Finished,
        hint: Hint,
        baseline: bool,
        seen: u64,
    ) -> Result<(bool, Findings), CollectError> {
        let mut findings = Findings::default();
        let mut partial = false;
        match finished.ending {
            Ending::Exited(Some(0)) if hint == Hint::NoFiles && seen == 0 => {
                return Err(CollectError::read(
                    program,
                    io::Error::new(io::ErrorKind::NotFound, "journalctl found no journal files"),
                ));
            }
            Ending::Exited(Some(0)) => {}
            Ending::Stopped if baseline => {}
            Ending::Exited(Some(_)) if hint == Hint::Cursor => {
                self.cursor = None;
                self.totals.cursor_resets += 1;
                partial = true;
                findings.add(
                    ReasonCode::Limited,
                    "the journal refused the saved position, which was reset, and the entries since the last reading were not counted".to_owned(),
                );
            }
            Ending::Exited(Some(code)) => {
                let kind = match hint {
                    Hint::Permission => io::ErrorKind::PermissionDenied,
                    Hint::NoFiles => io::ErrorKind::NotFound,
                    _ => io::ErrorKind::Other,
                };
                return Err(CollectError::read(
                    program,
                    io::Error::new(kind, format!("journalctl exited with status {code}")),
                ));
            }
            Ending::Exited(None) => {
                return Err(CollectError::read(
                    program,
                    io::Error::other("journalctl was ended by a signal"),
                ));
            }
            Ending::Stopped => {
                self.totals.truncated_rounds += 1;
                partial = true;
                findings.add(
                    ReasonCode::Limited,
                    format!(
                        "the limit of {} entries a round was reached, the rest is read in the next rounds",
                        self.settings.max_entries_per_round
                    ),
                );
            }
            Ending::TimedOut if seen == 0 => {
                return Err(CollectError::read(
                    program,
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        "journalctl read nothing before the timeout and was killed",
                    ),
                ));
            }
            Ending::TimedOut => {
                partial = true;
                findings.add(
                    ReasonCode::DeadlineExceeded,
                    "journalctl did not finish before the timeout and was killed".to_owned(),
                );
            }
            Ending::OutputLimit => {
                self.totals.truncated_rounds += 1;
                partial = true;
                findings.add(
                    ReasonCode::Limited,
                    format!(
                        "the output limit of {} bytes was reached and journalctl was killed",
                        self.settings.max_output_bytes
                    ),
                );
            }
        }
        if hint == Hint::OtherUsers {
            findings.add(
                ReasonCode::Limited,
                "the user sees only its own messages, add it to the systemd-journal or adm group"
                    .to_owned(),
            );
        }
        Ok((partial, findings))
    }

    fn rate(
        &self,
        context: &CollectContext<'_>,
        baseline: bool,
        partial: bool,
        seen: u64,
    ) -> Option<f64> {
        if baseline || partial {
            return None;
        }
        let interval = context.elapsed.checked_sub(self.previous?)?;
        (!interval.is_zero()).then(|| sysora_telemetry::lossy_f64(seen) / interval.as_secs_f64())
    }
}

impl Collector for JournalCollector {
    fn name(&self) -> &'static str {
        "journal"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let program = self.program()?;
        let arguments = self.arguments(context);
        let limits = Limits {
            timeout: self.settings.timeout,
            max_output_bytes: self.settings.max_output_bytes,
        };
        let mut tally = Tally {
            settings: &self.settings,
            redactor: &self.redactor,
            known_units: &self.units,
            at: context.at,
            baseline: self.cursor.is_none(),
            seen: 0,
            cursor: None,
            delta: Delta::default(),
        };
        let outcome = run(&program, &arguments, limits, |line| tally.line(line));
        let finished = match outcome {
            Ok(finished) => finished,
            Err(error) => {
                if error.kind() == io::ErrorKind::NotFound {
                    self.program = None;
                }
                return Err(CollectError::read(&program, error));
            }
        };
        let (baseline, seen, last_cursor) = (tally.baseline, tally.seen, tally.cursor.take());
        let mut delta = tally.delta;
        delta.malformed += finished.oversized_lines;
        let hint = classify(&finished.stderr);
        let (partial, findings) = self.judge(&program, &finished, hint, baseline, seen)?;
        let events = self.merge(delta);
        self.events.extend(events);
        if let Some(cursor) = last_cursor {
            self.cursor = Some(cursor);
        }
        let rate = self.rate(context, baseline, partial, seen);
        self.previous = if partial { None } else { Some(context.elapsed) };
        findings.report(context);
        Ok(self.samples(context, rate))
    }

    fn take_events(&mut self) -> Vec<HostEvent> {
        std::mem::take(&mut self.events)
    }
}
