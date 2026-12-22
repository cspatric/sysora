use std::collections::VecDeque;
use std::num::NonZeroUsize;

#[derive(Clone, Debug)]
pub struct RingBuffer<T> {
    items: VecDeque<T>,
    capacity: usize,
    dropped: u64,
}

impl<T> RingBuffer<T> {
    pub fn new(capacity: NonZeroUsize) -> Self {
        Self { items: VecDeque::new(), capacity: capacity.get(), dropped: 0 }
    }

    pub fn reserved(capacity: NonZeroUsize) -> Self {
        Self {
            items: VecDeque::with_capacity(capacity.get()),
            capacity: capacity.get(),
            dropped: 0,
        }
    }

    pub fn push(&mut self, item: T) -> Option<T> {
        let evicted = if self.items.len() >= self.capacity {
            self.dropped += 1;
            self.items.pop_front()
        } else {
            None
        };
        self.items.push_back(item);
        evicted
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn latest(&self) -> Option<&T> {
        self.items.back()
    }

    pub fn latest_mut(&mut self) -> Option<&mut T> {
        self.items.back_mut()
    }

    pub fn oldest(&self) -> Option<&T> {
        self.items.front()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> + ExactSizeIterator {
        self.items.iter()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use super::RingBuffer;

    fn buffer(capacity: usize) -> RingBuffer<u32> {
        RingBuffer::new(NonZeroUsize::new(capacity).unwrap())
    }

    #[test]
    fn keeps_items_in_insertion_order() {
        let mut ring = buffer(4);
        for value in 1..=3 {
            ring.push(value);
        }
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(ring.oldest(), Some(&1));
        assert_eq!(ring.latest(), Some(&3));
    }

    #[test]
    fn a_reserved_ring_behaves_like_any_other_and_never_outgrows_its_capacity() {
        let mut ring = RingBuffer::reserved(NonZeroUsize::new(3).unwrap());
        for value in 1..=10_u32 {
            ring.push(value);
        }
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), [8, 9, 10]);
        assert_eq!(ring.dropped(), 7);
        assert_eq!(ring.capacity(), 3);
    }

    #[test]
    fn the_newest_item_can_be_updated_in_place() {
        let mut ring = buffer(2);
        assert!(ring.latest_mut().is_none());
        ring.push(1);
        ring.push(2);
        if let Some(latest) = ring.latest_mut() {
            *latest = 20;
        }
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), [1, 20]);
    }

    #[test]
    fn evicts_the_oldest_item_when_full() {
        let mut ring = buffer(2);
        assert_eq!(ring.push(1), None);
        assert_eq!(ring.push(2), None);
        assert_eq!(ring.push(3), Some(1));
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn counts_every_eviction() {
        let mut ring = buffer(3);
        for value in 0..10 {
            ring.push(value);
        }
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.dropped(), 7);
    }

    #[test]
    fn a_capacity_of_one_keeps_only_the_latest_item() {
        let mut ring = buffer(1);
        ring.push(1);
        ring.push(2);
        assert_eq!(ring.latest(), Some(&2));
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.capacity(), 1);
    }

    #[test]
    fn clear_empties_the_buffer_but_keeps_the_drop_count() {
        let mut ring = buffer(1);
        ring.push(1);
        ring.push(2);
        ring.clear();
        assert!(ring.is_empty());
        assert_eq!(ring.dropped(), 1);
    }

    #[test]
    fn iterates_from_both_ends() {
        let mut ring = buffer(3);
        for value in 1..=3 {
            ring.push(value);
        }
        assert_eq!(ring.iter().rev().copied().collect::<Vec<_>>(), [3, 2, 1]);
    }
}
