#![cfg(feature = "journal")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sysora_telemetry::{CapabilityState, Reason, ReasonCode, Sample};
use tempfile::TempDir;

use super::{JournalCollector, JournalSettings};
use crate::testing::{FakeHost, count, has, value, value_where};
use crate::{CollectContext, Collector, HostEvent, Note};

const JOURNAL_SCRIPT: &str = r#"#!/bin/sh
dir=$(dirname "$0")
printf '%s\n' "$*" >> "$dir/calls"
env > "$dir/env.txt"
cursor=""
for arg in "$@"; do
  case "$arg" in
    --after-cursor=*) cursor="${arg#--after-cursor=}" ;;
  esac
done
if [ -z "$cursor" ]; then
  tail -n 1 "$dir/entries"
  exit 0
fi
line=$(grep -n -F "\"__CURSOR\":\"$cursor\"" "$dir/entries" | head -n 1 | cut -d: -f1)
if [ -z "$line" ]; then
  echo "Failed to seek to cursor: Invalid argument" >&2
  exit 1
fi
tail -n +$((line + 1)) "$dir/entries"
"#;

const UNIT_FAILED: &str = "d9b373ed55a64feb8242e02dbe79a49c";
const JOB_FAILED: &str = "be02cf6855d2428ba40df7e9d022f03d";
const RESTART_SCHEDULED: &str = "5eb03494b6584870a536b337290809b3";

struct Fake {
    dir: TempDir,
}

impl Fake {
    fn script(body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("journalctl");
        fs::write(&program, body).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }

    fn journal(entries: &[String]) -> Self {
        let fake = Self::script(JOURNAL_SCRIPT);
        fake.entries(entries);
        fake
    }

    fn entries(&self, entries: &[String]) {
        let mut text = entries.join("\n");
        text.push('\n');
        fs::write(self.dir.path().join("entries"), text).unwrap();
    }

    fn append(&self, entries: &[String]) {
        let path = self.dir.path().join("entries");
        let mut text = fs::read_to_string(&path).unwrap();
        for entry in entries {
            text.push_str(entry);
            text.push('\n');
        }
        fs::write(path, text).unwrap();
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join("journalctl")
    }

    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    fn calls(&self) -> Vec<String> {
        self.file("calls").lines().map(str::to_owned).collect()
    }
}

fn entry(number: u32, priority: &str, unit: &str, extra: &str) -> String {
    format!(
        r#"{{"__CURSOR":"s=a;i={number:x}","__REALTIME_TIMESTAMP":"{}","_BOOT_ID":"b","PRIORITY":"{priority}","_SYSTEMD_UNIT":"{unit}"{extra}}}"#,
        1_700_000_000_000_000_u64 + u64::from(number)
    )
}

fn plain(number: u32) -> String {
    entry(number, "6", "app.service", "")
}

fn collector(fake: &Fake, change: impl FnOnce(&mut JournalSettings)) -> JournalCollector {
    let mut settings = JournalSettings {
        executables: vec![fake.program()],
        timeout: Duration::from_secs(5),
        ..JournalSettings::default()
    };
    change(&mut settings);
    JournalCollector::new(settings)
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

fn round(collector: &mut JournalCollector, host: &FakeHost, seconds: u64) -> (Vec<Sample>, Taken) {
    let context = host.context(seconds);
    let samples = collector.collect(&context).unwrap();
    (samples, taken(&context))
}

fn total(samples: &[Sample], priority: &str) -> f64 {
    value_where(samples, "journal.entries_total", "priority", priority)
}

fn pid_is_gone(fake: &Fake) -> bool {
    let pid = fake.file("pid");
    let pid = pid.trim();
    !pid.is_empty() && !Path::new(&format!("/proc/{pid}")).exists()
}

#[test]
fn the_first_round_sets_the_position_and_counts_nothing() {
    let fake = Fake::journal(&[plain(1), plain(2), plain(3)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    let (samples, notes) = round(&mut journal, &host, 0);
    assert_eq!(count(&samples, "journal.entries_total"), 9);
    assert_eq!(total(&samples, "info"), 0.0);
    assert!(!has(&samples, "journal.entries_per_second"));
    assert_eq!(notes.degradations.len(), 0);
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].ends_with("--lines=1"), "{calls:?}");
    let (samples, _) = round(&mut journal, &host, 10);
    assert_eq!(total(&samples, "info"), 0.0);
    assert!(fake.calls()[1].contains("--after-cursor=s=a;i=3"));
}

#[test]
fn later_rounds_count_each_new_entry_exactly_once() {
    let fake = Fake::journal(&[plain(1), plain(2)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    round(&mut journal, &host, 0);
    fake.append(&[entry(3, "3", "app.service", ""), plain(4)]);
    let (samples, _) = round(&mut journal, &host, 10);
    assert_eq!(total(&samples, "err"), 1.0);
    assert_eq!(total(&samples, "info"), 1.0);
    let (samples, _) = round(&mut journal, &host, 20);
    assert_eq!(total(&samples, "err"), 1.0);
    assert_eq!(total(&samples, "info"), 1.0);
    fake.append(&[plain(5)]);
    let (samples, _) = round(&mut journal, &host, 30);
    assert_eq!(total(&samples, "info"), 2.0);
    let calls = fake.calls();
    assert!(calls[1].contains("--after-cursor=s=a;i=2"));
    assert!(calls[2].contains("--after-cursor=s=a;i=4"));
    assert!(calls[3].contains("--after-cursor=s=a;i=4"));
}

#[test]
fn a_restarted_agent_does_not_replay_old_entries() {
    let fake = Fake::journal(&[plain(1), plain(2), plain(3)]);
    let host = FakeHost::new();
    let mut first = collector(&fake, |_| {});
    round(&mut first, &host, 0);
    fake.append(&[plain(4)]);
    let (samples, _) = round(&mut first, &host, 10);
    assert_eq!(total(&samples, "info"), 1.0);
    let mut second = collector(&fake, |_| {});
    let (samples, _) = round(&mut second, &host, 0);
    assert_eq!(total(&samples, "info"), 0.0);
}

#[test]
fn the_rate_uses_the_monotonic_interval_and_a_clock_that_jumps_changes_nothing() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    let context = host.context_at(1_000_000, 0);
    journal.collect(&context).unwrap();
    fake.append(&[plain(2), plain(3), plain(4), plain(5), plain(6)]);
    let context = host.context_at(10, 10);
    let samples = journal.collect(&context).unwrap();
    assert!((value(&samples, "journal.entries_per_second") - 0.5).abs() < 1e-9);
    assert_eq!(total(&samples, "info"), 5.0);
    let context = host.context_at(5_000_000, 10);
    let samples = journal.collect(&context).unwrap();
    assert!(!has(&samples, "journal.entries_per_second"));
    assert_eq!(total(&samples, "info"), 5.0);
}

#[test]
fn entries_are_counted_by_priority_and_an_entry_without_one_is_none() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    round(&mut journal, &host, 0);
    let priorities: Vec<String> = (0..8)
        .map(|priority| entry(10 + priority, &priority.to_string(), "x.service", ""))
        .collect();
    fake.append(&priorities);
    fake.append(&[
        r#"{"__CURSOR":"s=a;i=ff","PRIORITY":"nine"}"#.to_owned(),
        r#"{"__CURSOR":"s=a;i=fe"}"#.to_owned(),
    ]);
    let (samples, _) = round(&mut journal, &host, 10);
    for name in ["emerg", "alert", "crit", "err", "warning", "notice", "info", "debug"] {
        assert_eq!(total(&samples, name), 1.0, "{name}");
    }
    assert_eq!(total(&samples, "none"), 2.0);
}

#[test]
fn units_are_labels_only_when_the_operator_asks_and_are_capped() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut quiet = collector(&fake, |_| {});
    round(&mut quiet, &host, 0);
    fake.append(&[plain(2)]);
    let (samples, _) = round(&mut quiet, &host, 10);
    assert!(!has(&samples, "journal.unit_entries_total"));
    assert!(!has(&samples, "journal.unlabeled_entries_total"));
    assert!(samples.iter().all(|sample| sample.labels.get("unit").is_none()));

    let mut labeled = collector(&fake, |settings| {
        settings.unit_labels = true;
        settings.max_units = 2;
    });
    round(&mut labeled, &host, 0);
    fake.append(&[
        entry(3, "6", "a.service", ""),
        entry(4, "6", "a.service", ""),
        entry(5, "6", "b.service", ""),
        entry(6, "6", "c.service", ""),
        entry(7, "6", "bad unit.service", ""),
        r#"{"__CURSOR":"s=a;i=8","PRIORITY":"6"}"#.to_owned(),
    ]);
    let (samples, _) = round(&mut labeled, &host, 10);
    let unit = |name| value_where(&samples, "journal.unit_entries_total", "unit", name);
    assert_eq!(unit("a.service"), 2.0);
    assert_eq!(unit("b.service"), 1.0);
    assert_eq!(count(&samples, "journal.unit_entries_total"), 2);
    assert_eq!(value(&samples, "journal.unlabeled_entries_total"), 3.0);
}

#[test]
fn failures_and_restarts_are_counted_from_the_message_id() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    round(&mut journal, &host, 0);
    let id = |number: u32, id: &str| {
        entry(number, "4", "init.scope", &format!(r#","MESSAGE_ID":"{id}""#))
    };
    fake.append(&[
        id(2, UNIT_FAILED),
        id(3, UNIT_FAILED),
        id(4, JOB_FAILED),
        id(5, RESTART_SCHEDULED),
        id(6, RESTART_SCHEDULED),
        id(7, RESTART_SCHEDULED),
        id(8, "98e322203f7a4ed290d09fe03c09fe15"),
    ]);
    let (samples, _) = round(&mut journal, &host, 10);
    assert_eq!(value(&samples, "journal.unit_failures_total"), 2.0);
    assert_eq!(value(&samples, "journal.job_failures_total"), 1.0);
    assert_eq!(value(&samples, "journal.unit_restarts_total"), 3.0);
    assert_eq!(total(&samples, "warning"), 7.0);
}

#[test]
fn the_entry_limit_ends_the_run_and_the_rest_is_read_in_the_next_rounds() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| settings.max_entries_per_round = 2);
    round(&mut journal, &host, 0);
    fake.append(&[plain(2), plain(3), plain(4), plain(5), plain(6)]);
    let (samples, notes) = round(&mut journal, &host, 10);
    assert_eq!(total(&samples, "info"), 2.0);
    assert_eq!(value(&samples, "journal.rounds_truncated_total"), 1.0);
    assert!(!has(&samples, "journal.entries_per_second"));
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    let (samples, _) = round(&mut journal, &host, 20);
    assert_eq!(total(&samples, "info"), 4.0);
    assert_eq!(value(&samples, "journal.rounds_truncated_total"), 2.0);
    let (samples, notes) = round(&mut journal, &host, 30);
    assert_eq!(total(&samples, "info"), 5.0);
    assert_eq!(value(&samples, "journal.rounds_truncated_total"), 2.0);
    assert_eq!(notes.degradations.len(), 0);
    assert!(!has(&samples, "journal.entries_per_second"));
    let (samples, notes) = round(&mut journal, &host, 40);
    assert_eq!(total(&samples, "info"), 5.0);
    assert_eq!(notes.degradations.len(), 0);
    assert_eq!(value(&samples, "journal.entries_per_second"), 0.0);
}

#[test]
fn a_round_that_ends_exactly_at_the_limit_is_not_truncated() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| settings.max_entries_per_round = 3);
    round(&mut journal, &host, 0);
    fake.append(&[plain(2), plain(3), plain(4)]);
    let (samples, notes) = round(&mut journal, &host, 10);
    assert_eq!(total(&samples, "info"), 3.0);
    assert_eq!(value(&samples, "journal.rounds_truncated_total"), 0.0);
    assert_eq!(notes.degradations.len(), 0);
    assert!((value(&samples, "journal.entries_per_second") - 0.3).abs() < 1e-9);
    fake.append(&[plain(5), plain(6), plain(7), plain(8)]);
    let (samples, notes) = round(&mut journal, &host, 20);
    assert_eq!(total(&samples, "info"), 6.0);
    assert_eq!(value(&samples, "journal.rounds_truncated_total"), 1.0);
    assert_eq!(notes.degradations.len(), 1);
    assert!(fake.calls()[2].contains("--after-cursor=s=a;i=4"));
    let (samples, _) = round(&mut journal, &host, 30);
    assert_eq!(total(&samples, "info"), 7.0);
    assert!(fake.calls()[3].contains("--after-cursor=s=a;i=7"));
}

#[test]
fn a_flood_is_cut_by_the_entry_limit_and_the_child_is_killed_and_reaped() {
    let fake = Fake::script(
        "#!/bin/sh\ndir=$(dirname \"$0\")\necho $$ > \"$dir/pid\"\ncase \"$*\" in\n  *--after-cursor=*) exec yes '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}' ;;\n  *) echo '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}' ;;\nesac\n",
    );
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| settings.max_entries_per_round = 100);
    round(&mut journal, &host, 0);
    let started = Instant::now();
    let (samples, notes) = round(&mut journal, &host, 10);
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(total(&samples, "info"), 100.0);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(pid_is_gone(&fake));
}

#[test]
fn a_flood_is_cut_by_the_output_limit_too() {
    let fake = Fake::script(
        "#!/bin/sh\ndir=$(dirname \"$0\")\necho $$ > \"$dir/pid\"\ncase \"$*\" in\n  *--after-cursor=*) exec yes '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\",\"MESSAGE\":\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\"}' ;;\n  *) echo '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}' ;;\nesac\n",
    );
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| settings.max_output_bytes = 8_192);
    round(&mut journal, &host, 0);
    let (samples, notes) = round(&mut journal, &host, 10);
    let counted = total(&samples, "info");
    assert!(counted > 0.0 && counted < 100.0, "{counted}");
    assert_eq!(value(&samples, "journal.rounds_truncated_total"), 1.0);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(notes.degradations[0].detail.contains("8192"));
    assert!(pid_is_gone(&fake));
}

#[test]
fn a_journalctl_that_hangs_is_killed_at_the_timeout_and_is_stuck() {
    let fake =
        Fake::script("#!/bin/sh\ndir=$(dirname \"$0\")\necho $$ > \"$dir/pid\"\nexec sleep 30\n");
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| settings.timeout = Duration::from_millis(300));
    let context = host.context(0);
    let started = Instant::now();
    let error = journal.collect(&context).unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(error.capability(), (CapabilityState::Stuck, ReasonCode::DeadlineExceeded));
    assert!(pid_is_gone(&fake));
}

#[test]
fn a_journalctl_that_stops_after_some_entries_keeps_what_it_printed() {
    let fake = Fake::script(
        "#!/bin/sh\ncase \"$*\" in\n  *--after-cursor=*) echo '{\"__CURSOR\":\"s=a;i=2\",\"PRIORITY\":\"6\"}'; echo '{\"__CURSOR\":\"s=a;i=3\",\"PRIORITY\":\"6\"}'; exec sleep 30 ;;\n  *) echo '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}' ;;\nesac\n",
    );
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| settings.timeout = Duration::from_millis(400));
    round(&mut journal, &host, 0);
    let (samples, notes) = round(&mut journal, &host, 10);
    assert_eq!(total(&samples, "info"), 2.0);
    assert_eq!(notes.degradations[0].code, ReasonCode::DeadlineExceeded);
    assert!(!has(&samples, "journal.entries_per_second"));
}

#[test]
fn a_failing_journalctl_is_reported_without_repeating_its_text() {
    let fake = Fake::script(
        "#!/bin/sh\necho 'SENTINEL-TEXT from the tool' >&2\necho 'SENTINEL-LINE' \nexit 3\n",
    );
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    let context = host.context(0);
    let error = journal.collect(&context).unwrap_err();
    assert_eq!(error.capability(), (CapabilityState::Degraded, ReasonCode::Faulted));
    let shown = format!("{error} {error:?}");
    assert!(shown.contains("status 3"), "{shown}");
    assert!(!shown.contains("SENTINEL"), "{shown}");
}

#[test]
fn a_denied_read_is_denied_and_the_text_decides_only_the_kind() {
    let fake = Fake::script("#!/bin/sh\necho 'Permission denied' >&2\nexit 1\n");
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    let context = host.context(0);
    let error = journal.collect(&context).unwrap_err();
    assert_eq!(error.capability(), (CapabilityState::Denied, ReasonCode::PermissionDenied));
}

#[test]
fn a_host_without_journal_files_is_unsupported() {
    let fake = Fake::script("#!/bin/sh\necho 'No journal files were found.' >&2\nexit 0\n");
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    let context = host.context(0);
    let error = journal.collect(&context).unwrap_err();
    assert_eq!(error.capability(), (CapabilityState::Unsupported, ReasonCode::NotPresent));
}

#[test]
fn a_missing_or_not_executable_journalctl_is_unsupported() {
    let host = FakeHost::new();
    let dir = tempfile::tempdir().unwrap();
    let plain_file = dir.path().join("journalctl");
    fs::write(&plain_file, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&plain_file, fs::Permissions::from_mode(0o644)).unwrap();
    for paths in [vec![dir.path().join("absent")], vec![plain_file.clone()], Vec::new()] {
        let settings = JournalSettings { executables: paths, ..JournalSettings::default() };
        let mut journal = JournalCollector::new(settings);
        let context = host.context(0);
        let error = journal.collect(&context).unwrap_err();
        assert_eq!(error.capability(), (CapabilityState::Unsupported, ReasonCode::NotPresent));
    }
}

#[test]
fn the_first_usable_executable_of_the_list_is_used() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let settings = JournalSettings {
        executables: vec![PathBuf::from("/nonexistent/journalctl"), fake.program()],
        ..JournalSettings::default()
    };
    let mut journal = JournalCollector::new(settings);
    round(&mut journal, &host, 0);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn a_user_that_sees_only_its_own_messages_is_reported_as_limited() {
    let fake = Fake::script(
        "#!/bin/sh\necho 'Hint: You are currently not seeing messages from other users and the system.' >&2\necho '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}'\n",
    );
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    let (samples, notes) = round(&mut journal, &host, 0);
    assert!(has(&samples, "journal.entries_total"));
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(notes.degradations[0].detail.contains("systemd-journal"));
}

#[test]
fn a_position_that_the_journal_refuses_is_reset_and_counted() {
    let fake = Fake::journal(&[plain(1), plain(2)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    round(&mut journal, &host, 0);
    fake.append(&[plain(3)]);
    let (samples, _) = round(&mut journal, &host, 10);
    assert_eq!(total(&samples, "info"), 1.0);
    fake.entries(&[plain(100), plain(101)]);
    let (samples, notes) = round(&mut journal, &host, 20);
    assert_eq!(value(&samples, "journal.cursor_resets_total"), 1.0);
    assert_eq!(total(&samples, "info"), 1.0);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(!has(&samples, "journal.entries_per_second"));
    fake.append(&[plain(102)]);
    let (samples, notes) = round(&mut journal, &host, 30);
    assert_eq!(total(&samples, "info"), 1.0);
    assert_eq!(notes.degradations.len(), 0);
    fake.append(&[plain(103)]);
    let (samples, _) = round(&mut journal, &host, 40);
    assert_eq!(total(&samples, "info"), 2.0);
    assert!(fake.calls()[3].contains("--lines=1"));
}

#[test]
fn lines_that_are_not_entries_are_counted_and_skipped() {
    let long = "x".repeat(200_000);
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n  *--after-cursor=*)\n    echo '{{\"__CURSOR\":\"s=a;i=2\",\"PRIORITY\":\"6\"}}'\n    echo 'garbage that is not json'\n    echo '-- No entries --'\n    echo '[1,2,3]'\n    echo '{{\"__CURSOR\":\"s=a;i=3\",\"MESSAGE\":\"{long}\"}}'\n    echo '{{\"PRIORITY\":\"6\"}}'\n    echo '{{\"__CURSOR\":\"s=a;i=4\",\"PRIORITY\":\"6\"}}'\n    printf '{{\"__CURSOR\":\"s=a;i=5\",\"PRIORITY\":\"6\"}}'\n    ;;\n  *) echo '{{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}}' ;;\nesac\n"
    );
    let fake = Fake::script(&script);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    round(&mut journal, &host, 0);
    let (samples, _) = round(&mut journal, &host, 10);
    assert_eq!(total(&samples, "info"), 3.0);
    assert_eq!(value(&samples, "journal.malformed_total"), 4.0);
}

#[test]
fn a_flood_on_standard_error_neither_blocks_nor_grows_without_bound() {
    let fake = Fake::script(
        "#!/bin/sh\nhead -c 2000000 /dev/zero | tr '\\0' 'e' >&2\necho '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}'\n",
    );
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    let started = Instant::now();
    let (samples, notes) = round(&mut journal, &host, 0);
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(has(&samples, "journal.entries_total"));
    assert_eq!(notes.degradations.len(), 0);
}

#[test]
fn the_arguments_are_fixed_and_the_environment_is_cleared() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    round(&mut journal, &host, 0);
    fake.append(&[plain(2)]);
    round(&mut journal, &host, 10);
    let calls = fake.calls();
    assert_eq!(
        calls[0],
        "--no-pager --output=json --output-fields=PRIORITY,_SYSTEMD_UNIT,MESSAGE_ID --lines=1"
    );
    assert_eq!(
        calls[1],
        "--no-pager --output=json --output-fields=PRIORITY,_SYSTEMD_UNIT,MESSAGE_ID --after-cursor=s=a;i=1"
    );
    let environment = fake.file("env.txt");
    assert!(environment.lines().any(|line| line == "LC_ALL=C"), "{environment}");
    for name in ["PATH=", "HOME=", "USER=", "LANG="] {
        assert!(!environment.lines().any(|line| line.starts_with(name)), "{environment}");
    }
}

#[test]
fn a_directory_setting_is_resolved_below_the_host_root_and_messages_add_a_field() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| {
        settings.directory = Some(PathBuf::from("/var/log/journal"));
        settings.capture_messages = true;
    });
    round(&mut journal, &host, 0);
    let expected = host.paths().host_path("/var/log/journal");
    let call = fake.calls().remove(0);
    assert!(call.contains(",MESSAGE "), "{call}");
    assert!(call.contains(&format!("--directory={}", expected.display())), "{call}");
}

#[test]
fn no_message_is_read_or_kept_unless_the_operator_opts_in() {
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |_| {});
    round(&mut journal, &host, 0);
    fake.append(&[entry(2, "3", "app.service", r#","MESSAGE":"something broke""#)]);
    round(&mut journal, &host, 10);
    assert_eq!(journal.take_events(), Vec::<HostEvent>::new());
    let call = fake.calls().remove(1);
    assert!(call.split_whitespace().all(|part| !part.ends_with(",MESSAGE")), "{call}");
}

#[test]
fn captured_messages_are_redacted_bounded_cleaned_and_limited_in_number() {
    let key = format!("{}{}", "AK", "IAIOSFODNN7EXAMPLE");
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| {
        settings.capture_messages = true;
        settings.max_messages_per_round = 3;
        settings.message_bytes = 40;
        settings.capture_max_priority = 3;
    });
    round(&mut journal, &host, 0);
    let long = "w".repeat(500);
    fake.append(&[
        entry(2, "3", "app.service", &format!(r#","MESSAGE":"deploy key {key} failed""#)),
        entry(3, "6", "app.service", r#","MESSAGE":"info is not captured""#),
        entry(4, "2", "app.service", &format!(r#","MESSAGE":"{long}""#)),
        entry(5, "3", "bad unit", r#","MESSAGE":"tab\there and bell\u0007 end""#),
        entry(6, "0", "app.service", r#","MESSAGE":"over the number limit""#),
        entry(7, "3", "app.service", r#","MESSAGE":"also over the limit""#),
    ]);
    round(&mut journal, &host, 10);
    let events = journal.take_events();
    assert_eq!(events.len(), 3);
    assert_eq!(journal.take_events(), Vec::<HostEvent>::new());
    let texts: Vec<String> = events
        .iter()
        .map(|event| match event {
            HostEvent::Journal(event) => event.message.clone(),
            HostEvent::Kernel(_) => String::new(),
        })
        .collect();
    assert!(texts.iter().all(|text| !text.contains(&key)), "{texts:?}");
    assert!(texts.iter().all(|text| text.len() <= 40), "{texts:?}");
    assert!(texts.iter().all(|text| !text.contains('\u{7}') && !text.contains('\t')));
    assert!(texts[1].chars().all(|character| character == 'w'));
    let HostEvent::Journal(first) = &events[0] else { unreachable!() };
    assert!(first.redactions >= 1);
    assert_eq!(first.priority_name(), "err");
    assert_eq!(first.unit.as_deref(), Some("app.service"));
    let HostEvent::Journal(third) = &events[2] else { unreachable!() };
    assert_eq!(third.unit, None);
    assert_eq!(events[0].source(), "journal");
    assert_eq!(events[0].kind(), "journal_entry");
}

#[test]
fn nothing_beyond_the_redaction_window_of_a_long_message_is_kept() {
    let key = format!("{}{}", "AK", "IAIOSFODNN7EXAMPLE");
    let fake = Fake::journal(&[plain(1)]);
    let host = FakeHost::new();
    let mut journal = collector(&fake, |settings| {
        settings.capture_messages = true;
        settings.message_bytes = 4_096;
    });
    round(&mut journal, &host, 0);
    let message = format!("{}{key}", "p".repeat(5_000));
    fake.append(&[entry(2, "3", "app.service", &format!(r#","MESSAGE":"{message}""#))]);
    round(&mut journal, &host, 10);
    let events = journal.take_events();
    assert_eq!(events.len(), 1);
    let HostEvent::Journal(event) = &events[0] else { unreachable!() };
    assert!(event.message.len() <= 4_096);
    assert!(!event.message.contains("IAIOSFODNN7EXAMPLE"));
}

#[test]
fn the_default_settings_build_the_collector_through_the_set() {
    let settings = crate::CollectorsSettings {
        optional: [crate::OptionalKind::Journal].into_iter().collect(),
        ..crate::CollectorsSettings::default()
    };
    let set = settings.build();
    assert!(set.status().iter().any(|status| status.name == "journal"));
}
