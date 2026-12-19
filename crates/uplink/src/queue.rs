use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub(crate) struct Item {
    pub(crate) at_ms: u64,
    pub(crate) envelope: Vec<u8>,
}

#[derive(Debug, Default)]
struct Inner {
    items: VecDeque<Item>,
    bytes: usize,
    closed: bool,
    pushed: u64,
    settled: u64,
    dropped_records: u64,
    dropped_bytes: u64,
}

#[derive(Debug)]
pub(crate) struct Queue {
    max_records: usize,
    max_bytes: usize,
    inner: Mutex<Inner>,
    wake: Condvar,
    settled: Condvar,
}

impl Queue {
    pub(crate) fn new(max_records: usize, max_bytes: usize) -> Self {
        Self {
            max_records: max_records.max(1),
            max_bytes: max_bytes.max(1),
            inner: Mutex::new(Inner::default()),
            wake: Condvar::new(),
            settled: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn push(&self, item: Item) -> u64 {
        let mut inner = self.lock();
        if inner.closed {
            return 0;
        }
        inner.pushed += 1;
        let size = item.envelope.len();
        let mut dropped = 0_u64;
        if size > self.max_bytes {
            inner.dropped_records += 1;
            inner.dropped_bytes += size as u64;
            inner.settled += 1;
            drop(inner);
            self.settled.notify_all();
            return 1;
        }
        inner.bytes += size;
        inner.items.push_back(item);
        while inner.items.len() > self.max_records || inner.bytes > self.max_bytes {
            let Some(oldest) = inner.items.pop_front() else {
                break;
            };
            inner.bytes -= oldest.envelope.len();
            inner.dropped_records += 1;
            inner.dropped_bytes += oldest.envelope.len() as u64;
            inner.settled += 1;
            dropped += 1;
        }
        drop(inner);
        self.wake.notify_all();
        if dropped > 0 {
            self.settled.notify_all();
        }
        dropped
    }

    pub(crate) fn take(&self, max: usize) -> Vec<Item> {
        let mut inner = self.lock();
        let count = inner.items.len().min(max);
        let items: Vec<Item> = inner.items.drain(..count).collect();
        inner.bytes -= items.iter().map(|item| item.envelope.len()).sum::<usize>();
        items
    }

    pub(crate) fn settle(&self, count: u64) {
        let mut inner = self.lock();
        inner.settled += count;
        drop(inner);
        self.settled.notify_all();
    }

    pub(crate) fn wait(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut inner = self.lock();
        while inner.items.is_empty() && !inner.closed {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return;
            };
            let (guard, result) =
                self.wake.wait_timeout(inner, left).unwrap_or_else(PoisonError::into_inner);
            inner = guard;
            if result.timed_out() {
                return;
            }
        }
    }

    pub(crate) fn poke(&self) {
        self.wake.notify_all();
    }

    pub(crate) fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut inner = self.lock();
        let target = inner.pushed;
        while inner.settled < target {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, _) =
                self.settled.wait_timeout(inner, left).unwrap_or_else(PoisonError::into_inner);
            inner = guard;
        }
        true
    }

    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.wake.notify_all();
        self.settled.notify_all();
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lock().items.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.lock().items.len()
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.lock().bytes
    }

    pub(crate) fn dropped(&self) -> (u64, u64) {
        let inner = self.lock();
        (inner.dropped_records, inner.dropped_bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{Item, Queue};

    fn item(size: usize, marker: u8) -> Item {
        Item { at_ms: u64::from(marker), envelope: vec![marker; size] }
    }

    #[test]
    fn items_come_out_in_order() {
        let queue = Queue::new(10, 1000);
        for marker in 0..5 {
            assert_eq!(queue.push(item(4, marker)), 0);
        }
        let taken = queue.take(3);
        assert_eq!(taken.iter().map(|item| item.at_ms).collect::<Vec<_>>(), vec![0, 1, 2]);
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.bytes(), 8);
    }

    #[test]
    fn the_record_cap_drops_the_oldest_and_counts_it() {
        let queue = Queue::new(3, 1000);
        for marker in 0..7 {
            queue.push(item(1, marker));
        }
        let taken = queue.take(10);
        assert_eq!(taken.iter().map(|item| item.at_ms).collect::<Vec<_>>(), vec![4, 5, 6]);
        assert_eq!(queue.dropped(), (4, 4));
    }

    #[test]
    fn the_byte_cap_drops_the_oldest() {
        let queue = Queue::new(100, 10);
        for marker in 0..5 {
            queue.push(item(4, marker));
        }
        assert_eq!(queue.len(), 2);
        assert!(queue.bytes() <= 10);
        assert_eq!(queue.take(10)[0].at_ms, 3);
    }

    #[test]
    fn an_item_larger_than_the_byte_cap_is_dropped_itself() {
        let queue = Queue::new(100, 10);
        queue.push(item(2, 1));
        assert_eq!(queue.push(item(11, 2)), 1);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.dropped(), (1, 11));
    }

    #[test]
    fn waiting_returns_when_an_item_arrives_or_the_time_is_up() {
        let queue = Arc::new(Queue::new(10, 100));
        let started = Instant::now();
        queue.wait(Duration::from_millis(30));
        assert!(started.elapsed() >= Duration::from_millis(25));
        let producer = Arc::clone(&queue);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            producer.push(item(1, 1));
        });
        let started = Instant::now();
        queue.wait(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(2));
        handle.join().unwrap();
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn closing_wakes_a_waiter_and_refuses_new_items() {
        let queue = Arc::new(Queue::new(10, 100));
        let waiter = Arc::clone(&queue);
        let handle = thread::spawn(move || {
            let started = Instant::now();
            waiter.wait(Duration::from_secs(10));
            started.elapsed()
        });
        thread::sleep(Duration::from_millis(20));
        queue.close();
        assert!(handle.join().unwrap() < Duration::from_secs(5));
        assert_eq!(queue.push(item(1, 1)), 0);
        assert!(queue.is_empty());
        assert!(queue.is_closed());
    }

    #[test]
    fn flush_waits_until_everything_pushed_is_settled() {
        let queue = Arc::new(Queue::new(10, 100));
        queue.push(item(1, 1));
        queue.push(item(1, 2));
        assert!(!queue.flush(Duration::from_millis(30)));
        let worker = Arc::clone(&queue);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            let taken = worker.take(10);
            worker.settle(taken.len() as u64);
        });
        assert!(queue.flush(Duration::from_secs(5)));
        handle.join().unwrap();
    }

    #[test]
    fn flush_counts_dropped_items_as_settled() {
        let queue = Queue::new(1, 100);
        queue.push(item(1, 1));
        queue.push(item(1, 2));
        queue.push(item(1, 3));
        let taken = queue.take(10);
        queue.settle(taken.len() as u64);
        assert!(queue.flush(Duration::from_millis(100)));
    }

    #[test]
    fn many_producers_never_exceed_the_caps() {
        let queue = Arc::new(Queue::new(50, 400));
        let handles: Vec<_> = (0..4)
            .map(|worker| {
                let queue = Arc::clone(&queue);
                thread::spawn(move || {
                    for index in 0..500_u32 {
                        queue.push(item(1 + (index % 9) as usize, worker));
                        assert!(queue.len() <= 50);
                        assert!(queue.bytes() <= 400);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let (dropped, _) = queue.dropped();
        assert_eq!(dropped + queue.len() as u64, 2000);
    }
}
