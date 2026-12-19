//! Fixed-capacity span registry, thread-local call stack, and lock-free SPSC sample ring.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use super::alloc::{current_thread_kind, thread_alloc_bytes, thread_alloc_count};
use super::clock::now_ns;
use super::{SpanId, SpanMeta, SpanSample};

/// Maximum number of statically or dynamically registered span definitions.
pub const MAX_SPANS: usize = 256;

/// Maximum nested span call depth tracked per thread.
pub const MAX_CALL_DEPTH: usize = 32;

/// Default capacity of [`ProfilerSampleRing`] in samples.
pub const DEFAULT_SAMPLE_RING_CAPACITY: usize = 4096;

// Built-in span IDs for core engine and graph instrumentation.
pub const SPAN_ENGINE_PROCESS_BLOCK: SpanId = SpanId(1);
pub const SPAN_GRAPH_PROCESS_BLOCK: SpanId = SpanId(2);
pub const SPAN_GRAPH_STAGE1_COMMANDS: SpanId = SpanId(3);
pub const SPAN_GRAPH_STAGE2_INPUT: SpanId = SpanId(4);
pub const SPAN_GRAPH_STAGE3_CONVERSION: SpanId = SpanId(5);
pub const SPAN_GRAPH_STAGE4_MIXER: SpanId = SpanId(6);
pub const SPAN_GRAPH_STAGE5_OUTPUT: SpanId = SpanId(7);
pub const SPAN_GRAPH_STAGE6_METERING: SpanId = SpanId(8);
pub const SPAN_COMPILED_GRAPH_BLOCK: SpanId = SpanId(9);
pub const SPAN_COMPILED_NODE_INPUT: SpanId = SpanId(10);
pub const SPAN_COMPILED_NODE_OUTPUT: SpanId = SpanId(11);
pub const SPAN_COMPILED_NODE_GAIN_PAN: SpanId = SpanId(12);
pub const SPAN_COMPILED_NODE_DELAY: SpanId = SpanId(13);
pub const SPAN_COMPILED_NODE_SUM: SpanId = SpanId(14);
pub const SPAN_COMPILED_NODE_SPLITTER: SpanId = SpanId(15);
pub const SPAN_COMPILED_NODE_CONVERSION: SpanId = SpanId(16);
pub const SPAN_GUI_RENDER_FRAME: SpanId = SpanId(17);
pub const SPAN_GUI_TICK_WAVEFORM: SpanId = SpanId(18);
pub const SPAN_GUI_RENDER_NODE_EDITOR: SpanId = SpanId(19);
pub const SPAN_GUI_RENDER_WAVEFORM: SpanId = SpanId(20);
pub const SPAN_GUI_RENDER_EQ_PANEL: SpanId = SpanId(21);
pub const SPAN_GUI_RENDER_BGM_SE_DECK: SpanId = SpanId(22);
pub const SPAN_DSP_PARAMETRIC_EQ: SpanId = SpanId(23);
pub const SPAN_DSP_NOISE_SUPPRESSOR: SpanId = SpanId(24);
pub const SPAN_DSP_DUCKING: SpanId = SpanId(25);
pub const SPAN_DSP_VOICE_CONVERSION_STFT: SpanId = SpanId(26);
pub const SPAN_DSP_BGM_SE_DECK: SpanId = SpanId(27);
pub const SPAN_DSP_VOICE_ISOLATION: SpanId = SpanId(28);

/// Total number of reserved + built-in span IDs (`SpanId(0)` ..= `SpanId(28)`).
pub const SPAN_ID_COUNT: usize = 29;

static PROFILING_ENABLED: AtomicBool = AtomicBool::new(false);
static DROPPED_SAMPLES: AtomicU64 = AtomicU64::new(0);

const SLOT_EMPTY: u8 = 0;
const SLOT_WRITING: u8 = 1;
const SLOT_READY: u8 = 2;

struct SpanSlot {
    state: AtomicU8,
    meta: UnsafeCell<Option<SpanMeta>>,
}

// Safety: `state` transitions `EMPTY -> WRITING -> READY` via CAS/Release-Acquire.
unsafe impl Sync for SpanSlot {}

impl SpanSlot {
    const fn empty() -> Self {
        Self {
            state: AtomicU8::new(SLOT_EMPTY),
            meta: UnsafeCell::new(None),
        }
    }

    const fn builtin(id: SpanId, name: &'static str, category: &'static str) -> Self {
        Self {
            state: AtomicU8::new(SLOT_READY),
            meta: UnsafeCell::new(Some(SpanMeta { id, name, category })),
        }
    }
}

const fn init_span_table() -> [SpanSlot; MAX_SPANS] {
    let mut table = [const { SpanSlot::empty() }; MAX_SPANS];
    table[1] = SpanSlot::builtin(
        SPAN_ENGINE_PROCESS_BLOCK,
        "AudioEngineRuntime::process_block",
        "engine",
    );
    table[2] = SpanSlot::builtin(
        SPAN_GRAPH_PROCESS_BLOCK,
        "AudioGraph::process_block",
        "graph",
    );
    table[3] = SpanSlot::builtin(
        SPAN_GRAPH_STAGE1_COMMANDS,
        "AudioGraph::stage1_commands",
        "graph",
    );
    table[4] = SpanSlot::builtin(SPAN_GRAPH_STAGE2_INPUT, "AudioGraph::stage2_input", "graph");
    table[5] = SpanSlot::builtin(
        SPAN_GRAPH_STAGE3_CONVERSION,
        "AudioGraph::stage3_conversion",
        "graph",
    );
    table[6] = SpanSlot::builtin(SPAN_GRAPH_STAGE4_MIXER, "AudioGraph::stage4_mixer", "graph");
    table[7] = SpanSlot::builtin(
        SPAN_GRAPH_STAGE5_OUTPUT,
        "AudioGraph::stage5_output",
        "graph",
    );
    table[8] = SpanSlot::builtin(
        SPAN_GRAPH_STAGE6_METERING,
        "AudioGraph::stage6_metering",
        "graph",
    );
    table[9] = SpanSlot::builtin(
        SPAN_COMPILED_GRAPH_BLOCK,
        "CompiledAudioGraph::process_block",
        "compiled_graph",
    );
    table[10] = SpanSlot::builtin(SPAN_COMPILED_NODE_INPUT, "CompiledNode::Input", "node");
    table[11] = SpanSlot::builtin(SPAN_COMPILED_NODE_OUTPUT, "CompiledNode::Output", "node");
    table[12] = SpanSlot::builtin(SPAN_COMPILED_NODE_GAIN_PAN, "CompiledNode::GainPan", "node");
    table[13] = SpanSlot::builtin(SPAN_COMPILED_NODE_DELAY, "CompiledNode::Delay", "node");
    table[14] = SpanSlot::builtin(SPAN_COMPILED_NODE_SUM, "CompiledNode::Sum", "node");
    table[15] = SpanSlot::builtin(
        SPAN_COMPILED_NODE_SPLITTER,
        "CompiledNode::Splitter",
        "node",
    );
    table[16] = SpanSlot::builtin(
        SPAN_COMPILED_NODE_CONVERSION,
        "CompiledNode::Conversion",
        "node",
    );
    table[17] = SpanSlot::builtin(SPAN_GUI_RENDER_FRAME, "VoxidApp::render", "gui");
    table[18] = SpanSlot::builtin(SPAN_GUI_TICK_WAVEFORM, "VoxidApp::tick_waveform", "gui");
    table[19] = SpanSlot::builtin(
        SPAN_GUI_RENDER_NODE_EDITOR,
        "VoxidApp::render_node_editor",
        "gui",
    );
    table[20] = SpanSlot::builtin(
        SPAN_GUI_RENDER_WAVEFORM,
        "VoxidApp::render_waveform_track",
        "gui",
    );
    table[21] = SpanSlot::builtin(SPAN_GUI_RENDER_EQ_PANEL, "VoxidApp::render_eq_panel", "gui");
    table[22] = SpanSlot::builtin(
        SPAN_GUI_RENDER_BGM_SE_DECK,
        "VoxidApp::render_bgm_se_deck",
        "gui",
    );
    table[23] = SpanSlot::builtin(SPAN_DSP_PARAMETRIC_EQ, "DSP::ParametricEq", "dsp");
    table[24] = SpanSlot::builtin(SPAN_DSP_NOISE_SUPPRESSOR, "DSP::NoiseSuppressor", "dsp");
    table[25] = SpanSlot::builtin(SPAN_DSP_DUCKING, "DSP::SidechainDucking", "dsp");
    table[26] = SpanSlot::builtin(
        SPAN_DSP_VOICE_CONVERSION_STFT,
        "DSP::VoiceConversionStft",
        "dsp",
    );
    table[27] = SpanSlot::builtin(SPAN_DSP_BGM_SE_DECK, "DSP::BgmSeDeck", "dsp");
    table[28] = SpanSlot::builtin(SPAN_DSP_VOICE_ISOLATION, "DSP::VoiceIsolation", "dsp");
    table
}

static SPAN_TABLE: [SpanSlot; MAX_SPANS] = init_span_table();

/// Registers a span definition in the fixed-size span table (`MAX_SPANS = 256`).
///
/// Returns `None` if `meta.id.0 as usize >= MAX_SPANS`.
pub fn register_span(meta: SpanMeta) -> Option<SpanId> {
    let idx = meta.id.0 as usize;
    if idx >= MAX_SPANS {
        return None;
    }
    let slot = &SPAN_TABLE[idx];
    if slot
        .state
        .compare_exchange(
            SLOT_EMPTY,
            SLOT_WRITING,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        // Safety: exclusive writer after winning CAS `EMPTY -> WRITING`.
        unsafe {
            *slot.meta.get() = Some(meta);
        }
        slot.state.store(SLOT_READY, Ordering::Release);
    }
    Some(meta.id)
}

/// Looks up span metadata by [`SpanId`] without blocking or allocating.
#[must_use]
pub fn lookup_span(id: SpanId) -> Option<SpanMeta> {
    let slot = SPAN_TABLE.get(id.0 as usize)?;
    if slot.state.load(Ordering::Acquire) == SLOT_READY {
        // Safety: `SLOT_READY` guarantees immutable initialization is complete.
        unsafe { *slot.meta.get() }
    } else {
        None
    }
}

/// Enables or disables runtime profiler sampling.
pub fn set_enabled(enabled: bool) {
    PROFILING_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Returns whether runtime profiler sampling is currently enabled.
#[must_use]
pub fn is_enabled() -> bool {
    PROFILING_ENABLED.load(Ordering::Relaxed)
}

/// Returns the total number of samples dropped due to depth or ring overflow.
#[must_use]
pub fn dropped_samples() -> u64 {
    DROPPED_SAMPLES.load(Ordering::Relaxed)
}

/// Resets the dropped-samples counter to zero.
pub fn reset_dropped_samples() {
    DROPPED_SAMPLES.store(0, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// Preallocated SPSC sample ring (public API)
// ---------------------------------------------------------------------------

struct RingInner {
    buffer: Box<[UnsafeCell<MaybeUninit<SpanSample>>]>,
    capacity: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

// Safety: SPSC guarantees only the producer writes `tail` and only the consumer
// reads `head`, synchronized via Acquire/Release.
unsafe impl Sync for RingInner {}
unsafe impl Send for RingInner {}

/// Preallocated lock-free SPSC sample ring factory.
pub struct ProfilerSampleRing;

impl ProfilerSampleRing {
    /// Allocates a fixed-capacity SPSC sample ring and returns `(producer, consumer)`.
    #[must_use]
    #[allow(clippy::new_ret_no_self)]
    pub fn new(requested_capacity: usize) -> (ProfilerSampleProducer, ProfilerSampleConsumer) {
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
            ProfilerSampleProducer {
                inner: Arc::clone(&inner),
            },
            ProfilerSampleConsumer { inner },
        )
    }
}

/// Producer half of [`ProfilerSampleRing`].
pub struct ProfilerSampleProducer {
    inner: Arc<RingInner>,
}

impl ProfilerSampleProducer {
    /// Pushes a [`SpanSample`] without blocking or allocating. Returns `false` when full.
    pub fn push(&mut self, sample: SpanSample) -> bool {
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let next_tail = (tail + 1) % self.inner.capacity;
        let head = self.inner.head.load(Ordering::Acquire);
        if next_tail == head {
            return false;
        }
        // Safety: `tail` slot is exclusively owned by the producer until `tail` advances.
        unsafe {
            (*self.inner.buffer[tail].get()).write(sample);
        }
        self.inner.tail.store(next_tail, Ordering::Release);
        true
    }
}

/// Consumer half of [`ProfilerSampleRing`].
pub struct ProfilerSampleConsumer {
    inner: Arc<RingInner>,
}

impl ProfilerSampleConsumer {
    /// Pops the oldest [`SpanSample`], or `None` when empty.
    pub fn pop(&mut self) -> Option<SpanSample> {
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        // Safety: `head` slot was initialized by the producer before `tail` was stored with Release.
        let sample = unsafe { (*self.inner.buffer[head].get()).assume_init_read() };
        let next_head = (head + 1) % self.inner.capacity;
        self.inner.head.store(next_head, Ordering::Release);
        Some(sample)
    }
}

// ---------------------------------------------------------------------------
// Static zero-allocation global ring for `profile_scope!` / `enter_span`
// ---------------------------------------------------------------------------

const GLOBAL_RING_SLOTS: usize = DEFAULT_SAMPLE_RING_CAPACITY + 1;

struct StaticSampleRing {
    buffer: [UnsafeCell<MaybeUninit<SpanSample>>; GLOBAL_RING_SLOTS],
    head: AtomicUsize,
    tail: AtomicUsize,
}

// Safety: lock-free single-slot atomic reservation or SPSC/MPMC-safe via head/tail.
// Audio thread is the primary producer; control thread drains from `head`.
unsafe impl Sync for StaticSampleRing {}

impl StaticSampleRing {
    const fn new() -> Self {
        Self {
            buffer: [const { UnsafeCell::new(MaybeUninit::uninit()) }; GLOBAL_RING_SLOTS],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn push(&self, sample: SpanSample) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let next_tail = (tail + 1) % GLOBAL_RING_SLOTS;
        let head = self.head.load(Ordering::Acquire);
        if next_tail == head {
            return false;
        }
        // Safety: slot at `tail` is free while `next_tail != head`.
        unsafe {
            (*self.buffer[tail].get()).write(sample);
        }
        self.tail.store(next_tail, Ordering::Release);
        true
    }

    fn pop(&self) -> Option<SpanSample> {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        // Safety: slot at `head` was written before `tail` advanced with Release.
        let sample = unsafe { (*self.buffer[head].get()).assume_init_read() };
        let next_head = (head + 1) % GLOBAL_RING_SLOTS;
        self.head.store(next_head, Ordering::Release);
        Some(sample)
    }

    fn clear(&self) {
        while self.pop().is_some() {}
    }
}

static GLOBAL_SAMPLE_RING: StaticSampleRing = StaticSampleRing::new();
static UI_SAMPLE_RING: StaticSampleRing = StaticSampleRing::new();

/// Pops one [`SpanSample`] from the global or UI profiler sample ring.
#[must_use]
pub fn pop_global_sample() -> Option<SpanSample> {
    GLOBAL_SAMPLE_RING.pop().or_else(|| UI_SAMPLE_RING.pop())
}

/// Clears all pending samples in the global and UI sample rings and resets dropped counter.
pub fn clear_global_samples() {
    GLOBAL_SAMPLE_RING.clear();
    UI_SAMPLE_RING.clear();
    reset_dropped_samples();
}

// ---------------------------------------------------------------------------
// Thread-local fixed-depth call stack & RAII span guard
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct CallFrame {
    span_id: SpanId,
    start_ns: u64,
    child_ns: u64,
    start_alloc_count: usize,
    start_alloc_bytes: u64,
}

impl CallFrame {
    const fn empty() -> Self {
        Self {
            span_id: SpanId(0),
            start_ns: 0,
            child_ns: 0,
            start_alloc_count: 0,
            start_alloc_bytes: 0,
        }
    }
}

struct CallStack {
    frames: [CallFrame; MAX_CALL_DEPTH],
    depth: usize,
}

impl CallStack {
    const fn new() -> Self {
        Self {
            frames: [CallFrame::empty(); MAX_CALL_DEPTH],
            depth: 0,
        }
    }
}

thread_local! {
    static CALL_STACK: UnsafeCell<CallStack> = const { UnsafeCell::new(CallStack::new()) };
}

/// RAII guard for an active profiler span.
pub struct ProfileScopeGuard {
    active: bool,
}

/// Enters a profiler span on the current thread.
///
/// When `profiling` feature is disabled or runtime profiling is off, returns an
/// inactive guard without allocating or locking.
#[inline]
#[must_use]
pub fn enter_span(span_id: SpanId) -> ProfileScopeGuard {
    #[cfg(not(feature = "profiling"))]
    {
        let _ = span_id;
        ProfileScopeGuard { active: false }
    }

    #[cfg(feature = "profiling")]
    {
        if !is_enabled() {
            return ProfileScopeGuard { active: false };
        }
        let start_ns = now_ns();
        let start_alloc_count = thread_alloc_count();
        let start_alloc_bytes = thread_alloc_bytes();

        let pushed = CALL_STACK
            .try_with(|cell| {
                // Safety: `CALL_STACK` is thread-local and only mutated on the owning thread.
                let stack = unsafe { &mut *cell.get() };
                if stack.depth >= MAX_CALL_DEPTH {
                    return false;
                }
                stack.frames[stack.depth] = CallFrame {
                    span_id,
                    start_ns,
                    child_ns: 0,
                    start_alloc_count,
                    start_alloc_bytes,
                };
                stack.depth += 1;
                true
            })
            .unwrap_or(false);

        if !pushed {
            DROPPED_SAMPLES.fetch_add(1, Ordering::Relaxed);
        }
        ProfileScopeGuard { active: pushed }
    }
}

impl Drop for ProfileScopeGuard {
    #[inline]
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let end_ns = now_ns();
        let end_alloc_count = thread_alloc_count();
        let end_alloc_bytes = thread_alloc_bytes();

        let popped = CALL_STACK
            .try_with(|cell| {
                // Safety: `CALL_STACK` is thread-local and only mutated on the owning thread.
                let stack = unsafe { &mut *cell.get() };
                if stack.depth == 0 {
                    return None;
                }
                stack.depth -= 1;
                let frame = stack.frames[stack.depth];
                let duration_ns = end_ns.saturating_sub(frame.start_ns);
                if stack.depth > 0 {
                    stack.frames[stack.depth - 1].child_ns = stack.frames[stack.depth - 1]
                        .child_ns
                        .saturating_add(duration_ns);
                }
                Some((frame, duration_ns))
            })
            .ok()
            .flatten();

        if let Some((frame, duration_ns)) = popped {
            let self_ns = duration_ns.saturating_sub(frame.child_ns);
            let thread_kind = current_thread_kind();
            let sample = SpanSample {
                span_id: frame.span_id,
                thread_kind,
                start_ns: frame.start_ns,
                duration_ns,
                self_ns,
                alloc_count: end_alloc_count.saturating_sub(frame.start_alloc_count) as u32,
                alloc_bytes: end_alloc_bytes.saturating_sub(frame.start_alloc_bytes),
            };
            let pushed = if thread_kind == super::ThreadKind::Ui {
                UI_SAMPLE_RING.push(sample)
            } else {
                GLOBAL_SAMPLE_RING.push(sample)
            };
            if !pushed {
                DROPPED_SAMPLES.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}
