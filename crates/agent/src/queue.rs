use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropPolicy {
    #[default]
    Oldest,
    Newest,
}

impl DropPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Oldest => "oldest",
            Self::Newest => "newest",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pushed {
    pub(crate) accepted: usize,
    pub(crate) dropped: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct QueueStats {
    pub(crate) depth: usize,
    pub(crate) in_flight: usize,
    pub(crate) capacity: usize,
    pub(crate) enqueued: u64,
    pub(crate) dropped: u64,
    pub(crate) high_water: usize,
}

#[derive(Debug)]
struct Inner<T> {
    items: VecDeque<T>,
    closed: bool,
    in_flight: usize,
    enqueued: u64,
    dropped: u64,
    high_water: usize,
}

#[derive(Debug)]
pub(crate) struct BoundedQueue<T> {
    capacity: usize,
    policy: DropPolicy,
    inner: Mutex<Inner<T>>,
    available: Condvar,
    idle: Condvar,
}

impl<T> BoundedQueue<T> {
    pub(crate) fn new(capacity: usize, policy: DropPolicy) -> Self {
        let capacity = capacity.max(1);
        Self {
            capacity,
            policy,
            inner: Mutex::new(Inner {
                items: VecDeque::new(),
                closed: false,
                in_flight: 0,
                enqueued: 0,
                dropped: 0,
                high_water: 0,
            }),
            available: Condvar::new(),
            idle: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<T>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn push_all(&self, items: impl IntoIterator<Item = T>) -> Pushed {
        let mut inner = self.lock();
        let mut pushed = Pushed::default();
        if inner.closed {
            for _ in items {
                pushed.dropped += 1;
            }
            inner.dropped = inner.dropped.saturating_add(count(pushed.dropped));
            return pushed;
        }
        for item in items {
            if inner.items.len() >= self.capacity {
                pushed.dropped += 1;
                match self.policy {
                    DropPolicy::Oldest => {
                        inner.items.pop_front();
                        inner.items.push_back(item);
                    }
                    DropPolicy::Newest => {}
                }
            } else {
                pushed.accepted += 1;
                inner.items.push_back(item);
            }
        }
        inner.enqueued = inner.enqueued.saturating_add(count(pushed.accepted));
        inner.dropped = inner.dropped.saturating_add(count(pushed.dropped));
        let depth = inner.items.len();
        inner.high_water = inner.high_water.max(depth);
        drop(inner);
        self.available.notify_one();
        pushed
    }

    pub(crate) fn take(&self, most: usize) -> Option<Vec<T>> {
        let mut inner = self.lock();
        loop {
            if !inner.items.is_empty() {
                let count = inner.items.len().min(most.max(1));
                let batch: Vec<T> = inner.items.drain(..count).collect();
                inner.in_flight += batch.len();
                return Some(batch);
            }
            if inner.closed {
                return None;
            }
            inner = self.available.wait(inner).unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn finish(&self, count: usize) {
        let mut inner = self.lock();
        inner.in_flight = inner.in_flight.saturating_sub(count);
        let idle = inner.in_flight == 0 && inner.items.is_empty();
        drop(inner);
        if idle {
            self.idle.notify_all();
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        let inner = self.lock();
        inner.in_flight == 0 && inner.items.is_empty()
    }

    pub(crate) fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut inner = self.lock();
        loop {
            if inner.in_flight == 0 && inner.items.is_empty() {
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            inner =
                self.idle.wait_timeout(inner, remaining).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.available.notify_all();
        self.idle.notify_all();
    }

    pub(crate) fn stats(&self) -> QueueStats {
        let inner = self.lock();
        QueueStats {
            depth: inner.items.len(),
            in_flight: inner.in_flight,
            capacity: self.capacity,
            enqueued: inner.enqueued,
            dropped: inner.dropped,
            high_water: inner.high_water,
        }
    }
}

fn count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{BoundedQueue, DropPolicy};

    fn drained(queue: &BoundedQueue<u32>) -> Vec<u32> {
        let batch = queue.take(usize::MAX).unwrap();
        queue.finish(batch.len());
        batch
    }

    #[test]
    fn items_come_out_in_the_order_they_went_in() {
        let queue = BoundedQueue::new(8, DropPolicy::Oldest);
        queue.push_all([1, 2, 3]);
        queue.push_all([4]);
        assert_eq!(drained(&queue), [1, 2, 3, 4]);
    }

    #[test]
    fn a_full_queue_that_drops_the_oldest_keeps_the_newest_items() {
        let queue = BoundedQueue::new(3, DropPolicy::Oldest);
        let pushed = queue.push_all(1..=7);
        assert_eq!((pushed.accepted, pushed.dropped), (3, 4));
        assert_eq!(queue.stats().depth, 3);
        assert_eq!(queue.stats().dropped, 4);
        assert_eq!(drained(&queue), [5, 6, 7]);
    }

    #[test]
    fn a_full_queue_that_drops_the_newest_keeps_the_oldest_items() {
        let queue = BoundedQueue::new(3, DropPolicy::Newest);
        let pushed = queue.push_all(1..=7);
        assert_eq!((pushed.accepted, pushed.dropped), (3, 4));
        assert_eq!(drained(&queue), [1, 2, 3]);
    }

    #[test]
    fn the_depth_never_passes_the_capacity_and_the_books_balance() {
        for policy in [DropPolicy::Oldest, DropPolicy::Newest] {
            let queue = Arc::new(BoundedQueue::new(16, policy));
            let producers: Vec<_> = (0..4)
                .map(|worker| {
                    let queue = Arc::clone(&queue);
                    thread::spawn(move || {
                        for round in 0..500_u32 {
                            queue.push_all([worker * 1_000 + round, 0, 1]);
                        }
                    })
                })
                .collect();
            let consumer = {
                let queue = Arc::clone(&queue);
                thread::spawn(move || {
                    let mut taken = 0_u64;
                    while let Some(batch) = queue.take(5) {
                        taken += u64::try_from(batch.len()).unwrap();
                        queue.finish(batch.len());
                    }
                    taken
                })
            };
            for producer in producers {
                producer.join().unwrap();
            }
            queue.close();
            let taken = consumer.join().unwrap();
            let stats = queue.stats();
            assert!(stats.high_water <= 16, "{policy:?}: {}", stats.high_water);
            let arrivals = 4 * 500 * 3;
            assert_eq!(stats.enqueued + stats.dropped, arrivals, "{policy:?}");
            assert_eq!(stats.depth, 0);
            assert_eq!(taken, stats.enqueued, "{policy:?}");
        }
    }

    #[test]
    fn taking_blocks_until_something_arrives_and_ends_when_the_queue_closes() {
        let queue = Arc::new(BoundedQueue::new(4, DropPolicy::Oldest));
        let taker = {
            let queue = Arc::clone(&queue);
            thread::spawn(move || {
                let first = queue.take(10);
                queue.finish(first.as_ref().map_or(0, Vec::len));
                (first, queue.take(10))
            })
        };
        thread::sleep(Duration::from_millis(20));
        queue.push_all([9_u32]);
        thread::sleep(Duration::from_millis(20));
        queue.close();
        let (first, second) = taker.join().unwrap();
        assert_eq!(first, Some(vec![9]));
        assert_eq!(second, None);
    }

    #[test]
    fn a_closed_queue_still_hands_out_what_it_holds_and_refuses_new_items() {
        let queue = BoundedQueue::new(4, DropPolicy::Oldest);
        queue.push_all([1, 2]);
        queue.close();
        let refused = queue.push_all([3, 4, 5]);
        assert_eq!((refused.accepted, refused.dropped), (0, 3));
        assert_eq!(drained(&queue), [1, 2]);
        assert_eq!(queue.take(10), None);
        assert_eq!(queue.stats().dropped, 3);
    }

    #[test]
    fn the_queue_is_idle_only_when_it_is_empty_and_nothing_is_being_delivered() {
        let queue = BoundedQueue::new(4, DropPolicy::Oldest);
        assert!(queue.is_idle());
        queue.push_all([1]);
        assert!(!queue.is_idle());
        let batch = queue.take(10).unwrap();
        assert!(!queue.is_idle());
        assert_eq!(queue.stats().in_flight, 1);
        queue.finish(batch.len());
        assert!(queue.is_idle());
    }

    #[test]
    fn waiting_for_idle_times_out_while_a_delivery_is_unfinished() {
        let queue = BoundedQueue::new(4, DropPolicy::Oldest);
        queue.push_all([1]);
        let batch = queue.take(10).unwrap();
        let started = Instant::now();
        assert!(!queue.wait_idle(Duration::from_millis(30)));
        assert!(started.elapsed() >= Duration::from_millis(25));
        queue.finish(batch.len());
        assert!(queue.wait_idle(Duration::from_secs(5)));
    }

    #[test]
    fn waiting_for_idle_returns_when_the_delivery_finishes() {
        let queue = Arc::new(BoundedQueue::new(4, DropPolicy::Oldest));
        queue.push_all([1]);
        let batch = queue.take(10).unwrap();
        let finisher = {
            let queue = Arc::clone(&queue);
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(30));
                queue.finish(batch.len());
            })
        };
        let started = Instant::now();
        assert!(queue.wait_idle(Duration::from_secs(30)));
        assert!(started.elapsed() < Duration::from_secs(5));
        finisher.join().unwrap();
    }

    #[test]
    fn a_capacity_of_zero_is_read_as_one() {
        let queue = BoundedQueue::new(0, DropPolicy::Oldest);
        queue.push_all([1, 2]);
        assert_eq!(queue.stats().capacity, 1);
        assert_eq!(drained(&queue), [2]);
    }

    #[test]
    fn the_high_water_mark_remembers_the_deepest_the_queue_has_been() {
        let queue = BoundedQueue::new(10, DropPolicy::Oldest);
        queue.push_all(0..6);
        drained(&queue);
        queue.push_all(0..2);
        assert_eq!(queue.stats().high_water, 6);
        assert_eq!(queue.stats().depth, 2);
    }
}
