use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use rustix::fs::statvfs;

use super::{Deadline, Fill};
use crate::LabError;

pub const MARKER: &str = ".sysora-lab";
const MEBIBYTE: usize = 1024 * 1024;
const TARGET_PERCENT: f64 = 96.0;
const ROTATE_FROM_PERCENT: f64 = 93.0;
const MAXIMUM_INODES: u32 = 1_000_000;

fn checked(dir: &Path) -> Result<(), LabError> {
    if dir.join(MARKER).is_file() {
        Ok(())
    } else {
        Err(LabError::invalid(format!(
            "{} is not a Lab directory: it has no {MARKER} marker",
            dir.display()
        )))
    }
}

pub fn used_percent(dir: &Path) -> Option<f64> {
    let stats = statvfs(dir).ok()?;
    if stats.f_blocks == 0 {
        return None;
    }
    let used = stats.f_blocks.saturating_sub(stats.f_bfree);
    let basis_points = used.saturating_mul(10_000) / stats.f_blocks;
    Some(f64::from(u32::try_from(basis_points).unwrap_or(10_000)) / 100.0)
}

fn append(dir: &Path, name: &str, bytes: usize) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(dir.join(name))?;
    file.write_all(&vec![0x5a_u8; bytes])
}

pub fn fill(dir: &Path, pattern: Fill, size: u64, deadline: Deadline) -> Result<(), LabError> {
    checked(dir)?;
    let size = usize::try_from(size).unwrap_or(usize::MAX).clamp(1, 4096);
    let total_steps = usize::try_from(deadline.remaining().as_secs().max(1) * 5).unwrap_or(5);
    let per_step = (size * MEBIBYTE * 95 / 100 / total_steps).max(4096);
    let mut sequence = 0_u32;
    let mut tick = 0_u64;
    while !deadline.expired() {
        let used = used_percent(dir).unwrap_or(100.0);
        let write = match pattern {
            Fill::Linear | Fill::Rotating => used < TARGET_PERCENT,
            Fill::Bursty => used < TARGET_PERCENT && tick % 25 < 5,
        };
        if write {
            let bytes = if pattern == Fill::Bursty { per_step * 5 } else { per_step };
            let name = format!("fill-{:04}.dat", sequence / 4);
            if append(dir, &name, bytes).is_err() {
                deadline.sleep(Duration::from_millis(200));
            }
            sequence += 1;
        }
        if pattern == Fill::Rotating && used >= ROTATE_FROM_PERCENT && tick.is_multiple_of(10) {
            remove_oldest(dir);
        }
        tick += 1;
        deadline.sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn remove_oldest(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("fill-"))
        .collect();
    names.sort();
    if let Some(oldest) = names.first() {
        let _ = fs::remove_file(dir.join(oldest));
    }
}

pub fn writer(dir: &Path, deadline: Deadline) -> Result<(), LabError> {
    checked(dir)?;
    let mut failures = 0_u64;
    while !deadline.expired() {
        if append(dir, "writer.dat", 4096).is_err() {
            failures += 1;
        } else if fs::metadata(dir.join("writer.dat"))
            .is_ok_and(|meta| meta.len() > 8 * 1024 * 1024)
        {
            let _ = File::create(dir.join("writer.dat"));
        }
        deadline.sleep(Duration::from_millis(100));
    }
    let _ = writeln!(io::stderr(), "writer failures: {failures}");
    Ok(())
}

pub fn inodes(dir: &Path, count: u32, deadline: Deadline) -> Result<(), LabError> {
    checked(dir)?;
    if count == 0 || count > MAXIMUM_INODES {
        return Err(LabError::invalid(format!("count must be from 1 to {MAXIMUM_INODES}")));
    }
    let total = u64::from(count) * 2;
    let rate = (total / deadline.remaining().as_secs().max(1) / 5).max(1);
    let mut created = 0_u64;
    while !deadline.expired() {
        for _ in 0..rate {
            if File::create(dir.join(format!("inode-{created:07}"))).is_err() {
                break;
            }
            created += 1;
        }
        deadline.sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub fn purge(dir: &Path) -> Result<(), LabError> {
    checked(dir)?;
    let entries = fs::read_dir(dir).map_err(|error| LabError::io(dir, error))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == MARKER {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Deadline, Fill, MARKER, fill, inodes, purge, used_percent, writer};

    fn lab_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(MARKER), "").unwrap();
        dir
    }

    #[test]
    fn a_directory_without_the_marker_is_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("keep.txt"), "x").unwrap();
        assert!(purge(dir.path()).is_err());
        assert!(fill(dir.path(), Fill::Linear, 4, Deadline::after(0)).is_err());
        assert!(inodes(dir.path(), 10, Deadline::after(0)).is_err());
        assert!(writer(dir.path(), Deadline::after(0)).is_err());
        assert!(dir.path().join("keep.txt").exists());
    }

    #[test]
    fn purge_removes_files_and_keeps_the_marker_and_directories() {
        let dir = lab_dir();
        fs::write(dir.path().join("fill-0000.dat"), "x").unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub").join("inner"), "x").unwrap();
        purge(dir.path()).unwrap();
        assert!(dir.path().join(MARKER).exists());
        assert!(!dir.path().join("fill-0000.dat").exists());
        assert!(dir.path().join("sub").join("inner").exists());
    }

    #[test]
    fn inode_counts_are_bounded() {
        let dir = lab_dir();
        assert!(inodes(dir.path(), 0, Deadline::after(0)).is_err());
        assert!(inodes(dir.path(), 5_000_000, Deadline::after(0)).is_err());
    }

    #[test]
    fn usage_is_read_from_the_filesystem() {
        let dir = lab_dir();
        let used = used_percent(dir.path()).unwrap();
        assert!((0.0..=100.0).contains(&used));
    }
}
