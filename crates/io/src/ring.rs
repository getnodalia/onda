// SPDX-License-Identifier: MIT OR Apache-2.0
//! A queue of samples between the capture callback (the only writer) and the window (the only
//! reader), without locks.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

#[derive(Debug)]
pub struct Ring {
    slots: Box<[AtomicU32]>,
    /// Samples ever written and read.
    written: AtomicUsize,
    read: AtomicUsize,
    lost: AtomicU64,
}

impl Ring {
    pub fn new(capacity: usize) -> Self {
        Self {
            slots: (0..capacity.max(2)).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            lost: AtomicU64::new(0),
        }
    }

    /// Store one frame, or none of it if there is no room, so channels never slip.
    pub fn push_frame(&self, frame: &[f32]) {
        let written = self.written.load(Ordering::Relaxed);
        let used = written.wrapping_sub(self.read.load(Ordering::Acquire));
        if self.slots.len() - used.min(self.slots.len()) < frame.len() {
            self.lost.fetch_add(frame.len() as u64, Ordering::Relaxed);
            return;
        }
        for (i, sample) in frame.iter().enumerate() {
            if let Some(slot) = self.slots.get(written.wrapping_add(i) % self.slots.len()) {
                slot.store(sample.to_bits(), Ordering::Relaxed);
            }
        }
        self.written
            .store(written.wrapping_add(frame.len()), Ordering::Release);
    }

    /// Move every whole frame of `channels` samples into `out`.
    pub fn pop_frames(&self, channels: usize, out: &mut Vec<f32>) {
        let read = self.read.load(Ordering::Relaxed);
        let ready = self.written.load(Ordering::Acquire).wrapping_sub(read);
        let ready = ready - ready % channels.max(1);
        out.reserve(ready);
        for i in 0..ready {
            if let Some(slot) = self.slots.get(read.wrapping_add(i) % self.slots.len()) {
                out.push(f32::from_bits(slot.load(Ordering::Relaxed)));
            }
        }
        self.read.store(read.wrapping_add(ready), Ordering::Release);
    }

    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::Ring;

    #[test]
    fn frames_arrive_in_order_across_threads() {
        let ring = Arc::new(Ring::new(64));
        let writer = {
            let ring = ring.clone();
            std::thread::spawn(move || {
                for i in 0..10_000u32 {
                    let before = ring.lost();
                    ring.push_frame(&[i as f32, -(i as f32)]);
                    if ring.lost() != before {
                        std::thread::yield_now();
                    }
                }
            })
        };
        let mut got = Vec::new();
        while !writer.is_finished() {
            ring.pop_frames(2, &mut got);
        }
        ring.pop_frames(2, &mut got);
        writer.join().unwrap();
        assert!(!got.is_empty());
        let mut last = -1.0;
        for frame in got.as_chunks::<2>().0 {
            assert_eq!(frame[1], -frame[0], "channels never slip");
            assert!(frame[0] > last);
            last = frame[0];
        }
    }

    #[test]
    fn a_full_ring_drops_whole_frames() {
        let ring = Ring::new(5);
        for i in 0..4 {
            ring.push_frame(&[i as f32, i as f32]);
        }
        let mut got = Vec::new();
        ring.pop_frames(2, &mut got);
        assert_eq!(got, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(ring.lost(), 4);
    }
}
