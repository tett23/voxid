use super::*;
use crate::backend::OwnedSharedRing;
use core::sync::atomic::{AtomicBool, AtomicU64};

/// A ring whose positions and samples are open to the test, with the reads and writes of
/// `ShmSlotRegion`.
struct Ring {
    header: SharedRingHeader,
    samples: Vec<AtomicU32>,
}

impl Ring {
    fn new(capacity: usize) -> Self {
        let mut samples = Vec::new();
        samples.resize_with(capacity * CHANNELS, || AtomicU32::new(0));
        let header = SharedRingHeader {
            magic: 0,
            version: 0,
            sample_rate_hz: SAMPLE_RATE_HZ,
            channels: crate::backend::CHANNELS,
            reserved: 0,
            active: AtomicBool::new(true),
            peer_alive: AtomicBool::new(true),
            write_pos: AtomicU64::new(0),
            read_pos: AtomicU64::new(0),
            xrun_count: AtomicU64::new(0),
        };
        Self { header, samples }
    }

    fn capacity(&self) -> u64 {
        (self.samples.len() / CHANNELS) as u64
    }

    fn positions(&self) -> (u64, u64) {
        let read_pos = self.header.read_pos.load(Ordering::Relaxed);
        (read_pos, self.header.write_pos.load(Ordering::Relaxed))
    }

    /// Only the positions, because copying 90 minutes of sound takes too long. Returns the frames
    /// that did not fit.
    fn write(&self, frames: u64) -> u64 {
        let (read_pos, write_pos) = self.positions();
        let count = frames.min(self.capacity() - (write_pos - read_pos));
        let end = write_pos + count;
        self.header.write_pos.store(end, Ordering::Release);
        frames - count
    }

    /// Returns the frames that are missing.
    fn read(&self, frames: u64) -> u64 {
        let (read_pos, write_pos) = self.positions();
        let count = frames.min(write_pos - read_pos);
        let end = read_pos + count;
        self.header.read_pos.store(end, Ordering::Release);
        frames - count
    }

    fn set(&self, position: u64, value: f32) {
        let base = (position % self.capacity()) as usize * CHANNELS;
        for sample in &self.samples[base..base + CHANNELS] {
            sample.store(value.to_bits(), Ordering::Relaxed);
        }
    }

    fn get(&self, position: u64) -> f32 {
        let base = (position % self.capacity()) as usize * CHANNELS;
        f32::from_bits(self.samples[base].load(Ordering::Relaxed))
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % limit
    }
}

const NANOS: u64 = 1_000_000_000;

/// Runs a daemon and a reader for `seconds`, in the order of their times, against a ring with the
/// overwriting and one without. The positions and the shortages must be the same all the time.
fn compare(drift_ppm: i64, pause_ms: u64, blocks: (u64, u64), jitter_us: u64, seconds: u64) {
    let context = format!("{drift_ppm} ppm, {pause_ms} ms, {blocks:?}, {jitter_us} us");
    let (new, old) = (Ring::new(8_192), Ring::new(8_192));
    let mut idle = VirtualOutputIdle::new(&new.header);
    let mut random = Random(drift_ppm.unsigned_abs() + pause_ms + blocks.1);
    // The reader opens the device after one second, with a full ring.
    let write_period = blocks.0 * NANOS / 48_000;
    let read_period = blocks.1 * NANOS * 1_000 / (48_000 * (1_000_000 + drift_ppm) as u64 / 1_000);
    let (mut writes, mut reads) = (0, 0);
    let (mut next_write, mut next_read) = (0, NANOS);
    let mut daemon_time = 0;
    let mut shortages = 0;
    while next_write.min(next_read) < seconds * NANOS {
        if next_write <= next_read {
            assert_eq!(new.write(blocks.0), old.write(blocks.0));
            idle.after_write(&new.header, &new.samples, blocks.0 as usize);
            writes += 1;
            // The daemon stops once a minute, and goes on without catching up.
            if pause_ms > 0 && writes % (60 * NANOS / write_period) == 0 {
                daemon_time += pause_ms * 1_000_000;
            }
            daemon_time += write_period;
            next_write = daemon_time + random.below(jitter_us + 1) * 1_000;
        } else {
            let missing = new.read(blocks.1);
            assert_eq!(missing, old.read(blocks.1), "{context}");
            shortages += u64::from(missing > 0);
            reads += 1;
            next_read = NANOS + reads * read_period + random.below(jitter_us + 1) * 1_000;
        }
        let (read_pos, write_pos) = new.positions();
        assert_eq!((read_pos, write_pos), old.positions(), "{context}");
        assert!(read_pos <= write_pos && write_pos <= read_pos + new.capacity());
    }
    // The pauses must matter, or they show nothing.
    assert!(pause_ms < 168 || shortages > 0, "{context}");
}

#[test]
fn adr0290_i4_i5_a3_positions_and_shortages_stay_as_they_were_for_90_minutes() {
    for drift_ppm in [0, 50, -50, 100, -100] {
        for pause_ms in [0, 41, 168] {
            compare(drift_ppm, pause_ms, (512, 512), 0, 90 * 60);
        }
    }
}

#[test]
fn adr0290_i4_i5_positions_stay_as_they_were_for_other_blocks_and_jitter() {
    for blocks in [(64, 512), (128, 480), (480, 128), (512, 1_024)] {
        for jitter_us in [0, 900, 5_000] {
            for pause_ms in [0, 41, 168] {
                compare(50, pause_ms, blocks, jitter_us, 5 * 60);
            }
        }
    }
}

#[test]
fn adr0290_i5_a_reader_that_pauses_for_190_ms_hears_all() {
    let ring = Ring::new(8_192);
    let mut idle = VirtualOutputIdle::new(&ring.header);
    for position in 0..8_192 {
        ring.set(position, 1.0);
    }
    assert_eq!(ring.write(8_192), 0);
    let blocks = 190 * 48 / 64;
    for _ in 0..blocks {
        let _ = ring.write(64);
        idle.after_write(&ring.header, &ring.samples, 64);
    }
    assert_eq!(ring.read(64), 0);
    for _ in 0..blocks {
        let _ = ring.write(64);
        idle.after_write(&ring.header, &ring.samples, 64);
    }
    assert!((64..8_192).all(|position| ring.get(position) == 1.0));
}

#[test]
fn adr0290_i6_i10_each_silence_covers_all_that_was_left() {
    let ring = Ring::new(8_192);
    let mut idle = VirtualOutputIdle::new(&ring.header);
    for round in 0..3 {
        // The callback may have another length each time.
        for frames in [512, 64, 128].repeat(60) {
            let (_, start) = ring.positions();
            let left = ring.write(frames);
            for position in start..start + frames - left {
                ring.set(position, 1.0);
            }
            let sounding = |ring: &Ring| {
                let (read_pos, write_pos) = ring.positions();
                (read_pos..write_pos)
                    .filter(|&position| ring.get(position) != 0.0)
                    .count()
            };
            let before = sounding(&ring);
            idle.after_write(&ring.header, &ring.samples, frames as usize);
            assert!(before - sounding(&ring) <= frames as usize);
        }
        let (read_pos, write_pos) = ring.positions();
        assert_eq!(write_pos - read_pos, 8_192);
        assert!(
            (read_pos..write_pos).all(|position| ring.get(position) == 0.0),
            "round {round}"
        );
        assert_eq!(ring.read(1_000), 0);
    }
}

/// One step of the daemon. A callback is `Write`, `Span`, then `Clear` for each frame. Observing
/// goes with `Write`, and publishing with the last `Clear`, because neither changes a sample or a
/// position.
#[derive(Clone, Copy)]
enum Daemon {
    Write,
    Span,
    Clear(u64),
}

const SHORT: u64 = 4;
const BLOCK: u64 = 2;
const OLD: f32 = 1.0;
const NEW: f32 = 2.0;

/// The daemon's callbacks and the reader's calls in the order of `order`, where a set bit is a step
/// of the reader. A read is: look at both positions, copy each frame, move `read_pos`.
fn run_order(order: u32, daemon: &[Daemon], reads: usize) {
    let length = daemon.len() + reads * (BLOCK as usize + 2);
    let ring = Ring::new(SHORT as usize);
    for position in 0..SHORT {
        ring.set(position, OLD);
    }
    assert_eq!(ring.write(SHORT), 0);
    let mut idle = VirtualOutputIdle::new(&ring.header);
    idle.unread_frames = AWAY_FRAMES - 1;
    let mut span = 0..0;
    let mut daemon = daemon.iter();
    let mut read_steps = 0..reads * (BLOCK as usize + 2);
    let mut seen = (0, 0);
    let mut copied = Vec::new();
    // What the reader may get, besides 0, and which positions have new sound.
    let mut new_from = u64::MAX;

    for step in 0..length {
        if order >> step & 1 == 1 {
            let part = read_steps.next().unwrap() % (BLOCK as usize + 2);
            if part == 0 {
                seen = ring.positions();
                copied.clear();
            } else if part <= BLOCK as usize {
                let position = seen.0 + part as u64 - 1;
                if position < seen.1 {
                    copied.push((position, ring.get(position)));
                }
            } else {
                for &(position, value) in &copied {
                    let is_right = if position >= new_from {
                        value == NEW
                    } else {
                        value == OLD || value == 0.0
                    };
                    assert!(is_right, "order {order:b}: {value} at {position}");
                }
                let end = seen.0 + copied.len() as u64;
                assert_eq!(ring.positions().0, seen.0, "only the reader moves it");
                ring.header.read_pos.store(end, Ordering::Release);
            }
        } else {
            match *daemon.next().unwrap() {
                Daemon::Write => {
                    let (_, start) = ring.positions();
                    let left = ring.write(BLOCK);
                    for position in start..start + BLOCK - left {
                        ring.set(position, NEW);
                        new_from = new_from.min(position);
                    }
                    idle.observe(&ring.header, SHORT as usize, BLOCK as usize);
                }
                Daemon::Span => {
                    span = idle
                        .next_span(&ring.header, BLOCK as usize)
                        .unwrap_or_default();
                }
                Daemon::Clear(index) => {
                    let position = span.start + index;
                    if position < span.end {
                        clear_frame(&ring.samples, position);
                    }
                    if index + 1 == BLOCK {
                        let before = ring.positions().1;
                        publish(&ring.header);
                        assert_eq!(ring.positions().1, before);
                    }
                }
            }
        }
        let (read_pos, write_pos) = ring.positions();
        assert!(read_pos <= write_pos && write_pos <= read_pos + SHORT);
        // No clearing reaches new sound.
        for position in new_from.max(read_pos)..write_pos {
            assert_eq!(ring.get(position), NEW, "order {order:b} at {position}");
        }
    }
}

#[test]
fn adr0290_i3_i4_i6_i11_every_order_of_clearing_reading_and_writing() {
    let callback = [
        Daemon::Write,
        Daemon::Span,
        Daemon::Clear(0),
        Daemon::Clear(1),
    ];
    // Two callbacks clear the ring. The third writes over the start of it, once two reads are done.
    let daemon = callback.repeat(3);
    let reads = 2;
    let read_steps = reads * (BLOCK as usize + 2);
    let length = daemon.len() + read_steps;
    let mut count = 0_u32;
    for order in 0..1_u32 << length {
        if order.count_ones() as usize == read_steps {
            run_order(order, &daemon, reads);
            count += 1;
        }
    }
    // 20 over 8.
    assert_eq!(count, 125_970);
}

#[test]
fn adr0290_i7_only_the_frames_from_before_are_silent() {
    let ring = OwnedSharedRing::new(8);
    let view = ring.as_view();
    assert_eq!(view.write_frames(&[OLD; 6]), 3);
    let stale = VirtualInputStale::new(view.header());
    assert_eq!(view.write_frames(&[NEW; 10]), 5);
    let mut heard = Vec::new();
    for _ in 0..4 {
        let read_pos = view.header().read_pos.load(Ordering::Relaxed);
        let mut samples = [0.0; 4];
        assert_eq!(view.read_frames(&mut samples), 2);
        stale.mute(read_pos, &mut samples);
        heard.extend(samples);
    }
    assert_eq!(heard[..6], [0.0; 6]);
    assert_eq!(heard[6..], [NEW; 10]);
}

#[test]
fn adr0290_i6_a_stream_that_was_not_called_for_200_ms_reads_silence() {
    let ring = OwnedSharedRing::new(64);
    let view = ring.as_view();
    let start = Instant::now();
    let mut reader = VirtualOutputReader::new(view.header(), start);
    let mut read_at = |ms: u64| {
        reader.called(view.header(), start + Duration::from_millis(ms));
        let read_pos = view.header().read_pos.load(Ordering::Relaxed);
        let mut samples = [0.0; 4];
        let _ = view.read_frames(&mut samples);
        reader.mute(read_pos, &mut samples);
        samples[0]
    };
    let _ = view.write_frames(&[OLD; 16]);
    assert_eq!(read_at(199), OLD);
    assert_eq!(read_at(398), OLD);
    // What is there after the pause is silent, also in the calls that follow.
    assert_eq!(read_at(598), 0.0);
    let _ = view.write_frames(&[NEW; 4]);
    assert_eq!(read_at(608), 0.0);
    assert_eq!(read_at(618), NEW);
}
