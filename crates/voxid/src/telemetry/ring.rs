//! Lock-free single-producer single-consumer (SPSC) ring buffer for
//! [`WaveformBucket`] telemetry from the audio thread to the UI thread.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::WaveformBucket;

struct RingInner {
    buffer: Box<[UnsafeCell<MaybeUninit<WaveformBucket>>]>,
    capacity: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

// Safety: SPSC access guarantees only the producer writes at `tail` and only
// the consumer reads at `head`, synchronized via Acquire/Release on `head` and `tail`.
unsafe impl Sync for RingInner {}
unsafe impl Send for RingInner {}

/// Lock-free SPSC ring buffer factory for [`WaveformBucket`] values.
pub struct WaveformRing;

impl WaveformRing {
    /// Allocates a fixed-capacity SPSC ring buffer and returns `(producer, consumer)`.
    ///
    /// At least `requested_capacity` items can be stored simultaneously without
    /// heap allocations during `push` or `pop`.
    #[must_use]
    #[allow(clippy::new_ret_no_self)]
    pub fn new(requested_capacity: usize) -> (WaveformProducer, WaveformConsumer) {
        let capacity = requested_capacity.max(1) + 1;
        let mut vec = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            vec.push(UnsafeCell::new(MaybeUninit::uninit()));
        }
        let inner = Arc::new(RingInner {
            buffer: vec.into_boxed_slice(),
            capacity,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        });
        (
            WaveformProducer {
                inner: Arc::clone(&inner),
            },
            WaveformConsumer { inner },
        )
    }
}

/// Producer half of the SPSC waveform ring buffer (used by the audio thread).
pub struct WaveformProducer {
    inner: Arc<RingInner>,
}

impl WaveformProducer {
    /// Pushes a [`WaveformBucket`] without blocking or allocating.
    ///
    /// Returns `false` if the ring buffer is full.
    pub fn push(&mut self, bucket: WaveformBucket) -> bool {
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let next_tail = (tail + 1) % self.inner.capacity;
        let head = self.inner.head.load(Ordering::Acquire);
        if next_tail == head {
            return false;
        }
        // Safety: `tail` is exclusively owned by the producer until `tail` is advanced.
        unsafe {
            (*self.inner.buffer[tail].get()).write(bucket);
        }
        self.inner.tail.store(next_tail, Ordering::Release);
        true
    }

    /// Alias for [`Self::push`] matching non-blocking SPSC naming.
    pub fn try_push(&mut self, bucket: WaveformBucket) -> bool {
        self.push(bucket)
    }
}

/// Consumer half of the SPSC waveform ring buffer (used by the UI thread).
pub struct WaveformConsumer {
    inner: Arc<RingInner>,
}

impl WaveformConsumer {
    /// Pops the oldest [`WaveformBucket`], or `None` if the ring is empty.
    pub fn pop(&mut self) -> Option<WaveformBucket> {
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        // Safety: `head` slot was initialized by the producer before `tail` was stored with Release.
        let bucket = unsafe { (*self.inner.buffer[head].get()).assume_init_read() };
        let next_head = (head + 1) % self.inner.capacity;
        self.inner.head.store(next_head, Ordering::Release);
        Some(bucket)
    }

    /// Drains all currently queued buckets into the provided callback.
    pub fn drain_into(&mut self, mut f: impl FnMut(WaveformBucket)) {
        while let Some(bucket) = self.pop() {
            f(bucket);
        }
    }
}
