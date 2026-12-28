use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct Counts {
    total: usize,
    per_address: HashMap<IpAddr, usize>,
}

#[derive(Debug)]
pub(crate) struct Gate {
    counts: Mutex<Counts>,
    max_total: usize,
    max_per_address: usize,
}

#[derive(Debug)]
pub(crate) struct Permit {
    gate: Arc<Gate>,
    address: Option<IpAddr>,
}

impl Gate {
    pub(crate) fn new(max_total: usize, max_per_address: usize) -> Arc<Self> {
        Arc::new(Self { counts: Mutex::new(Counts::default()), max_total, max_per_address })
    }

    pub(crate) fn enter(self: &Arc<Self>, address: Option<IpAddr>) -> Option<Permit> {
        let mut counts = locked(&self.counts);
        if counts.total >= self.max_total {
            return None;
        }
        if let Some(address) = address {
            let held = counts.per_address.entry(address).or_insert(0);
            if *held >= self.max_per_address {
                return None;
            }
            *held += 1;
        }
        counts.total += 1;
        drop(counts);
        Some(Permit { gate: Arc::clone(self), address })
    }

    #[cfg(test)]
    pub(crate) fn total(&self) -> usize {
        locked(&self.counts).total
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut counts = locked(&self.gate.counts);
        counts.total = counts.total.saturating_sub(1);
        if let Some(address) = self.address
            && let Some(held) = counts.per_address.get_mut(&address)
        {
            *held = held.saturating_sub(1);
            if *held == 0 {
                counts.per_address.remove(&address);
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Slots {
    free: Mutex<usize>,
    ready: Condvar,
}

#[derive(Debug)]
pub(crate) struct Slot {
    slots: Arc<Slots>,
}

impl Slots {
    pub(crate) fn new(count: usize) -> Arc<Self> {
        Arc::new(Self { free: Mutex::new(count), ready: Condvar::new() })
    }

    pub(crate) fn acquire(self: &Arc<Self>, wait: Duration) -> Option<Slot> {
        let deadline = Instant::now() + wait;
        let mut free = locked(&self.free);
        while *free == 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            free = self.ready.wait_timeout(free, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        *free -= 1;
        drop(free);
        Some(Slot { slots: Arc::clone(self) })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *locked(&self.slots.free) += 1;
        self.slots.ready.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{Gate, Slots};

    fn address(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, last))
    }

    #[test]
    fn the_gate_counts_in_total_and_per_address_and_frees_on_drop() {
        let gate = Gate::new(3, 2);
        let first = gate.enter(Some(address(1))).unwrap();
        let second = gate.enter(Some(address(1))).unwrap();
        assert!(gate.enter(Some(address(1))).is_none());
        let third = gate.enter(Some(address(2))).unwrap();
        assert!(gate.enter(Some(address(3))).is_none());
        assert_eq!(gate.total(), 3);
        drop(first);
        assert!(gate.enter(Some(address(1))).is_some());
        drop((second, third));
        assert_eq!(gate.total(), 0);
        let unnamed = gate.enter(None).unwrap();
        drop(unnamed);
        assert_eq!(gate.total(), 0);
    }

    #[test]
    fn slots_wait_for_a_free_one_and_give_up_at_the_deadline() {
        let slots = Slots::new(1);
        let held = slots.acquire(Duration::from_millis(10)).unwrap();
        let started = Instant::now();
        assert!(slots.acquire(Duration::from_millis(80)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(70));
        let waiter = {
            let slots = slots.clone();
            thread::spawn(move || slots.acquire(Duration::from_secs(5)).is_some())
        };
        thread::sleep(Duration::from_millis(50));
        drop(held);
        assert!(waiter.join().unwrap());
    }
}
