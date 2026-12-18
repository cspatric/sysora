#![allow(clippy::unwrap_used)]

mod common;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::{
    Fixture, build, build_with, copy_of, event, read_segments, segment_numbers, segment_path,
    small_config, write_segments,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use sysora_audit::{
    Actor, AuditConfig, AuditError, BreakKind, Digest, Event, Excerpt, Filter, Key,
    MAX_ENTRY_BYTES, SyncMode, VerifyOptions, Warning, Writer, read_entries, verify,
};
use sysora_telemetry::Timestamp;

fn at(index: u64) -> Timestamp {
    Timestamp::from_unix_millis(10_000 + index)
}

fn actor() -> Actor {
    Actor::agent("agent-1")
}

fn open(dir: &Path) -> Writer {
    Writer::open(dir, &small_config()).unwrap()
}

fn verified(dir: &Path, key: &Key) -> sysora_audit::Report {
    let report = verify(dir, key, &VerifyOptions::default()).unwrap();
    assert!(report.is_verified(), "{report:?}");
    report
}

fn state_key_hex(dir: &Path) -> String {
    let text = fs::read_to_string(dir.join("chain.state")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    value["key"].as_str().unwrap().to_owned()
}

#[test]
fn initialization_creates_private_files_and_a_key_that_verifies() {
    let fixture = build(3);
    let mode =
        |name: &str| fs::metadata(fixture.dir.join(name)).unwrap().permissions().mode() & 0o777;
    assert_eq!(fs::metadata(&fixture.dir).unwrap().permissions().mode() & 0o777, 0o750);
    assert_eq!(mode("chain.state"), 0o600);
    assert_eq!(mode("chain.lock"), 0o600);
    assert_eq!(mode("segment-000001.jsonl"), 0o640);
    assert_eq!(mode("head.json"), 0o640);
    let report = verified(&fixture.dir, &fixture.key);
    assert_eq!(report.entries, 4);
}

#[test]
fn the_verification_key_is_never_stored_on_the_host() {
    let fixture = build(30);
    let root = fixture.key.to_hex();
    for entry in fs::read_dir(&fixture.dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(root.as_str()), "{} holds the verification key", path.display());
    }
    assert_ne!(state_key_hex(&fixture.dir), root.as_str());
}

#[test]
fn the_key_kept_on_the_host_cannot_verify_the_log() {
    let fixture = build(10);
    let host_key = Key::from_hex(&state_key_hex(&fixture.dir)).unwrap();
    let report = verify(&fixture.dir, &host_key, &VerifyOptions::default()).unwrap();
    assert_eq!(report.first_break().unwrap().kind, BreakKind::TagMismatch);
}

fn tag_of(key: &Key, chain: &str, entry: &str) -> Digest {
    let mut mac = Hmac::<Sha256>::new_from_slice(
        key.to_hex()
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<u8>>()
            .as_slice(),
    )
    .unwrap();
    mac.update(&[1]);
    mac.update(&u32::try_from(chain.len()).unwrap().to_be_bytes());
    mac.update(chain.as_bytes());
    mac.update(entry.as_bytes());
    let bytes: [u8; 32] = mac.finalize().into_bytes().into();
    Digest::from_bytes(bytes)
}

#[test]
fn the_documented_tag_construction_is_what_the_writer_does() {
    let fixture = build(5);
    let segments = read_segments(&fixture.dir);
    let line = String::from_utf8(segments[0].1[2].clone()).unwrap();
    let value: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
    let mac = value["mac"].as_str().unwrap().to_owned();
    let entry_start = "{\"entry\":".len();
    let entry_end = line.rfind(",\"mac\":").unwrap();
    let entry = &line[entry_start..entry_end];
    let chain = value["entry"]["chain"].as_str().unwrap().to_owned();
    let key_two = fixture.key.advance(2).unwrap();
    assert_eq!(tag_of(&key_two, &chain, entry).to_hex(), mac);
    assert_ne!(tag_of(&fixture.key, &chain, entry).to_hex(), mac);
}

#[test]
fn an_attacker_with_the_host_key_can_forge_only_what_comes_after_it() {
    let fixture = build(12);
    let chain = fixture.receipts[0].chain.clone();
    let host = Key::from_hex(&state_key_hex(&fixture.dir)).unwrap();
    let segments = read_segments(&fixture.dir);
    let last_segment = segments.last().unwrap();
    let last_line = String::from_utf8(last_segment.1.last().unwrap().clone()).unwrap();
    let entry_end = last_line.rfind(",\"mac\":").unwrap();
    let entry = &last_line[9..entry_end];

    let altered = entry.replace("observed", "OBSERVED");
    assert_ne!(altered, entry);
    let forged_tag = tag_of(&host, &chain, &altered);
    let forged = format!("{{\"entry\":{altered},\"mac\":\"{forged_tag}\"}}\n");
    let (_base, dir) = copy_of(&fixture);
    let mut all = read_segments(&dir);
    *all.last_mut().unwrap().1.last_mut().unwrap() = forged.into_bytes();
    write_segments(&dir, &all);
    let report = verify(&dir, &fixture.key, &VerifyOptions::default()).unwrap();
    let found = report.first_break().unwrap();
    assert_eq!(
        found.kind,
        BreakKind::TagMismatch,
        "an earlier entry cannot be re-signed with the host key: {found}"
    );

    let next_entry = {
        let draft = format!(
            "{{\"schema\":1,\"chain\":\"{chain}\",\"segment\":{},\"seq\":{},\"at\":99,\"prev\":\"{}\",\"actor\":{{\"kind\":\"agent\",\"id\":\"intruder\"}},\"event\":{{\"kind\":\"chain_started\",\"created_by\":\"intruder\"}}}}",
            last_segment.0,
            fixture.receipts.last().unwrap().seq + 1,
            fixture.receipts.last().unwrap().tag,
        );
        let tag = tag_of(&host, &chain, &draft);
        format!("{{\"entry\":{draft},\"mac\":\"{tag}\"}}\n")
    };
    let (_base, later) = copy_of(&fixture);
    let mut file =
        OpenOptions::new().append(true).open(segment_path(&later, last_segment.0)).unwrap();
    file.write_all(next_entry.as_bytes()).unwrap();
    let options = VerifyOptions { check_head_file: false, ..VerifyOptions::default() };
    let report = verify(&later, &fixture.key, &options).unwrap();
    assert!(
        report.is_verified(),
        "entries after the compromise point can be forged, which is the documented limit: {report:?}"
    );
}

#[test]
fn a_second_initialization_never_replaces_a_chain() {
    let fixture = build(2);
    let error = Writer::initialize(&fixture.dir, &small_config(), at(0), &Actor::system("again"))
        .unwrap_err();
    assert!(matches!(error, AuditError::AlreadyInitialized(_)));
    verified(&fixture.dir, &fixture.key);
}

#[test]
fn two_chains_never_share_an_identifier_or_a_key() {
    let first = build(1);
    let second = build(1);
    assert_ne!(first.receipts[0].chain, second.receipts[0].chain);
    assert_ne!(first.key, second.key);
}

#[test]
fn a_reopened_chain_continues_the_sequence_and_the_links() {
    let fixture = build(7);
    let mut writer = open(&fixture.dir);
    assert!(writer.recovery().is_none());
    assert_eq!(writer.next_seq(), 8);
    let receipt = writer.append(at(1), &actor(), &event(100)).unwrap();
    assert_eq!(receipt.seq, 8);
    assert_eq!(receipt.reference(), format!("audit:{}:8", receipt.chain));
    drop(writer);
    let report = verified(&fixture.dir, &fixture.key);
    assert_eq!(report.last_seq, Some(8));
    assert_eq!(report.warnings, Vec::<Warning>::new());
}

#[test]
fn only_one_writer_may_hold_a_chain() {
    let fixture = build(2);
    let first = open(&fixture.dir);
    let error = Writer::open(&fixture.dir, &small_config()).unwrap_err();
    assert!(matches!(error, AuditError::Locked(_)), "{error}");
    drop(first);
    assert!(Writer::open(&fixture.dir, &small_config()).is_ok());
}

#[test]
fn segments_rotate_at_the_soft_limit_and_stay_close_to_it() {
    let fixture = build(60);
    let numbers = segment_numbers(&fixture.dir);
    assert!(numbers.len() >= 4);
    assert_eq!(numbers, (1..=u32::try_from(numbers.len()).unwrap()).collect::<Vec<_>>());
    for number in &numbers[..numbers.len() - 1] {
        let size = fs::metadata(segment_path(&fixture.dir, *number)).unwrap().len();
        assert!(size >= 4096, "segment {number} rotated early at {size}");
        assert!(size < 4096 + 2048, "segment {number} grew to {size}");
    }
    let segments = read_segments(&fixture.dir);
    for (number, lines) in &segments {
        for line in lines {
            let text = std::str::from_utf8(line).unwrap();
            assert!(text.contains(&format!("\"segment\":{number},")), "{text}");
        }
    }
}

#[test]
fn retention_keeps_the_newest_segments_and_the_chain_still_verifies() {
    let config = AuditConfig { retain_segments: Some(3), ..small_config() };
    let fixture = build_with(80, &config);
    let numbers = segment_numbers(&fixture.dir);
    assert_eq!(numbers.len(), 3);
    assert!(numbers[0] > 1);
    let report = verified(&fixture.dir, &fixture.key);
    assert!(report.pruned_before.is_some());
    assert!(report.warnings.iter().any(|warning| matches!(warning, Warning::Pruned { .. })));
    assert_eq!(report.last_seq, Some(80));
    let mut writer = Writer::open(&fixture.dir, &config).unwrap();
    writer.append(at(5), &actor(), &event(5)).unwrap();
    assert!(writer.retention_failure().is_none());
    drop(writer);
    verified(&fixture.dir, &fixture.key);
}

#[test]
fn keeping_every_segment_is_an_explicit_choice() {
    let config = AuditConfig { retain_segments: None, ..small_config() };
    let fixture = build_with(80, &config);
    assert_eq!(segment_numbers(&fixture.dir)[0], 1);
    assert!(
        !verified(&fixture.dir, &fixture.key)
            .warnings
            .iter()
            .any(|warning| matches!(warning, Warning::Pruned { .. }))
    );
}

#[test]
fn a_configuration_outside_the_bounds_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for config in [
        AuditConfig { segment_bytes: 10, ..small_config() },
        AuditConfig { segment_bytes: u64::MAX, ..small_config() },
        AuditConfig { retain_segments: Some(1), ..small_config() },
    ] {
        let error =
            Writer::initialize(&dir.path().join("audit"), &config, at(0), &actor()).unwrap_err();
        assert!(matches!(error, AuditError::Config(_)), "{error}");
    }
}

#[test]
fn a_directory_that_others_can_write_is_refused() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("audit");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
    let error = Writer::initialize(&dir, &small_config(), at(0), &actor()).unwrap_err();
    assert!(matches!(error, AuditError::UnsafeDirectory { mode: 0o777, .. }), "{error}");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o770)).unwrap();
    let error = Writer::initialize(&dir, &small_config(), at(0), &actor()).unwrap_err();
    assert!(matches!(error, AuditError::UnsafeDirectory { .. }));
}

#[test]
fn opening_where_nothing_was_initialized_says_so() {
    let base = tempfile::tempdir().unwrap();
    let missing = Writer::open(&base.path().join("nothing"), &small_config()).unwrap_err();
    assert!(matches!(missing, AuditError::NotInitialized(_)));
    let empty = base.path().join("empty");
    fs::create_dir(&empty).unwrap();
    fs::set_permissions(&empty, fs::Permissions::from_mode(0o750)).unwrap();
    let error = Writer::open(&empty, &small_config()).unwrap_err();
    assert!(matches!(error, AuditError::NotInitialized(_)), "{error}");
}

#[test]
fn an_entry_over_the_limit_is_refused_without_writing_or_stopping_the_writer() {
    let fixture = build(2);
    let mut writer = open(&fixture.dir);
    let before = fs::read(segment_path(&fixture.dir, 1)).unwrap();
    let huge = Event::ChainStarted { created_by: "x".repeat(MAX_ENTRY_BYTES) };
    let error = writer.append(at(1), &actor(), &huge).unwrap_err();
    assert!(matches!(error, AuditError::EntryTooLarge { .. }));
    assert_eq!(fs::read(segment_path(&fixture.dir, 1)).unwrap(), before);
    assert!(!writer.is_poisoned());
    writer.append(at(2), &actor(), &event(1)).unwrap();
}

#[test]
fn a_torn_tail_is_discarded_on_open_and_the_repair_is_recorded() {
    let fixture = build(9);
    let last = *segment_numbers(&fixture.dir).last().unwrap();
    let path = segment_path(&fixture.dir, last);
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"{\"entry\":{\"schema\":1,\"chain\"").unwrap();
    drop(file);
    let before = verify(&fixture.dir, &fixture.key, &VerifyOptions::default()).unwrap();
    assert!(before.warnings.iter().any(|warning| matches!(warning, Warning::TornTail { .. })));

    let mut writer = open(&fixture.dir);
    let recovery = writer.recovery().unwrap();
    assert_eq!(recovery.discarded_bytes, 28);
    assert_eq!(recovery.replayed_entries, 0);
    let receipt = writer.append(at(1), &actor(), &event(50)).unwrap();
    assert_eq!(receipt.seq, 11);
    assert!(writer.recovery().is_none());
    drop(writer);

    let report = verified(&fixture.dir, &fixture.key);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let shown = read_entries(
        &fixture.dir,
        &Filter { kind: Some("chain_recovered".to_owned()), last: 10, ..Filter::default() },
    )
    .unwrap();
    assert_eq!(shown.entries.len(), 1);
    assert_eq!(shown.entries[0].seq, 10);
    assert_eq!(shown.entries[0].event["discarded_bytes"], 28);
}

fn would_rotate(fixture: &Fixture) -> bool {
    let last = *segment_numbers(&fixture.dir).last().unwrap();
    fs::metadata(segment_path(&fixture.dir, last)).unwrap().len() >= 4096
}

fn crash_at_every_byte(fixture: &Fixture) {
    let first_new_seq = fixture.receipts.last().unwrap().seq + 1;
    let (_base_before, before) = copy_of(fixture);
    let (_base_after, after) = copy_of(fixture);
    {
        let mut writer = open(&after);
        writer.append(at(1), &actor(), &event(900)).unwrap();
    }
    let before_numbers = segment_numbers(&before);
    let after_numbers = segment_numbers(&after);
    let target = *after_numbers.last().unwrap();
    let rotated = after_numbers.len() > before_numbers.len();
    assert_eq!(rotated, would_rotate(fixture));
    let full = fs::read(segment_path(&after, target)).unwrap();
    let appended: Vec<u8> = if rotated {
        full
    } else {
        let already = fs::metadata(segment_path(&before, target)).unwrap().len();
        full[usize::try_from(already).unwrap()..].to_vec()
    };
    assert!(appended.len() > 300);
    for cut in 0..=appended.len() {
        let (_base, crashed) = copy_of(fixture);
        let path = segment_path(&crashed, target);
        let mut file = OpenOptions::new().create(true).append(true).open(&path).unwrap();
        file.write_all(&appended[..cut]).unwrap();
        drop(file);
        let opened = Writer::open(&crashed, &small_config());
        assert!(opened.is_ok(), "cut {cut} of {}: {:?}", appended.len(), opened.as_ref().err());
        let mut writer = opened.unwrap();
        let recovery = writer.recovery();
        let (expected_recovery, expected_seq) = if cut == appended.len() {
            (Some((0, 1)), first_new_seq + 2)
        } else if cut == 0 {
            (None, first_new_seq)
        } else {
            (Some((u64::try_from(cut).unwrap(), 0)), first_new_seq + 1)
        };
        assert_eq!(
            recovery.map(|found| (found.discarded_bytes, found.replayed_entries)),
            expected_recovery,
            "cut {cut} of {}",
            appended.len()
        );
        let receipt = writer.append(at(2), &actor(), &event(901)).unwrap();
        assert_eq!(receipt.seq, expected_seq, "cut {cut}");
        drop(writer);
        let report = verify(&crashed, &fixture.key, &VerifyOptions::default()).unwrap();
        assert!(report.is_verified(), "cut {cut}: {report:?}");
        assert_eq!(report.last_seq, Some(receipt.seq));
        assert!(report.warnings.is_empty(), "cut {cut}: {:?}", report.warnings);
    }
}

#[test]
fn a_crash_at_every_byte_of_an_append_leaves_a_chain_that_reopens_and_verifies() {
    let mut seen = (false, false);
    for appended in 8..40 {
        let fixture = build(appended);
        let rotates = would_rotate(&fixture);
        let first_of_its_kind = if rotates { !seen.0 } else { !seen.1 };
        if !first_of_its_kind {
            continue;
        }
        crash_at_every_byte(&fixture);
        if rotates {
            seen.0 = true;
        } else {
            seen.1 = true;
        }
        if seen.0 && seen.1 {
            break;
        }
    }
    assert!(seen.0 && seen.1, "both the rotating and the plain append must be covered");
}

#[test]
fn a_state_one_entry_behind_the_log_is_advanced_after_checking_the_entry() {
    let fixture = build(10);
    let state = fs::read(fixture.dir.join("chain.state")).unwrap();
    {
        let mut writer = open(&fixture.dir);
        writer.append(at(1), &actor(), &event(77)).unwrap();
    }
    fs::write(fixture.dir.join("chain.state"), &state).unwrap();
    fs::set_permissions(fixture.dir.join("chain.state"), fs::Permissions::from_mode(0o600))
        .unwrap();
    let mut writer = open(&fixture.dir);
    assert_eq!(writer.recovery().unwrap().replayed_entries, 1);
    assert_eq!(writer.next_seq(), 12);
    writer.append(at(2), &actor(), &event(78)).unwrap();
    drop(writer);
    let report = verified(&fixture.dir, &fixture.key);
    assert_eq!(report.last_seq, Some(13));
}

#[test]
fn a_last_entry_that_the_state_key_does_not_vouch_for_is_never_adopted() {
    let fixture = build(6);
    let state = fs::read(fixture.dir.join("chain.state")).unwrap();
    {
        let mut writer = open(&fixture.dir);
        writer.append(at(1), &actor(), &event(60)).unwrap();
    }
    let restore = |dir: &Path| {
        fs::write(dir.join("chain.state"), &state).unwrap();
        fs::set_permissions(dir.join("chain.state"), fs::Permissions::from_mode(0o600)).unwrap();
    };
    let (_base, edited) = copy_of(&fixture);
    restore(&edited);
    let mut all = read_segments(&edited);
    let line = all.last_mut().unwrap().1.last_mut().unwrap();
    let index = line.windows(8).position(|window| window == b"pressure").unwrap();
    line[index] = b'P';
    write_segments(&edited, &all);
    let error = Writer::open(&edited, &small_config()).unwrap_err();
    assert!(matches!(error, AuditError::Inconsistent { .. }), "{error}");

    let (_base2, appended) = copy_of(&fixture);
    let mut all = read_segments(&appended);
    let last = all.last_mut().unwrap();
    last.1.pop();
    write_segments(&appended, &all);
    let report = verify(
        &appended,
        &fixture.key,
        &VerifyOptions { check_head_file: false, ..VerifyOptions::default() },
    )
    .unwrap();
    let chain = report.chain.clone().unwrap();
    let previous = report.head.clone().unwrap();
    let intruder = Key::generate().unwrap();
    let segment = all.last().unwrap().0;
    let forged_entry = format!(
        "{{\"schema\":1,\"chain\":\"{chain}\",\"segment\":{segment},\"seq\":{},\"at\":1,\"prev\":\"{}\",\"actor\":{{\"kind\":\"agent\",\"id\":\"x\"}},\"event\":{{\"kind\":\"chain_started\",\"created_by\":\"x\"}}}}",
        previous.seq + 1,
        previous.tag,
    );
    let forged = format!(
        "{{\"entry\":{forged_entry},\"mac\":\"{}\"}}\n",
        tag_of(&intruder, &chain, &forged_entry)
    );
    let mut file = OpenOptions::new().append(true).open(segment_path(&appended, segment)).unwrap();
    file.write_all(forged.as_bytes()).unwrap();
    drop(file);
    fs::write(appended.join("chain.state"), &state).unwrap();
    fs::set_permissions(appended.join("chain.state"), fs::Permissions::from_mode(0o600)).unwrap();
    let error = Writer::open(&appended, &small_config()).unwrap_err();
    assert!(matches!(error, AuditError::Inconsistent { .. }), "{error}");
}

#[test]
fn an_entry_appended_to_an_intact_chain_without_the_key_stops_the_writer() {
    let fixture = build(6);
    let report = verify(&fixture.dir, &fixture.key, &VerifyOptions::default()).unwrap();
    let chain = report.chain.clone().unwrap();
    let last = report.head.clone().unwrap();
    let intruder = Key::generate().unwrap();
    let segment = *segment_numbers(&fixture.dir).last().unwrap();
    for skip in [1_u64, 2] {
        let (_base, dir) = copy_of(&fixture);
        let entry = format!(
            "{{\"schema\":1,\"chain\":\"{chain}\",\"segment\":{segment},\"seq\":{},\"at\":1,\"prev\":\"{}\",\"actor\":{{\"kind\":\"agent\",\"id\":\"x\"}},\"event\":{{\"kind\":\"chain_started\",\"created_by\":\"x\"}}}}",
            last.seq + skip,
            last.tag,
        );
        let line =
            format!("{{\"entry\":{entry},\"mac\":\"{}\"}}\n", tag_of(&intruder, &chain, &entry));
        let mut file = OpenOptions::new().append(true).open(segment_path(&dir, segment)).unwrap();
        file.write_all(line.as_bytes()).unwrap();
        drop(file);
        let error = Writer::open(&dir, &small_config()).unwrap_err();
        assert!(matches!(error, AuditError::Inconsistent { .. }), "skip {skip}: {error}");
        let report = verify(&dir, &fixture.key, &VerifyOptions::default()).unwrap();
        assert!(report.first_break().is_some(), "skip {skip}: {report:?}");
    }
}

#[test]
fn a_state_several_entries_behind_is_replayed_and_a_tampered_entry_in_the_gap_is_refused() {
    let fixture = build(10);
    let state = fs::read(fixture.dir.join("chain.state")).unwrap();
    {
        let mut writer = open(&fixture.dir);
        for index in 0..5 {
            writer
                .append(at(index), &actor(), &event(200 + usize::try_from(index).unwrap()))
                .unwrap();
        }
    }
    let restore = |dir: &Path| {
        fs::write(dir.join("chain.state"), &state).unwrap();
        fs::set_permissions(dir.join("chain.state"), fs::Permissions::from_mode(0o600)).unwrap();
    };
    let (_base, tampered) = copy_of(&fixture);
    let (_base2, plain) = copy_of(&fixture);
    restore(&plain);
    let mut writer = open(&plain);
    assert_eq!(writer.recovery().unwrap().replayed_entries, 5);
    assert_eq!(writer.next_seq(), 16);
    writer.append(at(9), &actor(), &event(9)).unwrap();
    drop(writer);
    verified(&plain, &fixture.key);

    restore(&tampered);
    let mut all = read_segments(&tampered);
    let target = all.last_mut().unwrap();
    let line = target.1.get_mut(1).unwrap_or_else(|| panic!("a segment with at least two lines"));
    let index = line.iter().position(|byte| *byte == b'o').unwrap();
    line[index] = b'0';
    write_segments(&tampered, &all);
    let error = Writer::open(&tampered, &small_config()).unwrap_err();
    assert!(matches!(error, AuditError::Inconsistent { .. }), "{error}");
}

#[test]
fn a_log_shorter_than_the_state_is_refused_because_it_was_cut() {
    let fixture = build(20);
    let (_base, dir) = copy_of(&fixture);
    let mut all = read_segments(&dir);
    let last = all.last_mut().unwrap();
    last.1.truncate(last.1.len().saturating_sub(2).max(1));
    write_segments(&dir, &all);
    let error = Writer::open(&dir, &small_config()).unwrap_err();
    assert!(matches!(error, AuditError::Inconsistent { .. }), "{error}");
    assert!(error.to_string().contains("missing") || error.to_string().contains("entries"));
}

#[test]
fn a_missing_or_foreign_state_is_refused() {
    let fixture = build(6);
    let other = build(6);
    let (_base, missing) = copy_of(&fixture);
    fs::remove_file(missing.join("chain.state")).unwrap();
    assert!(matches!(
        Writer::open(&missing, &small_config()).unwrap_err(),
        AuditError::Inconsistent { .. }
    ));
    let (_base2, foreign) = copy_of(&fixture);
    fs::copy(other.dir.join("chain.state"), foreign.join("chain.state")).unwrap();
    assert!(matches!(
        Writer::open(&foreign, &small_config()).unwrap_err(),
        AuditError::Inconsistent { .. }
    ));
}

#[test]
fn a_state_file_readable_by_others_stops_the_writer() {
    let fixture = build(3);
    fs::set_permissions(fixture.dir.join("chain.state"), fs::Permissions::from_mode(0o644))
        .unwrap();
    let error = Writer::open(&fixture.dir, &small_config()).unwrap_err();
    assert!(matches!(error, AuditError::State { .. }), "{error}");
}

#[test]
fn an_empty_segment_left_by_a_crash_during_rotation_is_used() {
    let fixture = build(30);
    let last = *segment_numbers(&fixture.dir).last().unwrap();
    let next = fixture.dir.join(format!("segment-{:06}.jsonl", last + 1));
    fs::write(&next, "").unwrap();
    fs::set_permissions(&next, fs::Permissions::from_mode(0o640)).unwrap();
    let report = verify(&fixture.dir, &fixture.key, &VerifyOptions::default()).unwrap();
    assert!(report.is_verified());
    assert!(
        report.warnings.iter().any(|warning| matches!(warning, Warning::EmptyLastSegment { .. }))
    );
    let mut writer = open(&fixture.dir);
    let receipt = writer.append(at(1), &actor(), &event(3)).unwrap();
    assert_eq!(receipt.segment, last + 1);
    drop(writer);
    let report = verified(&fixture.dir, &fixture.key);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_failed_write_stops_the_writer_and_a_reopen_recovers_the_entry_that_was_written() {
    let fixture = build(5);
    let moved = fixture.base.path().join("moved");
    let mut writer = open(&fixture.dir);
    fs::rename(&fixture.dir, &moved).unwrap();
    let error = writer.append(at(1), &actor(), &event(1)).unwrap_err();
    assert!(matches!(error, AuditError::Write { .. }), "{error}");
    assert!(writer.is_poisoned());
    assert!(matches!(writer.append(at(2), &actor(), &event(2)).unwrap_err(), AuditError::Poisoned));
    drop(writer);
    fs::rename(&moved, &fixture.dir).unwrap();
    let mut writer = open(&fixture.dir);
    assert_eq!(writer.recovery().unwrap().replayed_entries, 1);
    writer.append(at(3), &actor(), &event(3)).unwrap();
    drop(writer);
    let report = verified(&fixture.dir, &fixture.key);
    assert_eq!(report.last_seq, Some(8));
}

#[test]
fn secrets_in_untrusted_text_never_reach_the_files() {
    let fixture = build(0);
    let mut writer = open(&fixture.dir);
    let planted = "password=hunter2hunter2 token ghp_abcdefghijklmnopqrstuvwxyz0123456789 Authorization: Bearer abcDEF123456";
    let event = Event::ToolExecuted {
        session: "s".to_owned(),
        call: "c".to_owned(),
        tool: "t".to_owned(),
        outcome: sysora_audit::ToolOutcome::Failed,
        result: None,
        evidence: Vec::new(),
        duration_ms: 1,
        excerpt: Some(Excerpt::of(planted, 256)),
    };
    writer.append(at(1), &actor(), &event).unwrap();
    drop(writer);
    for entry in fs::read_dir(&fixture.dir).unwrap() {
        let text = String::from_utf8_lossy(&fs::read(entry.unwrap().path()).unwrap()).into_owned();
        for secret in ["hunter2hunter2", "ghp_abcdefghijklmnopqrstuvwxyz", "abcDEF123456"] {
            assert!(!text.contains(secret), "{secret}");
        }
    }
}

#[test]
fn appends_from_several_threads_through_one_writer_form_one_chain() {
    let fixture: Fixture = build(0);
    let writer = std::sync::Mutex::new(open(&fixture.dir));
    std::thread::scope(|scope| {
        for worker in 0..4_usize {
            let writer = &writer;
            scope.spawn(move || {
                for index in 0..25_usize {
                    let mut guard = writer.lock().unwrap();
                    guard
                        .append(at(0), &Actor::agent("worker"), &event(worker * 100 + index))
                        .unwrap();
                }
            });
        }
    });
    drop(writer);
    let report = verified(&fixture.dir, &fixture.key);
    assert_eq!(report.entries, 101);
}

#[test]
fn the_default_configuration_syncs_and_keeps_sixty_four_segments() {
    let config = AuditConfig::default();
    assert_eq!(config.sync, SyncMode::Always);
    assert_eq!(config.retain_segments, Some(64));
    assert_eq!(config.segment_bytes, 4 * 1024 * 1024);
}
