#![allow(clippy::unwrap_used)]

mod common;

use std::fs;

use common::{
    Fixture, Rng, Segments, build, copy_of, read_segments, seeds, segment_path, write_segments,
};
use sysora_audit::{BreakKind, HeadPoint, Key, Outcome, Report, VerifyOptions, Warning, verify};

fn check(dir: &std::path::Path, key: &Key) -> Report {
    verify(dir, key, &VerifyOptions::default()).unwrap()
}

fn position(report: &Report) -> (Option<u32>, Option<u64>) {
    assert!(report.first_break().is_some(), "expected a break: {report:?}");
    let found = report.first_break().unwrap();
    (found.segment, found.line)
}

fn mutate_line(
    segments: &mut Segments,
    segment_index: usize,
    line_index: usize,
    offset: usize,
    with: u8,
) {
    let line = &mut segments[segment_index].1[line_index];
    assert_ne!(line[offset], with);
    line[offset] = with;
}

fn broken_copy(
    fixture: &Fixture,
    change: impl FnOnce(&mut Segments),
) -> (tempfile::TempDir, std::path::PathBuf) {
    let (base, dir) = copy_of(fixture);
    let mut segments = read_segments(&dir);
    change(&mut segments);
    write_segments(&dir, &segments);
    (base, dir)
}

#[test]
fn the_untouched_log_verifies_across_segments() {
    let fixture = build(60);
    let report = check(&fixture.dir, &fixture.key);
    assert!(report.is_verified(), "{report:?}");
    assert_eq!(report.entries, 61);
    assert_eq!(report.first_seq, Some(0));
    assert_eq!(report.last_seq, Some(60));
    assert!(report.segments >= 4, "the fixture must span several segments");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.chain.as_deref(), Some(fixture.receipts[0].chain.as_str()));
}

#[test]
fn a_byte_changed_in_any_record_is_found_at_that_record() {
    let fixture = build(40);
    let segments = read_segments(&fixture.dir);
    let mut tested = 0;
    for (segment_index, (number, lines)) in segments.iter().enumerate() {
        for (line_index, line) in lines.iter().enumerate() {
            let last = line.len() - 1;
            for offset in [
                0,
                1,
                9,
                12,
                line.len() / 4,
                line.len() / 2,
                line.len() * 3 / 4,
                last - 70,
                last - 5,
                last - 1,
                last,
            ] {
                let (_base, dir) = broken_copy(&fixture, |all| {
                    let replacement =
                        if all[segment_index].1[line_index][offset] == b'x' { b'y' } else { b'x' };
                    mutate_line(all, segment_index, line_index, offset, replacement);
                });
                let report = check(&dir, &fixture.key);
                let ends_the_log =
                    segment_index + 1 == segments.len() && line_index + 1 == lines.len();
                if ends_the_log && offset == last {
                    assert_eq!(
                        report.first_break().unwrap().kind,
                        BreakKind::HeadMismatch,
                        "{report:?}"
                    );
                    assert!(
                        report
                            .warnings
                            .iter()
                            .any(|warning| matches!(warning, Warning::TornTail { .. }))
                    );
                    tested += 1;
                    continue;
                }
                assert_eq!(
                    position(&report),
                    (Some(*number), Some(u64::try_from(line_index).unwrap() + 1)),
                    "segment {number} line {line_index} offset {offset}: {report:?}"
                );
                tested += 1;
            }
        }
    }
    assert!(tested > 400, "{tested}");
}

#[test]
fn every_edit_of_the_event_text_is_a_tag_mismatch_not_a_parse_error() {
    let fixture = build(10);
    let segments = read_segments(&fixture.dir);
    for (segment_index, (number, lines)) in segments.iter().enumerate() {
        for (line_index, line) in lines.iter().enumerate().skip(1) {
            let text = String::from_utf8(line.clone()).unwrap();
            let at = text.find("pressure").unwrap();
            let (_base, dir) = broken_copy(&fixture, |all| {
                mutate_line(all, segment_index, line_index, at, b'P');
            });
            let report = check(&dir, &fixture.key);
            let found = report.first_break().unwrap();
            assert_eq!(found.kind, BreakKind::TagMismatch, "{found}");
            assert_eq!(found.segment, Some(*number));
        }
    }
}

#[test]
fn a_removed_record_is_a_gap_at_the_record_that_followed_it() {
    let fixture = build(40);
    let segments = read_segments(&fixture.dir);
    for (segment_index, (number, lines)) in segments.iter().enumerate() {
        for line_index in 0..lines.len() {
            if segment_index == 0 && line_index == 0 {
                continue;
            }
            let is_last_of_log =
                segment_index + 1 == segments.len() && line_index + 1 == lines.len();
            let (_base, dir) = broken_copy(&fixture, |all| {
                all[segment_index].1.remove(line_index);
            });
            let report = check(&dir, &fixture.key);
            let found =
                report.first_break().unwrap_or_else(|| panic!("{number}/{line_index}: {report:?}"));
            if is_last_of_log {
                assert_eq!(found.kind, BreakKind::HeadMismatch, "{found}");
                continue;
            }
            let (expect_segment, expect_line) = if line_index == lines.len() - 1 {
                (segments[segment_index + 1].0, 1)
            } else {
                (*number, u64::try_from(line_index).unwrap() + 1)
            };
            assert_eq!(found.kind, BreakKind::SequenceGap, "{found}");
            assert_eq!(
                (found.segment, found.line),
                (Some(expect_segment), Some(expect_line)),
                "{found}"
            );
        }
    }
}

#[test]
fn removing_the_oldest_records_looks_like_pruning_unless_genesis_is_required() {
    let fixture = build(40);
    let (_base, dir) = broken_copy(&fixture, |all| {
        all[0].1.remove(0);
    });
    let report = check(&dir, &fixture.key);
    assert!(report.is_verified(), "{report:?}");
    assert_eq!(report.pruned_before, Some(1));
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| matches!(warning, Warning::Pruned { first_seq: 1, .. }))
    );
    let strict = verify(
        &dir,
        &fixture.key,
        &VerifyOptions { require_genesis: true, ..VerifyOptions::default() },
    )
    .unwrap();
    let found = strict.first_break().unwrap();
    assert_eq!(found.kind, BreakKind::GenesisMissing);
    assert_eq!((found.segment, found.line), (Some(1), Some(1)));
}

#[test]
fn an_inserted_record_is_found_where_it_was_inserted() {
    let fixture = build(40);
    let segments = read_segments(&fixture.dir);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..80 {
        let into_segment = rng.below(segments.len());
        let after_line = rng.below(segments[into_segment].1.len());
        let from_segment = rng.below(segments.len());
        let from_line = rng.below(segments[from_segment].1.len());
        let copy = segments[from_segment].1[from_line].clone();
        let displaced = segments[into_segment].1.get(after_line + 1);
        let shift = if displaced == Some(&copy) { 3 } else { 2 };
        let (_base, dir) = broken_copy(&fixture, |all| {
            all[into_segment].1.insert(after_line + 1, copy);
        });
        let report = check(&dir, &fixture.key);
        assert_eq!(
            position(&report),
            (Some(segments[into_segment].0), Some(u64::try_from(after_line).unwrap() + shift)),
            "{report:?}"
        );
    }
}

#[test]
fn a_repeated_record_is_a_regress_and_swapped_records_are_a_gap() {
    let fixture = build(40);
    let segments = read_segments(&fixture.dir);
    let (_base, dir) = broken_copy(&fixture, |all| {
        let copy = all[1].1[2].clone();
        all[1].1.insert(3, copy);
    });
    let report = check(&dir, &fixture.key);
    assert_eq!(report.first_break().unwrap().kind, BreakKind::SequenceRegress);
    for (segment_index, (number, lines)) in segments.iter().enumerate() {
        for line_index in 0..lines.len() - 1 {
            let (_base, dir) = broken_copy(&fixture, |all| {
                all[segment_index].1.swap(line_index, line_index + 1);
            });
            let report = check(&dir, &fixture.key);
            let found = report.first_break().unwrap();
            assert_eq!(found.segment, Some(*number));
            let first_pair = segment_index == 0 && line_index == 0;
            let expected_line = u64::try_from(line_index).unwrap() + if first_pair { 2 } else { 1 };
            assert_eq!(found.line, Some(expected_line), "{found}");
            let expected_kind =
                if first_pair { BreakKind::SequenceRegress } else { BreakKind::SequenceGap };
            assert_eq!(found.kind, expected_kind, "{found}");
        }
    }
}

#[test]
fn records_moved_between_segments_are_found() {
    let fixture = build(40);
    let (_base, dir) = broken_copy(&fixture, |all| {
        let moved = all[0].1.pop().unwrap();
        all[1].1.insert(0, moved);
    });
    let report = check(&dir, &fixture.key);
    assert!(report.first_break().is_some(), "{report:?}");
}

#[test]
fn swapped_segment_files_are_found_at_the_first_line() {
    let fixture = build(60);
    let (_base, dir) = copy_of(&fixture);
    let first = fs::read(segment_path(&dir, 2)).unwrap();
    let second = fs::read(segment_path(&dir, 3)).unwrap();
    fs::write(segment_path(&dir, 2), second).unwrap();
    fs::write(segment_path(&dir, 3), first).unwrap();
    let report = check(&dir, &fixture.key);
    let found = report.first_break().unwrap();
    assert_eq!(found.kind, BreakKind::SegmentMismatch, "{found}");
    assert_eq!((found.segment, found.line), (Some(2), Some(1)));
}

#[test]
fn a_segment_renamed_to_another_number_is_found() {
    let fixture = build(60);
    let (_base, dir) = copy_of(&fixture);
    let last = *common::segment_numbers(&dir).last().unwrap();
    fs::rename(segment_path(&dir, last), segment_path(&dir, last + 1)).unwrap();
    let report = check(&dir, &fixture.key);
    assert!(report.first_break().is_some(), "{report:?}");
}

#[test]
fn a_missing_middle_segment_is_reported_as_missing() {
    let fixture = build(60);
    let (_base, dir) = copy_of(&fixture);
    fs::remove_file(segment_path(&dir, 2)).unwrap();
    let report = check(&dir, &fixture.key);
    let found = report.first_break().unwrap();
    assert_eq!(found.kind, BreakKind::MissingSegment, "{found}");
    assert_eq!(found.segment, Some(2));
}

#[test]
fn a_removed_first_segment_looks_like_pruning_and_genesis_catches_it() {
    let fixture = build(60);
    let (_base, dir) = copy_of(&fixture);
    fs::remove_file(segment_path(&dir, 1)).unwrap();
    let report = check(&dir, &fixture.key);
    assert!(report.is_verified(), "{report:?}");
    assert!(report.pruned_before.is_some());
    let strict = verify(
        &dir,
        &fixture.key,
        &VerifyOptions { require_genesis: true, ..VerifyOptions::default() },
    )
    .unwrap();
    assert_eq!(strict.first_break().unwrap().kind, BreakKind::GenesisMissing);
}

#[test]
fn a_removed_last_segment_is_caught_by_the_head_file_and_by_an_anchor() {
    let fixture = build(60);
    let anchor = {
        let receipt = fixture.receipts.last().unwrap();
        HeadPoint { seq: receipt.seq, tag: receipt.tag }
    };
    let (_base, dir) = copy_of(&fixture);
    let last = *common::segment_numbers(&dir).last().unwrap();
    fs::remove_file(segment_path(&dir, last)).unwrap();
    let report = check(&dir, &fixture.key);
    let found = report.first_break().unwrap();
    assert_eq!(found.kind, BreakKind::HeadMismatch);
    assert!(found.detail.contains("log ends at"), "{found}");
    let without_head = VerifyOptions {
        check_head_file: false,
        expect_head: Some(anchor),
        ..VerifyOptions::default()
    };
    let report = verify(&dir, &fixture.key, &without_head).unwrap();
    let found = report.first_break().unwrap();
    assert_eq!(found.kind, BreakKind::AnchorMismatch);
    assert!(found.detail.contains("log ends at"), "{found}");
}

#[test]
fn a_cut_tail_is_caught_by_the_head_file_and_an_attacker_who_rewrites_it_needs_an_anchor() {
    let fixture = build(40);
    let anchor = {
        let receipt = fixture.receipts.last().unwrap();
        HeadPoint { seq: receipt.seq, tag: receipt.tag }
    };
    let (_base, dir) = broken_copy(&fixture, |all| {
        let last = all.last_mut().unwrap();
        last.1.truncate(last.1.len() - 2);
    });
    let report = check(&dir, &fixture.key);
    assert_eq!(report.first_break().unwrap().kind, BreakKind::HeadMismatch);

    let verified = check(&dir, &fixture.key);
    let kept = verified.last_seq;
    assert!(kept.is_some());
    let head_path = dir.join("head.json");
    let rewritten = {
        let report = verify(
            &dir,
            &fixture.key,
            &VerifyOptions { check_head_file: false, ..VerifyOptions::default() },
        )
        .unwrap();
        let tail = report.head.unwrap();
        format!(
            "{{\"chain\":\"{}\",\"segment\":{},\"seq\":{},\"tag\":\"{}\"}}",
            report.chain.unwrap(),
            common::segment_numbers(&dir).last().unwrap(),
            tail.seq,
            tail.tag
        )
    };
    fs::write(&head_path, rewritten).unwrap();
    let report = check(&dir, &fixture.key);
    assert!(
        report.is_verified(),
        "a consistent rewrite of the head file cannot be detected without an anchor: {report:?}"
    );
    let anchored = verify(
        &dir,
        &fixture.key,
        &VerifyOptions { expect_head: Some(anchor), ..VerifyOptions::default() },
    )
    .unwrap();
    assert_eq!(anchored.first_break().unwrap().kind, BreakKind::AnchorMismatch);
}

fn hmac_tag(key: &Key, chain: &str, entry: &str) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;

    let hex = key.to_hex();
    let raw: Vec<u8> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    let mut mac = Hmac::<Sha256>::new_from_slice(&raw).unwrap();
    mac.update(&[1]);
    mac.update(&u32::try_from(chain.len()).unwrap().to_be_bytes());
    mac.update(chain.as_bytes());
    mac.update(entry.as_bytes());
    let bytes: [u8; 32] = mac.finalize().into_bytes().into();
    sysora_audit::Digest::from_bytes(bytes).to_hex()
}

#[test]
fn an_entry_rewritten_with_a_valid_tag_still_breaks_the_chain_at_the_next_link() {
    let fixture = build(30);
    let segments = read_segments(&fixture.dir);
    let chain = fixture.receipts[0].chain.clone();
    for (segment_index, line_index, seq) in [(0_usize, 4_usize, 4_u64), (1, 3, 0), (2, 0, 0)] {
        let seq = if seq == 0 {
            let before: usize =
                segments[..segment_index].iter().map(|(_, lines)| lines.len()).sum();
            u64::try_from(before + line_index).unwrap()
        } else {
            seq
        };
        let line = String::from_utf8(segments[segment_index].1[line_index].clone()).unwrap();
        let entry_end = line.rfind(",\"mac\":").unwrap();
        let entry = &line[9..entry_end];
        let rewritten = entry.replace("observed", "OBSERVED");
        assert_ne!(rewritten, entry);
        let key = fixture.key.advance(seq).unwrap();
        let tag = hmac_tag(&key, &chain, &rewritten);
        let forged = format!("{{\"entry\":{rewritten},\"mac\":\"{tag}\"}}\n");
        let (_base, dir) = broken_copy(&fixture, |all| {
            all[segment_index].1[line_index] = forged.clone().into_bytes();
        });
        let report = check(&dir, &fixture.key);
        let found = report.first_break().unwrap();
        assert_eq!(found.kind, BreakKind::PreviousMismatch, "{found}");
        let is_last_in_segment = line_index + 1 == segments[segment_index].1.len();
        let (expect_segment, expect_line) = if is_last_in_segment {
            (segments[segment_index + 1].0, 1)
        } else {
            (segments[segment_index].0, u64::try_from(line_index).unwrap() + 2)
        };
        assert_eq!(
            (found.segment, found.line),
            (Some(expect_segment), Some(expect_line)),
            "{found}"
        );
    }
}

#[test]
fn an_anchor_inside_the_log_passes_and_a_wrong_tag_fails() {
    let fixture = build(40);
    let middle = &fixture.receipts[10];
    let good = VerifyOptions {
        expect_head: Some(HeadPoint { seq: middle.seq, tag: middle.tag }),
        ..VerifyOptions::default()
    };
    assert!(verify(&fixture.dir, &fixture.key, &good).unwrap().is_verified());
    let other = &fixture.receipts[11];
    let bad = VerifyOptions {
        expect_head: Some(HeadPoint { seq: middle.seq, tag: other.tag }),
        ..VerifyOptions::default()
    };
    let report = verify(&fixture.dir, &fixture.key, &bad).unwrap();
    assert_eq!(report.first_break().unwrap().kind, BreakKind::AnchorMismatch);
}

#[test]
fn the_wrong_key_breaks_at_the_first_entry() {
    let fixture = build(10);
    let other = Key::generate().unwrap();
    let report = check(&fixture.dir, &other);
    let found = report.first_break().unwrap();
    assert_eq!(found.kind, BreakKind::TagMismatch);
    assert_eq!((found.segment, found.line, found.seq), (Some(1), Some(1), Some(0)));
}

#[test]
fn a_log_from_another_chain_is_not_accepted_in_place_of_the_real_one() {
    let first = build(30);
    let second = build(30);
    let (_base, dir) = copy_of(&first);
    for number in common::segment_numbers(&dir) {
        fs::copy(segment_path(&second.dir, number), segment_path(&dir, number)).unwrap();
    }
    let report = check(&dir, &first.key);
    assert!(report.first_break().is_some(), "{report:?}");
    let foreign = check(&dir, &second.key);
    assert!(
        foreign.first_break().is_some(),
        "the head file of the first chain must not fit: {foreign:?}"
    );
}

#[test]
fn bytes_after_the_last_entry_are_a_torn_tail_not_an_entry() {
    let fixture = build(10);
    let (_base, dir) = copy_of(&fixture);
    let last = *common::segment_numbers(&dir).last().unwrap();
    let path = segment_path(&dir, last);
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend_from_slice(b"{\"entry\":{\"schema\":1");
    fs::write(&path, bytes).unwrap();
    let report = check(&dir, &fixture.key);
    assert!(report.is_verified(), "{report:?}");
    assert!(report.warnings.iter().any(|warning| matches!(warning, Warning::TornTail { .. })));
    assert_eq!(report.last_seq, Some(10));
}

#[test]
fn a_partial_line_inside_an_earlier_segment_is_a_break() {
    let fixture = build(60);
    let (_base, dir) = copy_of(&fixture);
    let path = segment_path(&dir, 1);
    let mut bytes = fs::read(&path).unwrap();
    bytes.pop();
    fs::write(&path, bytes).unwrap();
    let report = check(&dir, &fixture.key);
    assert!(report.first_break().is_some());
}

#[test]
fn an_empty_earlier_segment_and_an_empty_log_are_breaks() {
    let fixture = build(60);
    let (_base, dir) = copy_of(&fixture);
    fs::write(segment_path(&dir, 2), "").unwrap();
    let report = check(&dir, &fixture.key);
    assert!(report.first_break().is_some());
    let (_base, empty) = copy_of(&fixture);
    for number in common::segment_numbers(&empty) {
        fs::remove_file(segment_path(&empty, number)).unwrap();
    }
    let report = check(&empty, &fixture.key);
    assert_eq!(report.first_break().unwrap().kind, BreakKind::Empty);
}

#[test]
fn a_line_longer_than_any_entry_is_a_break_and_is_not_buffered() {
    let fixture = build(10);
    let (_base, dir) = copy_of(&fixture);
    let path = segment_path(&dir, 1);
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend(std::iter::repeat_n(b'a', 400_000));
    bytes.push(b'\n');
    fs::write(&path, bytes).unwrap();
    let report = check(&dir, &fixture.key);
    assert_eq!(report.first_break().unwrap().kind, BreakKind::Oversized);
}

#[test]
fn a_first_entry_too_far_from_the_key_is_refused_instead_of_computed() {
    let fixture = build(40);
    let (_base, dir) = broken_copy(&fixture, |all| {
        all[0].1.remove(0);
    });
    let tight = VerifyOptions { max_advance: 0, ..VerifyOptions::default() };
    let report = verify(&dir, &fixture.key, &tight).unwrap();
    assert_eq!(report.first_break().unwrap().kind, BreakKind::AdvanceTooLong);
}

#[test]
fn random_single_byte_changes_are_always_found_at_the_changed_line() {
    let fixture = build(50);
    let segments = read_segments(&fixture.dir);
    let mut rng = Rng(0x1234_5678_9abc_def1);
    for seed in 0..seeds() {
        let segment_index = rng.below(segments.len());
        let line_index = rng.below(segments[segment_index].1.len());
        let line = &segments[segment_index].1[line_index];
        let offset = rng.below(line.len());
        let kind = rng.below(3);
        let byte = u8::try_from(rng.below(256)).unwrap();
        let (_base, dir) = broken_copy(&fixture, |all| {
            let target = &mut all[segment_index].1[line_index];
            match kind {
                0 => {
                    if target[offset] == byte {
                        target[offset] = byte.wrapping_add(1);
                    } else {
                        target[offset] = byte;
                    }
                }
                1 => {
                    target.remove(offset);
                }
                _ => target.insert(offset, byte),
            }
        });
        let report = check(&dir, &fixture.key);
        let found = report.first_break().unwrap_or_else(|| {
            panic!("seed {seed}: kind {kind} byte {byte} at {segment_index}/{line_index}/{offset} was not detected: {report:?}")
        });
        let is_last_line = segment_index + 1 == segments.len()
            && line_index + 1 == segments[segment_index].1.len();
        let removed_newline = kind == 1 && offset == line.len() - 1;
        if is_last_line && (removed_newline || (kind == 2 && offset == line.len())) {
            continue;
        }
        if found.segment.is_some() {
            assert_eq!(
                (found.segment, found.line),
                (Some(segments[segment_index].0), Some(u64::try_from(line_index).unwrap() + 1)),
                "seed {seed}: kind {kind} byte {byte} offset {offset}: {found}"
            );
        } else {
            assert!(
                matches!(found.kind, BreakKind::HeadMismatch),
                "seed {seed}: kind {kind} byte {byte} offset {offset}: {found}"
            );
        }
    }
}

#[test]
fn the_report_serializes_for_the_command_line_and_names_the_first_break() {
    let fixture = build(20);
    let (_base, dir) = broken_copy(&fixture, |all| {
        all[0].1.remove(3);
    });
    let report = check(&dir, &fixture.key);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["outcome"]["result"], "broken");
    assert_eq!(json["outcome"]["first_break"]["kind"], "sequence_gap");
    assert!(matches!(report.outcome, Outcome::Broken { .. }));
    let good = serde_json::to_value(check(&fixture.dir, &fixture.key)).unwrap();
    assert_eq!(good["outcome"]["result"], "verified");
}
