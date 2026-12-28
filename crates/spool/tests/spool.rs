#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use sysora_spool::{Entry, Spool, SpoolConfig, SpoolError};
use tempfile::TempDir;

fn small(dir: &Path) -> SpoolConfig {
    SpoolConfig {
        dir: dir.to_path_buf(),
        max_bytes: 2048,
        max_records: 40,
        segment_bytes: 512,
        max_record_bytes: 96,
    }
}

fn pending(spool: &mut Spool) -> Vec<Entry> {
    spool.peek(usize::MAX, usize::MAX).unwrap()
}

fn segment_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with("seg-"))
        .collect();
    files.sort();
    files
}

fn segment_bytes_on_disk(dir: &Path) -> u64 {
    segment_files(dir).iter().map(|path| fs::metadata(path).unwrap().len()).sum()
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn payload(&mut self, max: u64) -> Vec<u8> {
        let len = self.below(max + 1);
        (0..len).map(|_| u8::try_from(self.below(256)).unwrap()).collect()
    }
}

#[test]
fn ids_are_sequential_and_records_come_back_in_order() {
    let dir = TempDir::new().unwrap();
    let mut spool = Spool::open(SpoolConfig::new(dir.path())).unwrap();
    for index in 0..10_u64 {
        let id = spool.append(1000 + index, format!("record-{index}").as_bytes()).unwrap();
        assert_eq!(id, index);
    }
    let entries = pending(&mut spool);
    assert_eq!(entries.len(), 10);
    for (index, entry) in entries.iter().enumerate() {
        assert_eq!(entry.id, index as u64);
        assert_eq!(entry.at_ms, 1000 + index as u64);
        assert_eq!(entry.payload, format!("record-{index}").into_bytes());
    }
    let stats = spool.stats();
    assert_eq!(stats.pending_records, 10);
    assert_eq!(stats.oldest_pending_ms, 1000);
    assert_eq!(stats.dropped_records, 0);
    assert_eq!(stats.corrupt_records, 0);
    assert_eq!(stats.segments, 1);
}

#[test]
fn an_empty_spool_reports_nothing_pending() {
    let dir = TempDir::new().unwrap();
    let mut spool = Spool::open(SpoolConfig::new(dir.path())).unwrap();
    let left = pending(&mut spool);
    assert_eq!(left.len(), 0);
    let stats = spool.stats();
    assert_eq!(stats.pending_records, 0);
    assert_eq!(stats.pending_bytes, 0);
    assert_eq!(stats.oldest_pending_ms, 0);
}

#[test]
fn peek_does_not_remove_and_commit_removes_through_the_id() {
    let dir = TempDir::new().unwrap();
    let mut spool = Spool::open(SpoolConfig::new(dir.path())).unwrap();
    for index in 0..6_u8 {
        spool.append(u64::from(index), &[index]).unwrap();
    }
    assert_eq!(pending(&mut spool).len(), 6);
    assert_eq!(pending(&mut spool).len(), 6);
    spool.commit_through(2).unwrap();
    let left = pending(&mut spool);
    assert_eq!(left.iter().map(|entry| entry.id).collect::<Vec<_>>(), vec![3, 4, 5]);
    assert_eq!(spool.stats().pending_records, 3);
    assert_eq!(spool.stats().oldest_pending_ms, 3);
}

#[test]
fn commit_is_idempotent_and_ignores_unknown_ids() {
    let dir = TempDir::new().unwrap();
    let mut spool = Spool::open(SpoolConfig::new(dir.path())).unwrap();
    for index in 0..4_u8 {
        spool.append(0, &[index]).unwrap();
    }
    spool.commit_through(1).unwrap();
    spool.commit_through(1).unwrap();
    spool.commit_through(0).unwrap();
    assert_eq!(spool.stats().pending_records, 2);
    spool.commit_through(u64::MAX).unwrap();
    assert_eq!(spool.stats().pending_records, 0);
    assert_eq!(spool.append(0, b"after").unwrap(), 4);
    assert_eq!(pending(&mut spool).len(), 1);
}

#[test]
fn peek_honours_record_and_byte_limits_but_always_returns_one_record() {
    let dir = TempDir::new().unwrap();
    let mut spool = Spool::open(SpoolConfig::new(dir.path())).unwrap();
    for _ in 0..10 {
        spool.append(0, &[7_u8; 50]).unwrap();
    }
    assert_eq!(spool.peek(3, usize::MAX).unwrap().len(), 3);
    assert_eq!(spool.peek(usize::MAX, 120).unwrap().len(), 2);
    assert_eq!(spool.peek(usize::MAX, 1).unwrap().len(), 1);
    assert_eq!(spool.peek(0, usize::MAX).unwrap().len(), 0);
}

#[test]
fn a_payload_above_the_limit_is_refused_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut spool = Spool::open(small(dir.path())).unwrap();
    spool.append(0, &[1_u8; 96]).unwrap();
    let error = spool.append(0, &[1_u8; 97]).unwrap_err();
    assert!(matches!(error, SpoolError::TooLarge { len: 97, max: 96 }));
    assert_eq!(spool.stats().pending_records, 1);
    assert_eq!(spool.append(0, b"next").unwrap(), 1);
}

#[test]
fn invalid_configurations_are_refused() {
    let dir = TempDir::new().unwrap();
    let base = small(dir.path());
    for bad in [
        SpoolConfig { max_records: 3, ..base.clone() },
        SpoolConfig { max_record_bytes: 0, ..base.clone() },
        SpoolConfig { segment_bytes: 50, ..base.clone() },
        SpoolConfig { max_bytes: 1000, ..base.clone() },
    ] {
        assert!(matches!(Spool::open(bad), Err(SpoolError::Config(_))));
    }
}

#[test]
fn the_byte_cap_drops_the_oldest_segments_and_counts_them() {
    let dir = TempDir::new().unwrap();
    let config = small(dir.path());
    let mut spool = Spool::open(config.clone()).unwrap();
    for index in 0..200_u64 {
        spool.append(index, &[3_u8; 60]).unwrap();
        assert!(spool.stats().disk_bytes <= config.max_bytes);
        assert!(segment_bytes_on_disk(dir.path()) <= config.max_bytes);
    }
    let stats = spool.stats();
    let entries = pending(&mut spool);
    assert_eq!(stats.pending_records, entries.len() as u64);
    assert_eq!(stats.pending_records + stats.dropped_records, 200);
    assert!(stats.dropped_records > 0);
    assert!(stats.dropped_bytes >= stats.dropped_records * 16);
    let first = entries.first().unwrap().id;
    assert_eq!(first, stats.dropped_records);
    let ids: Vec<u64> = entries.iter().map(|entry| entry.id).collect();
    assert_eq!(ids, (first..200).collect::<Vec<_>>());
    assert_eq!(entries.first().unwrap().at_ms, first);
    assert_eq!(stats.oldest_pending_ms, first);
}

#[test]
fn the_record_cap_drops_the_oldest_segments_and_counts_them() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig { max_bytes: 1 << 20, segment_bytes: 4096, ..small(dir.path()) };
    let mut spool = Spool::open(config.clone()).unwrap();
    for index in 0..500_u64 {
        spool.append(index, b"x").unwrap();
        assert!(spool.stats().pending_records <= config.max_records);
    }
    let stats = spool.stats();
    assert_eq!(stats.pending_records + stats.dropped_records, 500);
    assert!(stats.dropped_records >= 500 - config.max_records);
    let ids: Vec<u64> = pending(&mut spool).iter().map(|entry| entry.id).collect();
    assert_eq!(ids, (stats.dropped_records..500).collect::<Vec<_>>());
}

#[test]
fn loss_never_exceeds_a_quarter_of_the_record_capacity_beyond_the_overflow() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig { max_bytes: 1 << 20, segment_bytes: 4096, ..small(dir.path()) };
    let mut spool = Spool::open(config.clone()).unwrap();
    for _ in 0..1000 {
        spool.append(0, b"x").unwrap();
    }
    let stats = spool.stats();
    let overflow = 1000 - config.max_records;
    assert!(stats.dropped_records >= overflow);
    assert!(stats.dropped_records <= overflow + config.max_records / 4);
}

#[test]
fn pending_records_and_counters_survive_a_restart() {
    let dir = TempDir::new().unwrap();
    let config = small(dir.path());
    let before;
    let stats_before;
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        for index in 0..120_u64 {
            spool.append(index, format!("r{index}").as_bytes()).unwrap();
        }
        spool.commit_through(100).unwrap();
        before = pending(&mut spool);
        stats_before = spool.stats();
    }
    let mut spool = Spool::open(config).unwrap();
    assert_eq!(pending(&mut spool), before);
    let stats = spool.stats();
    assert_eq!(stats.pending_records, stats_before.pending_records);
    assert_eq!(stats.dropped_records, stats_before.dropped_records);
    assert_eq!(stats.dropped_bytes, stats_before.dropped_bytes);
    assert_eq!(stats.oldest_pending_ms, stats_before.oldest_pending_ms);
    let next = spool.append(0, b"new").unwrap();
    assert_eq!(next, 120);
}

#[test]
fn committed_records_are_not_sent_again_after_a_restart() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        for index in 0..10_u8 {
            spool.append(0, &[index]).unwrap();
        }
        spool.commit_through(6).unwrap();
    }
    let mut spool = Spool::open(config).unwrap();
    let ids: Vec<u64> = pending(&mut spool).iter().map(|entry| entry.id).collect();
    assert_eq!(ids, vec![7, 8, 9]);
}

#[test]
fn a_lost_state_file_resends_instead_of_losing() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        for index in 0..5_u8 {
            spool.append(0, &[index]).unwrap();
        }
        spool.commit_through(1).unwrap();
    }
    fs::remove_file(dir.path().join("state")).unwrap();
    let mut spool = Spool::open(config).unwrap();
    assert_eq!(pending(&mut spool).len(), 5);
    assert_eq!(spool.append(0, b"n").unwrap(), 5);
}

#[test]
fn a_garbage_state_file_is_ignored() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        spool.append(0, b"a").unwrap();
    }
    fs::write(dir.path().join("state"), b"definitely not a state file").unwrap();
    let mut spool = Spool::open(config).unwrap();
    assert_eq!(pending(&mut spool).len(), 1);
}

#[test]
fn a_torn_final_frame_is_cut_and_the_earlier_records_survive() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        for index in 0..5_u8 {
            spool.append(u64::from(index), &[index; 20]).unwrap();
        }
    }
    let file = segment_files(dir.path()).pop().unwrap();
    let length = fs::metadata(&file).unwrap().len();
    fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(length - 7).unwrap();
    let mut spool = Spool::open(config).unwrap();
    let entries = pending(&mut spool);
    assert_eq!(entries.len(), 4);
    assert_eq!(spool.stats().pending_records, 4);
    assert_eq!(fs::metadata(&file).unwrap().len(), length - 36);
    let next = spool.append(0, b"after-crash").unwrap();
    assert_eq!(next, 5);
    assert_eq!(pending(&mut spool).len(), 5);
}

#[test]
fn a_flipped_byte_cuts_the_damaged_record_and_everything_after_it_in_the_segment() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        for index in 0..6_u8 {
            spool.append(0, &[index; 10]).unwrap();
        }
    }
    let file = segment_files(dir.path()).pop().unwrap();
    let mut bytes = fs::read(&file).unwrap();
    let third_payload = 16 + 2 * 26 + 16 + 3;
    bytes[third_payload] ^= 0xFF;
    fs::write(&file, &bytes).unwrap();
    let mut spool = Spool::open(config).unwrap();
    let ids: Vec<u64> = pending(&mut spool).iter().map(|entry| entry.id).collect();
    assert_eq!(ids, vec![0, 1]);
    assert_eq!(spool.append(0, b"n").unwrap(), 6);
}

#[test]
fn a_huge_length_field_is_rejected_without_allocating_it() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        spool.append(0, b"good").unwrap();
    }
    let file = segment_files(dir.path()).pop().unwrap();
    let mut bytes = fs::read(&file).unwrap();
    bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    bytes.extend_from_slice(&[0_u8; 12]);
    fs::write(&file, &bytes).unwrap();
    let mut spool = Spool::open(config).unwrap();
    assert_eq!(pending(&mut spool).len(), 1);
}

#[test]
fn a_segment_with_a_bad_header_is_removed() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    {
        let mut spool = Spool::open(config.clone()).unwrap();
        spool.append(0, b"a").unwrap();
    }
    let file = segment_files(dir.path()).pop().unwrap();
    fs::write(&file, b"NOTASPOOLFILE-----").unwrap();
    let mut spool = Spool::open(config).unwrap();
    let left = pending(&mut spool);
    assert_eq!(left.len(), 0);
    let files = segment_files(dir.path());
    assert_eq!(files.len(), 0);
    spool.append(0, b"b").unwrap();
    assert_eq!(pending(&mut spool).len(), 1);
}

#[test]
fn damage_found_while_running_is_counted_and_never_returned() {
    let dir = TempDir::new().unwrap();
    let config = small(dir.path());
    let mut spool = Spool::open(config).unwrap();
    for index in 0..20_u64 {
        spool.append(index, &[u8::try_from(index).unwrap(); 40]).unwrap();
    }
    spool.flush().unwrap();
    let files = segment_files(dir.path());
    assert!(files.len() >= 2);
    let mut bytes = fs::read(&files[0]).unwrap();
    bytes[16 + 56 + 20] ^= 0x55;
    fs::write(&files[0], &bytes).unwrap();
    let entries = pending(&mut spool);
    assert!(entries.iter().all(|entry| entry.payload == vec![u8::try_from(entry.id).unwrap(); 40]));
    let stats = spool.stats();
    assert!(stats.corrupt_records > 0);
    assert_eq!(stats.pending_records, entries.len() as u64);
    assert_eq!(pending(&mut spool), entries);
    let before_restart = stats.corrupt_records;
    drop(spool);
    let mut again = Spool::open(small(dir.path())).unwrap();
    assert_eq!(pending(&mut again), entries);
    assert_eq!(again.stats().corrupt_records, before_restart);
}

#[test]
fn a_second_open_of_the_same_directory_is_refused_until_the_first_closes() {
    let dir = TempDir::new().unwrap();
    let config = SpoolConfig::new(dir.path());
    let first = Spool::open(config.clone()).unwrap();
    assert!(matches!(Spool::open(config.clone()), Err(SpoolError::Locked)));
    drop(first);
    assert!(Spool::open(config).is_ok());
}

#[test]
fn the_directory_and_files_are_private() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("nested").join("spool");
    let mut spool = Spool::open(SpoolConfig::new(&target)).unwrap();
    spool.append(0, b"a").unwrap();
    spool.flush().unwrap();
    assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o700);
    for entry in fs::read_dir(&target).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "{path:?}");
    }
}

#[test]
fn a_crash_snapshot_loses_only_what_was_never_flushed() {
    let dir = TempDir::new().unwrap();
    let snapshot = TempDir::new().unwrap();
    let mut spool = Spool::open(SpoolConfig::new(dir.path())).unwrap();
    for index in 0..10_u8 {
        spool.append(0, &[index]).unwrap();
    }
    spool.flush().unwrap();
    for index in 10..13_u8 {
        spool.append(0, &[index]).unwrap();
    }
    for entry in fs::read_dir(dir.path()).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, snapshot.path().join(path.file_name().unwrap())).unwrap();
    }
    let mut recovered = Spool::open(SpoolConfig::new(snapshot.path())).unwrap();
    let entries = pending(&mut recovered);
    assert_eq!(entries.len(), 10);
    assert!(entries.iter().all(|entry| entry.payload == vec![u8::try_from(entry.id).unwrap()]));
}

#[test]
fn random_operations_agree_with_a_model_and_never_break_the_bounds() {
    for seed in 1..=24_u64 {
        let dir = TempDir::new().unwrap();
        let config = small(dir.path());
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut spool = Spool::open(config.clone()).unwrap();
        let mut payloads: HashMap<u64, Vec<u8>> = HashMap::new();
        let mut model: Vec<u64> = Vec::new();
        let mut appended = 0_u64;
        let mut committed = 0_u64;
        for _ in 0..600 {
            match rng.below(10) {
                0..=5 => {
                    let payload = rng.payload(96);
                    let id = spool.append(appended, &payload).unwrap();
                    assert_eq!(id, appended);
                    payloads.insert(id, payload);
                    model.push(id);
                    appended += 1;
                }
                6 | 7 => {
                    let live = pending(&mut spool);
                    if live.is_empty() {
                        continue;
                    }
                    let pick = usize::try_from(rng.below(live.len() as u64)).unwrap();
                    let through = live[pick].id;
                    spool.commit_through(through).unwrap();
                    committed += (pick + 1) as u64;
                    model.retain(|id| *id > through);
                }
                8 => {
                    drop(spool);
                    spool = Spool::open(config.clone()).unwrap();
                }
                _ => {
                    let limit = usize::try_from(rng.below(8) + 1).unwrap();
                    let batch = spool.peek(limit, usize::MAX).unwrap();
                    assert!(batch.len() <= limit);
                }
            }
            let live = pending(&mut spool);
            let stats = spool.stats();
            assert_eq!(stats.pending_records, live.len() as u64, "seed {seed}");
            assert_eq!(stats.corrupt_records, 0);
            assert_eq!(
                appended,
                committed + stats.dropped_records + stats.pending_records,
                "seed {seed}"
            );
            assert!(stats.disk_bytes <= config.max_bytes, "seed {seed}");
            assert!(segment_bytes_on_disk(dir.path()) <= config.max_bytes, "seed {seed}");
            assert!(stats.pending_records <= config.max_records, "seed {seed}");
            let live_ids: Vec<u64> = live.iter().map(|entry| entry.id).collect();
            assert!(live_ids.len() <= model.len());
            assert_eq!(live_ids, model[model.len() - live_ids.len()..].to_vec(), "seed {seed}");
            for entry in &live {
                assert_eq!(&entry.payload, payloads.get(&entry.id).unwrap(), "seed {seed}");
            }
            model = live_ids;
        }
    }
}

#[test]
fn random_damage_never_returns_a_corrupted_payload_or_panics() {
    for seed in 1..=40_u64 {
        let dir = TempDir::new().unwrap();
        let config = small(dir.path());
        let mut rng = Rng(seed.wrapping_mul(0xD6E8_FEB8_6659_FD93) | 1);
        let mut payloads: HashMap<u64, Vec<u8>> = HashMap::new();
        {
            let mut spool = Spool::open(config.clone()).unwrap();
            for index in 0..60_u64 {
                let payload = rng.payload(60);
                spool.append(index, &payload).unwrap();
                payloads.insert(index, payload);
            }
        }
        for file in segment_files(dir.path()) {
            let mut bytes = fs::read(&file).unwrap();
            match rng.below(4) {
                0 => {
                    let cut = usize::try_from(rng.below(bytes.len() as u64 + 1)).unwrap();
                    bytes.truncate(cut);
                }
                1 => {
                    let at = usize::try_from(rng.below(bytes.len() as u64)).unwrap();
                    bytes[at] ^= 1 << rng.below(8);
                }
                2 => {
                    let at = usize::try_from(rng.below(bytes.len() as u64)).unwrap();
                    for byte in &mut bytes[at..] {
                        *byte = u8::try_from(rng.below(256)).unwrap();
                    }
                }
                _ => {}
            }
            fs::write(&file, &bytes).unwrap();
        }
        let mut spool = Spool::open(config).unwrap();
        let entries = pending(&mut spool);
        let mut last = None;
        for entry in &entries {
            assert_eq!(&entry.payload, payloads.get(&entry.id).unwrap(), "seed {seed}");
            assert!(last.is_none_or(|previous| entry.id > previous), "seed {seed}");
            last = Some(entry.id);
        }
        assert_eq!(spool.stats().pending_records, entries.len() as u64, "seed {seed}");
        let id = spool.append(0, b"alive").unwrap();
        assert!(id >= 60 || last.is_none_or(|previous| id > previous));
        assert_eq!(pending(&mut spool).last().unwrap().payload, b"alive".to_vec());
    }
}
