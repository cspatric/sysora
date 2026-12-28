use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::thread;

use rustix::fs::OFlags;

use super::Deadline;
use crate::LabError;

const MEBIBYTE: usize = 1024 * 1024;
const ALIGNMENT: usize = 4096;
const MAXIMUM_MIB: u64 = 16 * 1024;
const MAXIMUM_READERS: u32 = 64;

fn aligned(buffer: &mut [u8]) -> &mut [u8] {
    let offset = (ALIGNMENT - buffer.as_ptr().addr() % ALIGNMENT) % ALIGNMENT;
    &mut buffer[offset..offset + MEBIBYTE]
}

fn read_region(path: &Path, first: u64, count: u64, deadline: Deadline) -> Result<(), LabError> {
    let flags = i32::try_from(OFlags::DIRECT.bits()).unwrap_or(0);
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .map_err(|error| LabError::io(path, error))?;
    let mut storage = vec![0_u8; MEBIBYTE + ALIGNMENT];
    let buffer = aligned(&mut storage);
    while !deadline.expired() {
        file.seek(SeekFrom::Start(first * MEBIBYTE as u64))
            .map_err(|error| LabError::io(path, error))?;
        for _ in 0..count {
            if deadline.expired() {
                break;
            }
            file.read_exact(buffer).map_err(|error| LabError::io(path, error))?;
        }
    }
    Ok(())
}

fn write_loop(path: &Path, cap_mib: u64, deadline: Deadline) -> Result<(), LabError> {
    let chunk = vec![0xa5_u8; MEBIBYTE];
    let mut written = 0_u64;
    let mut file = File::create(path).map_err(|error| LabError::io(path, error))?;
    while !deadline.expired() {
        if written >= cap_mib {
            file.set_len(0).map_err(|error| LabError::io(path, error))?;
            file.seek(SeekFrom::Start(0)).map_err(|error| LabError::io(path, error))?;
            written = 0;
        }
        file.write_all(&chunk).map_err(|error| LabError::io(path, error))?;
        file.sync_data().map_err(|error| LabError::io(path, error))?;
        written += 1;
    }
    Ok(())
}

pub fn saturate(
    path: &Path,
    read_mib: u64,
    readers: u32,
    write_cap_mib: u64,
    deadline: Deadline,
) -> Result<(), LabError> {
    if read_mib == 0 || read_mib > MAXIMUM_MIB || write_cap_mib > MAXIMUM_MIB {
        return Err(LabError::invalid(format!("sizes must be at most {MAXIMUM_MIB} MiB")));
    }
    if readers == 0 || readers > MAXIMUM_READERS {
        return Err(LabError::invalid(format!("readers must be from 1 to {MAXIMUM_READERS}")));
    }
    let chunk = vec![0x33_u8; MEBIBYTE];
    {
        let mut file = File::create(path).map_err(|error| LabError::io(path, error))?;
        for _ in 0..read_mib {
            file.write_all(&chunk).map_err(|error| LabError::io(path, error))?;
        }
        file.sync_all().map_err(|error| LabError::io(path, error))?;
    }
    let share = (read_mib / u64::from(readers)).max(1);
    let mut handles = Vec::new();
    for reader in 0..readers {
        let target = path.to_path_buf();
        let first = (u64::from(reader) * share).min(read_mib - 1);
        let count = share.min(read_mib - first);
        handles.push(thread::spawn(move || read_region(&target, first, count, deadline)));
    }
    if write_cap_mib > 0 {
        let target = path.with_extension("write");
        handles.push(thread::spawn(move || write_loop(&target, write_cap_mib, deadline)));
    }
    let mut outcome = Ok(());
    for handle in handles {
        if let Ok(Err(error)) = handle.join() {
            outcome = Err(error);
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::{Deadline, aligned, saturate};

    #[test]
    fn the_aligned_slice_is_aligned_and_full_size() {
        let mut storage = vec![0_u8; 1024 * 1024 + 4096];
        let slice = aligned(&mut storage);
        assert_eq!(slice.len(), 1024 * 1024);
        assert_eq!(slice.as_ptr().addr() % 4096, 0);
    }

    #[test]
    fn sizes_and_readers_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        assert!(saturate(&path, 0, 1, 0, Deadline::after(0)).is_err());
        assert!(saturate(&path, 16, 0, 0, Deadline::after(0)).is_err());
        assert!(saturate(&path, 16, 1000, 0, Deadline::after(0)).is_err());
        assert!(saturate(&path, 1 << 40, 1, 0, Deadline::after(0)).is_err());
    }
}
