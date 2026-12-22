use std::fs::File;
use std::thread;
use std::time::Duration;

use rustix::process::{Resource, Rlimit, setrlimit};

use super::Deadline;
use crate::LabError;

const MAXIMUM_THREADS: usize = 8192;
const MAXIMUM_DESCRIPTORS: u32 = 1_000_000;

pub fn descriptors(limit: u32, deadline: Deadline) -> Result<(), LabError> {
    if limit == 0 || limit > MAXIMUM_DESCRIPTORS {
        return Err(LabError::invalid(format!("limit must be from 1 to {MAXIMUM_DESCRIPTORS}")));
    }
    let value = Some(u64::from(limit));
    setrlimit(Resource::Nofile, Rlimit { current: value, maximum: value }).map_err(|error| {
        LabError::invalid(format!("cannot lower the descriptor limit: {error}"))
    })?;
    let mut held = Vec::new();
    while !deadline.expired() {
        match File::open("/dev/null") {
            Ok(file) => held.push(file),
            Err(_) => deadline.sleep(Duration::from_millis(250)),
        }
    }
    drop(held);
    Ok(())
}

pub fn threads(deadline: Deadline) {
    let mut handles = Vec::new();
    while !deadline.expired() {
        if handles.len() >= MAXIMUM_THREADS {
            deadline.sleep(Duration::from_millis(250));
            continue;
        }
        let spawned = thread::Builder::new().stack_size(64 * 1024).spawn(move || deadline.hold());
        match spawned {
            Ok(handle) => handles.push(handle),
            Err(_) => deadline.sleep(Duration::from_millis(250)),
        }
    }
    for handle in handles {
        let _ = handle.join();
    }
}

#[cfg(test)]
mod tests {
    use super::{Deadline, descriptors, threads};

    #[test]
    fn the_limits_are_validated() {
        assert!(descriptors(0, Deadline::after(0)).is_err());
        assert!(descriptors(5_000_000, Deadline::after(0)).is_err());
    }

    #[test]
    fn threads_stop_at_the_deadline() {
        threads(Deadline::after(0));
    }
}
