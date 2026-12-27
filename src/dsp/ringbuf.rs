use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Default ring buffer capacity in stereo frames (2^17 = 131,072 frames):
/// ~2.73 s at 48 kHz, ~1.36 s at 96 kHz, ~682 ms at 192 kHz.
pub const DEFAULT_RING_CAPACITY: usize = 1 << 17;

/// Lock-free Single-Producer Single-Consumer ring buffer storing interleaved stereo `[L, R]` frames.
///
/// Capacity must be a power of two. One slot is reserved to keep full/empty unambiguous?
/// No — using wrapping free-running indices allows using all `capacity` frames cleanly.
pub struct StereoRingBuffer {
    buf: Box<[UnsafeCell<f32>]>,
    capacity: usize, // stereo frames (power of 2)
    mask: usize,
    write_idx: AtomicUsize, // frame index, wrapping
    read_idx: AtomicUsize,  // frame index, wrapping
}

// Safety: Only one producer thread calls `push_*`, and only one consumer thread calls `pop_*` / `skip_*` / `clear_consumer`.
// Slot access is disjoint and synchronized via Acquire/Release on `write_idx` and `read_idx`.
unsafe impl Sync for StereoRingBuffer {}
unsafe impl Send for StereoRingBuffer {}

impl StereoRingBuffer {
    pub fn new(capacity_frames: usize) -> Self {
        assert!(
            capacity_frames.is_power_of_two() && capacity_frames >= 16,
            "ring buffer capacity must be a power of two >= 16"
        );
        let mut v = Vec::with_capacity(capacity_frames * 2);
        for _ in 0..(capacity_frames * 2) {
            v.push(UnsafeCell::new(0.0));
        }
        Self {
            buf: v.into_boxed_slice(),
            capacity: capacity_frames,
            mask: capacity_frames - 1,
            write_idx: AtomicUsize::new(0),
            read_idx: AtomicUsize::new(0),
        }
    }

    pub fn with_default_capacity() -> Self {
        Self::new(DEFAULT_RING_CAPACITY)
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    #[inline]
    pub fn available_frames(&self) -> usize {
        let w = self.write_idx.load(Ordering::Acquire);
        let r = self.read_idx.load(Ordering::Acquire);
        w.wrapping_sub(r)
    }

    #[inline]
    pub fn free_frames(&self) -> usize {
        self.capacity.saturating_sub(self.available_frames())
    }

    /// Producer: pushes interleaved stereo samples (`[L, R, ...]`).
    /// Returns the number of stereo frames actually written (drops excess if full).
    pub fn push_stereo(&self, interleaved: &[f32]) -> usize {
        let req_frames = interleaved.len() / 2;
        if req_frames == 0 {
            return 0;
        }
        let w = self.write_idx.load(Ordering::Relaxed);
        let r = self.read_idx.load(Ordering::Acquire);
        let used = w.wrapping_sub(r);
        let free = self.capacity.saturating_sub(used);
        let to_write = req_frames.min(free);
        if to_write == 0 {
            return 0;
        }

        for i in 0..to_write {
            let slot = (w.wrapping_add(i) & self.mask) * 2;
            unsafe {
                *self.buf[slot].get() = interleaved[i * 2];
                *self.buf[slot + 1].get() = interleaved[i * 2 + 1];
            }
        }
        self.write_idx.store(w.wrapping_add(to_write), Ordering::Release);
        to_write
    }

    /// Producer: pushes `frames` silent stereo frames (`[0.0, 0.0]`).
    pub fn push_silence(&self, frames: usize) -> usize {
        if frames == 0 {
            return 0;
        }
        let w = self.write_idx.load(Ordering::Relaxed);
        let r = self.read_idx.load(Ordering::Acquire);
        let used = w.wrapping_sub(r);
        let free = self.capacity.saturating_sub(used);
        let to_write = frames.min(free);
        if to_write == 0 {
            return 0;
        }
        for i in 0..to_write {
            let slot = (w.wrapping_add(i) & self.mask) * 2;
            unsafe {
                *self.buf[slot].get() = 0.0;
                *self.buf[slot + 1].get() = 0.0;
            }
        }
        self.write_idx.store(w.wrapping_add(to_write), Ordering::Release);
        to_write
    }

    /// Consumer: pops a single stereo frame `[L, R]`, or `None` if empty.
    #[inline]
    pub fn pop_frame(&self) -> Option<[f32; 2]> {
        let r = self.read_idx.load(Ordering::Relaxed);
        let w = self.write_idx.load(Ordering::Acquire);
        if w == r {
            return None;
        }
        let slot = (r & self.mask) * 2;
        let frame = unsafe { [*self.buf[slot].get(), *self.buf[slot + 1].get()] };
        self.read_idx.store(r.wrapping_add(1), Ordering::Release);
        Some(frame)
    }

    /// Consumer: skips up to `frames` queued stereo frames. Returns actual count skipped.
    pub fn skip_frames(&self, frames: usize) -> usize {
        let r = self.read_idx.load(Ordering::Relaxed);
        let w = self.write_idx.load(Ordering::Acquire);
        let avail = w.wrapping_sub(r);
        let skip = frames.min(avail);
        if skip > 0 {
            self.read_idx.store(r.wrapping_add(skip), Ordering::Release);
        }
        skip
    }

    /// Consumer: drops all queued frames.
    pub fn clear_consumer(&self) {
        let w = self.write_idx.load(Ordering::Acquire);
        self.read_idx.store(w, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn push_pop_wraparound_and_bounds() {
        let rb = StereoRingBuffer::new(16);
        assert_eq!(rb.available_frames(), 0);
        assert_eq!(rb.free_frames(), 16);
        assert_eq!(rb.pop_frame(), None);

        // Fill completely
        let data: Vec<f32> = (0..20).flat_map(|i| [i as f32, -(i as f32)]).collect();
        assert_eq!(rb.push_stereo(&data), 16);
        assert_eq!(rb.available_frames(), 16);
        assert_eq!(rb.free_frames(), 0);
        assert_eq!(rb.push_stereo(&[99.0, 99.0]), 0);

        // Drain 10 frames and push 10 more to force wraparound
        for i in 0..10 {
            assert_eq!(rb.pop_frame(), Some([i as f32, -(i as f32)]));
        }
        let wrap: Vec<f32> = (100..110).flat_map(|i| [i as f32, i as f32 * 2.0]).collect();
        assert_eq!(rb.push_stereo(&wrap), 10);
        assert_eq!(rb.available_frames(), 16);

        for i in 10..16 {
            assert_eq!(rb.pop_frame(), Some([i as f32, -(i as f32)]));
        }
        for i in 100..110 {
            assert_eq!(rb.pop_frame(), Some([i as f32, i as f32 * 2.0]));
        }
        assert_eq!(rb.pop_frame(), None);

        rb.push_silence(5);
        assert_eq!(rb.skip_frames(3), 3);
        assert_eq!(rb.available_frames(), 2);
        rb.clear_consumer();
        assert_eq!(rb.available_frames(), 0);
    }

    #[test]
    fn concurrent_spsc_integrity() {
        let rb = Arc::new(StereoRingBuffer::new(1024));
        let total = 200_000usize;

        let prod_rb = Arc::clone(&rb);
        let producer = thread::spawn(move || {
            let mut next = 0usize;
            let mut chunk = Vec::with_capacity(64 * 2);
            while next < total {
                chunk.clear();
                let n = (total - next).min(64);
                for i in 0..n {
                    let v = (next + i) as f32;
                    chunk.push(v);
                    chunk.push(-v);
                }
                let mut offset = 0usize;
                while offset < n {
                    let written = prod_rb.push_stereo(&chunk[offset * 2..]);
                    offset += written;
                    if written == 0 {
                        thread::yield_now();
                    }
                }
                next += n;
            }
        });

        let cons_rb = Arc::clone(&rb);
        let consumer = thread::spawn(move || {
            let mut expected = 0usize;
            while expected < total {
                if let Some([l, r]) = cons_rb.pop_frame() {
                    let ev = expected as f32;
                    assert_eq!(l, ev, "left mismatch at frame {expected}");
                    assert_eq!(r, -ev, "right mismatch at frame {expected}");
                    expected += 1;
                } else {
                    thread::yield_now();
                }
            }
        });

        producer.join().unwrap();
        consumer.join().unwrap();
        assert_eq!(rb.available_frames(), 0);
    }
}
