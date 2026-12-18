#![allow(clippy::unwrap_used)]

mod support;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_collectors::{CollectorsSettings, OptionalKind};
use sysora_host::HostPaths;
use sysora_telemetry::{Sample, Timestamp, Unit};

const DEFAULT_SEEDS: u64 = 400;
const ROUNDS: u64 = 3;
const HOSTILE: [&str; 16] = [
    "-1",
    "0",
    "-0",
    "18446744073709551615",
    "18446744073709551616",
    "9223372036854775807",
    "9223372036854775808",
    "4294967296",
    "NaN",
    "inf",
    "1e999",
    "max",
    "",
    "\u{0}",
    "()",
    "avg10=nan",
];

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }
}

fn everything() -> CollectorsSettings {
    CollectorsSettings {
        optional: OptionalKind::ALL.into_iter().collect(),
        ..CollectorsSettings::default()
    }
}

fn number_from(variable: &str) -> Option<u64> {
    env::var(variable).ok().and_then(|value| value.parse().ok())
}

fn seeds() -> u64 {
    number_from("SYSORA_ROBUSTNESS_SEEDS").unwrap_or(DEFAULT_SEEDS)
}

fn first_seed() -> u64 {
    number_from("SYSORA_ROBUSTNESS_FIRST_SEED").unwrap_or(0)
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn mutate(rng: &mut Rng, original: &[u8]) -> Vec<u8> {
    let mut bytes = original.to_vec();
    match rng.below(7) {
        0 => bytes.truncate(rng.below(bytes.len() + 1)),
        1 => {
            for _ in 0..=rng.below(8) {
                if !bytes.is_empty() {
                    let at = rng.below(bytes.len());
                    bytes[at] = u8::try_from(rng.next() & 0xFF).unwrap();
                }
            }
        }
        2 => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let mut tokens: Vec<&str> = text.split(' ').collect();
            let at = rng.below(tokens.len());
            tokens[at] = HOSTILE[rng.below(HOSTILE.len())];
            bytes = tokens.join(" ").into_bytes();
        }
        3 => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let mut lines: Vec<&str> = text.split('\n').collect();
            let at = rng.below(lines.len());
            lines.insert(at, lines[at]);
            bytes = lines.join("\n").into_bytes();
        }
        4 => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let mut lines: Vec<&str> = text.split('\n').collect();
            lines.remove(rng.below(lines.len()));
            bytes = lines.join("\n").into_bytes();
        }
        5 => bytes.clear(),
        _ => {
            for _ in 0..rng.below(64) {
                bytes.push(u8::try_from(rng.next() & 0xFF).unwrap());
            }
        }
    }
    bytes
}

fn damage(root: &Path, seed: u64, round: u64) {
    let mut rng = Rng::new(seed.wrapping_mul(31).wrapping_add(round));
    let files = files_under(root);
    for _ in 0..=rng.below(6) {
        let path = &files[rng.below(files.len())];
        let original = fs::read(path).unwrap_or_default();
        fs::write(path, mutate(&mut rng, &original)).unwrap();
    }
}

fn may_exceed_its_limit(name: &str) -> bool {
    name.starts_with("kernel.") || name.starts_with("cgroup.") || name.starts_with("agent.")
}

fn is_sound(sample: &Sample) -> bool {
    let bounded =
        sample.metric.unit() == Unit::Percent && !may_exceed_its_limit(sample.metric.name());
    sample.value.is_finite() && sample.value >= 0.0 && (!bounded || sample.value <= 100.0)
}

#[test]
fn damaged_kernel_files_never_panic_and_never_yield_an_impossible_value() {
    let first = first_seed();
    for seed in first..first.saturating_add(seeds()) {
        let dir = tempfile::tempdir().unwrap();
        let paths = HostPaths::under(dir.path());
        let mut collectors = everything().build();
        for round in 0..ROUNDS {
            support::populate(dir.path(), round);
            damage(dir.path(), seed, round);
            let at = Timestamp::from_unix_millis(round * 10_000);
            let elapsed = Duration::from_secs(round * 10);
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                collectors.collect_with_elapsed(&paths, at, elapsed)
            }));
            let report = outcome
                .unwrap_or_else(|_| panic!("a collector panicked: seed {seed}, round {round}"));
            for sample in &report.samples {
                assert!(
                    is_sound(sample),
                    "seed {seed}, round {round}: {} {} = {}",
                    sample.metric.name(),
                    sample.labels,
                    sample.value
                );
                assert_eq!(sample.at, at, "seed {seed}, round {round}");
            }
        }
    }
}

fn contents_under(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    files_under(root)
        .into_iter()
        .map(|path| {
            let bytes = fs::read(&path).unwrap();
            (path.strip_prefix(root).unwrap().to_path_buf(), bytes)
        })
        .collect()
}

#[test]
fn a_seed_makes_the_same_damage_every_time_even_when_it_is_large() {
    for seed in [0, 1234, 3_000_000_000, u64::MAX / 31 + 1, u64::MAX] {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        for dir in [&first, &second] {
            support::populate(dir.path(), 1);
            damage(dir.path(), seed, 1);
        }
        assert_eq!(contents_under(first.path()), contents_under(second.path()), "seed {seed}");
    }
}

#[test]
fn the_damage_depends_on_the_seed() {
    let outcomes: HashSet<Vec<(PathBuf, Vec<u8>)>> = (0..20_u64)
        .map(|seed| {
            let dir = tempfile::tempdir().unwrap();
            support::populate(dir.path(), 1);
            damage(dir.path(), seed, 1);
            contents_under(dir.path())
        })
        .collect();
    assert!(outcomes.len() >= 10, "20 seeds made only {} different outcomes", outcomes.len());
}

#[test]
fn a_host_with_only_garbage_is_survived_by_every_collector() {
    let dir = tempfile::tempdir().unwrap();
    support::populate(dir.path(), 0);
    let mut rng = Rng::new(7);
    for path in files_under(dir.path()) {
        let noise: Vec<u8> =
            (0..rng.below(512)).map(|_| u8::try_from(rng.next() & 0xFF).unwrap()).collect();
        fs::write(path, noise).unwrap();
    }
    let paths = HostPaths::under(dir.path());
    let mut collectors = everything().build();
    for round in 0..ROUNDS {
        let at = Timestamp::from_unix_millis(round * 10_000);
        let report = collectors.collect_with_elapsed(&paths, at, Duration::from_secs(round * 10));
        assert!(report.samples.iter().all(is_sound), "round {round}");
    }
}
