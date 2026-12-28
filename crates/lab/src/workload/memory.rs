use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use super::{Deadline, Growth};
use crate::LabError;

const MEBIBYTE: usize = 1024 * 1024;
const PAGE: usize = 4096;
const MAXIMUM_MIB: u64 = 32 * 1024;

fn mib(value: u64) -> Result<usize, LabError> {
    if value == 0 || value > MAXIMUM_MIB {
        return Err(LabError::invalid(format!("mib must be from 1 to {MAXIMUM_MIB}")));
    }
    usize::try_from(value).map_err(|_| LabError::invalid("mib does not fit this platform"))
}

fn touched(bytes: usize) -> Vec<u8> {
    let mut block = vec![0_u8; bytes];
    for (index, byte) in block.iter_mut().enumerate().step_by(PAGE) {
        *byte = u8::try_from(index / PAGE % 251).unwrap_or(1) | 1;
    }
    block
}

pub fn available_mib() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kib| kib / 1024)
}

pub fn grow(
    pattern: Growth,
    total: u64,
    period: u64,
    floor: u64,
    deadline: Deadline,
) -> Result<(), LabError> {
    let total = mib(total)?;
    if period == 0 {
        return Err(LabError::invalid("period must be at least one second"));
    }
    let steps = usize::try_from(period.max(1)).unwrap_or(1).min(total);
    let step_mib = total.div_ceil(steps);
    let mut held: Vec<Vec<u8>> = Vec::new();
    let mut size = 0_usize;
    while !deadline.expired() {
        let enough = available_mib().is_some_and(|free| free > floor + step_mib as u64);
        if size < total && enough {
            held.push(touched(step_mib * MEBIBYTE));
            size += step_mib;
        } else if size >= total && pattern == Growth::Sawtooth {
            held.clear();
            size = 0;
        }
        deadline.sleep(Duration::from_secs(1));
    }
    drop(held);
    Ok(())
}

pub fn hold(size: u64, deadline: Deadline) -> Result<(), LabError> {
    let block = touched(mib(size)? * MEBIBYTE);
    deadline.hold();
    drop(block);
    Ok(())
}

pub fn oom(size: u64, deadline: Deadline) -> Result<(), LabError> {
    let target = mib(size)?;
    let mut held: Vec<Vec<u8>> = Vec::new();
    let mut allocated = 0;
    while allocated < target && !deadline.expired() {
        held.push(touched(MEBIBYTE));
        allocated += 1;
        if allocated % 8 == 0 {
            deadline.sleep(Duration::from_millis(40));
        }
    }
    deadline.hold();
    drop(held);
    Ok(())
}

pub fn thrash(path: &Path, size: u64, deadline: Deadline) -> Result<(), LabError> {
    let size = mib(size)?;
    let chunk = vec![7_u8; MEBIBYTE];
    {
        let mut file = File::create(path).map_err(|error| LabError::io(path, error))?;
        for _ in 0..size {
            file.write_all(&chunk).map_err(|error| LabError::io(path, error))?;
        }
        file.sync_all().map_err(|error| LabError::io(path, error))?;
    }
    let mut buffer = vec![0_u8; MEBIBYTE];
    while !deadline.expired() {
        let mut file = File::open(path).map_err(|error| LabError::io(path, error))?;
        while !deadline.expired() {
            let read = file.read(&mut buffer).map_err(|error| LabError::io(path, error))?;
            if read == 0 {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Deadline, Growth, grow, hold, mib, oom, thrash};

    #[test]
    fn sizes_are_bounded() {
        assert!(mib(0).is_err());
        assert!(mib(1 << 40).is_err());
        assert_eq!(mib(3).unwrap(), 3);
    }

    #[test]
    fn short_runs_end_at_the_deadline() {
        grow(Growth::Linear, 4, 2, 0, Deadline::after(0)).unwrap();
        hold(2, Deadline::after(0)).unwrap();
        oom(2, Deadline::after(0)).unwrap();
        assert!(grow(Growth::Sawtooth, 4, 0, 0, Deadline::after(0)).is_err());
    }

    #[test]
    fn thrash_writes_and_reads_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        thrash(&path, 2, Deadline::after(0)).unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 2 * 1024 * 1024);
    }
}
