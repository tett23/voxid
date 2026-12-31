//! Preallocated lock-free SPSC command queue from control/UI threads to the audio thread.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{EngineCommand, EngineError};

/// Default preallocated capacity of [`EngineCommandQueue`].
pub const DEFAULT_COMMAND_QUEUE_CAPACITY: usize = 1024;

struct QueueInner {
    buffer: Box<[UnsafeCell<MaybeUninit<EngineCommand>>]>,
    capacity: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

// Safety: SPSC access guarantees only the producer writes `tail` and only the
// consumer reads `head`, synchronized via Acquire/Release on `head` and `tail`.
unsafe impl Sync for QueueInner {}
unsafe impl Send for QueueInner {}

impl Drop for QueueInner {
    fn drop(&mut self) {
        let mut head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Relaxed);
        while head != tail {
            // Safety: slots between `head` and `tail` were initialized by the producer.
            unsafe {
                (*self.buffer[head].get()).assume_init_drop();
            }
            head = (head + 1) % self.capacity;
        }
    }
}

/// Lock-free SPSC command queue factory.
pub struct EngineCommandQueue;

impl EngineCommandQueue {
    /// Allocates a fixed-capacity SPSC command queue and returns `(producer, consumer)`.
    #[must_use]
    #[allow(clippy::new_ret_no_self)]
    pub fn new(requested_capacity: usize) -> (EngineCommandProducer, EngineCommandConsumer) {
        let capacity = requested_capacity.max(1) + 1;
        let mut vec = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            vec.push(UnsafeCell::new(MaybeUninit::uninit()));
        }
        let inner = Arc::new(QueueInner {
            buffer: vec.into_boxed_slice(),
            capacity,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        });
        (
            EngineCommandProducer {
                inner: Arc::clone(&inner),
            },
            EngineCommandConsumer { inner },
        )
    }
}

/// Producer half of [`EngineCommandQueue`] (control/UI thread).
pub struct EngineCommandProducer {
    inner: Arc<QueueInner>,
}

impl EngineCommandProducer {
    /// Returns how many commands fit now. The consumer can only make it more.
    #[must_use]
    pub fn free(&self) -> usize {
        let capacity = self.inner.capacity;
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let head = self.inner.head.load(Ordering::Acquire);
        (head + capacity - tail - 1) % capacity
    }

    /// Whether the consumer has taken every command.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.free() + 1 == self.inner.capacity
    }

    /// Whether the consumer is gone, so that nobody will take a command out again.
    #[must_use]
    pub fn is_abandoned(&self) -> bool {
        Arc::strong_count(&self.inner) == 1
    }

    /// Pushes a command without blocking or allocating.
    ///
    /// Returns [`EngineError::CommandQueueFull`] when the queue is at capacity.
    pub fn push(&mut self, cmd: EngineCommand) -> Result<(), EngineError> {
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let next_tail = (tail + 1) % self.inner.capacity;
        let head = self.inner.head.load(Ordering::Acquire);
        if next_tail == head {
            return Err(EngineError::CommandQueueFull);
        }
        // Safety: `tail` is exclusively owned by the producer until `tail` is advanced.
        unsafe {
            (*self.inner.buffer[tail].get()).write(cmd);
        }
        self.inner.tail.store(next_tail, Ordering::Release);
        Ok(())
    }
}

/// Consumer half of [`EngineCommandQueue`] (audio thread).
pub struct EngineCommandConsumer {
    inner: Arc<QueueInner>,
}

impl EngineCommandConsumer {
    /// Pops the oldest queued command without blocking or allocating.
    pub fn pop(&mut self) -> Option<EngineCommand> {
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        // Safety: `head` was initialized by the producer before `tail` was stored with Release.
        let cmd = unsafe { (*self.inner.buffer[head].get()).assume_init_read() };
        let next_head = (head + 1) % self.inner.capacity;
        self.inner.head.store(next_head, Ordering::Release);
        Some(cmd)
    }

    /// Drains all currently queued commands in FIFO order.
    pub fn drain(&mut self, mut f: impl FnMut(EngineCommand)) {
        while let Some(cmd) = self.pop() {
            f(cmd);
        }
    }
}
