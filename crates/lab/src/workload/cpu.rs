use std::hint::black_box;
use std::thread;
use std::time::Duration;

use super::Deadline;
use crate::LabError;

const MAXIMUM_THREADS: u32 = 256;

fn spin(deadline: Deadline) {
    let mut value: u64 = 1;
    while !deadline.expired() {
        for _ in 0..200_000 {
            value = black_box(value.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1));
        }
    }
    black_box(value);
}

fn join(handles: Vec<thread::JoinHandle<()>>) {
    for handle in handles {
        let _ = handle.join();
    }
}

fn check(threads: u32) -> Result<(), LabError> {
    if threads == 0 || threads > MAXIMUM_THREADS {
        return Err(LabError::invalid(format!("threads must be from 1 to {MAXIMUM_THREADS}")));
    }
    Ok(())
}

pub fn burn(threads: u32, deadline: Deadline) -> Result<(), LabError> {
    check(threads)?;
    let handles = (0..threads).map(|_| thread::spawn(move || spin(deadline))).collect();
    join(handles);
    Ok(())
}

pub fn victim(threads: u32, deadline: Deadline) -> Result<(), LabError> {
    check(threads)?;
    let handles = (0..threads)
        .map(|_| {
            thread::spawn(move || {
                while !deadline.expired() {
                    spin_for(Duration::from_millis(20), deadline);
                    deadline.sleep(Duration::from_millis(60));
                }
            })
        })
        .collect();
    join(handles);
    Ok(())
}

fn spin_for(length: Duration, outer: Deadline) {
    let start = std::time::Instant::now();
    let mut value: u64 = 1;
    while start.elapsed() < length && !outer.expired() {
        for _ in 0..10_000 {
            value = black_box(value.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1));
        }
    }
    black_box(value);
}

#[cfg(test)]
mod tests {
    use super::{Deadline, burn, victim};

    #[test]
    fn burn_ends_at_the_deadline() {
        burn(2, Deadline::after(0)).unwrap();
        victim(1, Deadline::after(0)).unwrap();
    }

    #[test]
    fn the_thread_count_is_bounded() {
        assert!(burn(0, Deadline::after(0)).is_err());
        assert!(burn(100_000, Deadline::after(0)).is_err());
    }
}
