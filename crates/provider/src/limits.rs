use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::error::{ErrorKind, ProviderError};
use crate::provider::Cancel;

const SLICE: Duration = Duration::from_millis(25);

#[derive(Debug)]
pub struct Semaphore {
    capacity: usize,
    in_use: Mutex<usize>,
    released: Condvar,
}

#[derive(Debug)]
pub struct Permit<'a> {
    semaphore: &'a Semaphore,
}

impl Semaphore {
    pub fn new(capacity: usize) -> Self {
        Self { capacity: capacity.max(1), in_use: Mutex::new(0), released: Condvar::new() }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn in_use(&self) -> usize {
        *self.in_use.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn acquire(&self, wait: Duration, cancel: &Cancel) -> Result<Permit<'_>, ProviderError> {
        let deadline = Instant::now() + wait;
        let mut in_use = self.in_use.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            cancel.check()?;
            if *in_use < self.capacity {
                *in_use += 1;
                return Ok(Permit { semaphore: self });
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(ProviderError::new(
                    ErrorKind::Busy,
                    format!(
                        "all {} concurrent request slots of this provider stayed busy for the whole wait",
                        self.capacity
                    ),
                ));
            }
            let slice = (deadline - now).min(SLICE);
            in_use =
                self.released.wait_timeout(in_use, slice).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut in_use = self.semaphore.in_use.lock().unwrap_or_else(PoisonError::into_inner);
        *in_use = in_use.saturating_sub(1);
        self.semaphore.released.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::Semaphore;
    use crate::error::ErrorKind;
    use crate::provider::Cancel;

    #[test]
    fn permits_are_limited_and_returned_on_drop() {
        let semaphore = Semaphore::new(2);
        let cancel = Cancel::new();
        let first = semaphore.acquire(Duration::ZERO, &cancel).unwrap();
        let second = semaphore.acquire(Duration::ZERO, &cancel).unwrap();
        assert_eq!(semaphore.in_use(), 2);
        let busy = semaphore.acquire(Duration::from_millis(30), &cancel).unwrap_err();
        assert_eq!(busy.kind(), ErrorKind::Busy);
        drop(first);
        assert!(semaphore.acquire(Duration::ZERO, &cancel).is_ok());
        drop(second);
        assert_eq!(semaphore.in_use(), 0);
    }

    #[test]
    fn a_waiter_gets_the_permit_when_another_holder_finishes() {
        let semaphore = Arc::new(Semaphore::new(1));
        let cancel = Cancel::new();
        let held = semaphore.acquire(Duration::ZERO, &cancel).unwrap();
        let waiter = {
            let semaphore = Arc::clone(&semaphore);
            std::thread::spawn(move || {
                semaphore.acquire(Duration::from_secs(5), &Cancel::new()).map(|_| ()).is_ok()
            })
        };
        std::thread::sleep(Duration::from_millis(40));
        drop(held);
        assert!(waiter.join().unwrap());
    }

    #[test]
    fn a_cancelled_wait_ends_with_the_cancel_error() {
        let semaphore = Semaphore::new(1);
        let _held = semaphore.acquire(Duration::ZERO, &Cancel::new()).unwrap();
        let cancel = Cancel::new();
        cancel.cancel();
        let error = semaphore.acquire(Duration::from_secs(5), &cancel).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
    }

    #[test]
    fn the_holders_never_exceed_the_capacity_under_contention() {
        let semaphore = Arc::new(Semaphore::new(3));
        let peak = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let semaphore = Arc::clone(&semaphore);
                let peak = Arc::clone(&peak);
                std::thread::spawn(move || {
                    let permit =
                        semaphore.acquire(Duration::from_secs(10), &Cancel::new()).unwrap();
                    peak.fetch_max(semaphore.in_use(), Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                    drop(permit);
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert!(peak.load(Ordering::SeqCst) <= 3);
        assert_eq!(semaphore.in_use(), 0);
    }

    #[test]
    fn a_zero_capacity_still_allows_one_request() {
        assert_eq!(Semaphore::new(0).capacity(), 1);
    }
}
