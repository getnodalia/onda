// SPDX-License-Identifier: MIT OR Apache-2.0
//! Queues between the audio thread and one other thread. Neither end ever waits or allocates.
//!
//! Each queue has one writer and one reader; that is what keeps a value from being read half
//! written.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(crate) struct Queue {
    slots: Box<[[AtomicU64; 2]]>,
    written: AtomicUsize,
    read: AtomicUsize,
}

impl Queue {
    pub fn new(capacity: usize) -> Self {
        Self {
            slots: (0..capacity.max(1))
                .map(|_| [AtomicU64::new(0), AtomicU64::new(0)])
                .collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
        }
    }

    pub fn len(&self) -> usize {
        self.written
            .load(Ordering::Acquire)
            .wrapping_sub(self.read.load(Ordering::Acquire))
    }

    /// Add an item, unless the queue is full. Only the writer calls this.
    pub fn push(&self, item: [u64; 2]) -> bool {
        let written = self.written.load(Ordering::Relaxed);
        if written.wrapping_sub(self.read.load(Ordering::Acquire)) >= self.slots.len() {
            return false;
        }
        let Some(slot) = self.slots.get(written % self.slots.len()) else {
            return false;
        };
        for (to, from) in slot.iter().zip(item) {
            to.store(from, Ordering::Relaxed);
        }
        self.written
            .store(written.wrapping_add(1), Ordering::Release);
        true
    }

    /// The oldest item, left in place. Only the reader calls this.
    pub fn peek(&self) -> Option<[u64; 2]> {
        let read = self.read.load(Ordering::Relaxed);
        if read == self.written.load(Ordering::Acquire) {
            return None;
        }
        let slot = self.slots.get(read % self.slots.len())?;
        let [a, b] = slot;
        Some([a.load(Ordering::Relaxed), b.load(Ordering::Relaxed)])
    }

    /// Take the oldest item. Only the reader calls this.
    pub fn pop(&self) -> Option<[u64; 2]> {
        let item = self.peek()?;
        let read = self.read.load(Ordering::Relaxed);
        self.read.store(read.wrapping_add(1), Ordering::Release);
        Some(item)
    }
}

/// Two samples in one item of a queue.
pub(crate) fn frame(left: f32, right: f32) -> [u64; 2] {
    [u64::from(left.to_bits()), u64::from(right.to_bits())]
}

pub(crate) fn samples([left, right]: [u64; 2]) -> (f32, f32) {
    (f32::from_bits(left as u32), f32::from_bits(right as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_refuses_and_keeps_its_order() {
        let queue = Queue::new(3);
        for i in 0..3 {
            assert!(queue.push([i, i + 10]));
        }
        assert!(!queue.push([9, 9]));
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.pop(), Some([0, 10]));
        assert!(queue.push([3, 13]));
        for i in 1..4 {
            assert_eq!(queue.pop(), Some([i, i + 10]));
        }
        assert_eq!(queue.pop(), None);
    }
}
