//! Per-daemon, user-scoped audio stream mapping (root ADRs 0262, 0266, 0267).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

mod mapping;
pub mod protocol;
pub use mapping::{DeckTable, INPUT_ID_BYTES, StreamKind, StreamRegion};

pub const FACE_FRAMES: usize = 96_000;
pub const MAX_STREAMS: usize = 32;
pub const STREAM_SHM_MAGIC: u32 = 0x5658_5354; // VXST
pub const STREAM_SHM_VERSION: u32 = 3;

/// Shared control words. The switch word packs face in bit 63 and position below it.
#[repr(C)]
pub struct StreamHeader {
    pub read_pos: AtomicU64,
    pub switch: AtomicU64,
    pub write_pos: [AtomicU64; 2],
    pub ack_switch: AtomicU64,
    pub idle: AtomicBool,
    pub underruns: AtomicU64,
    pub clipped_starts: AtomicU64,
    pub late_switches: AtomicU64,
}

impl Default for StreamHeader {
    fn default() -> Self {
        Self {
            read_pos: AtomicU64::new(0),
            switch: AtomicU64::new(0),
            write_pos: [AtomicU64::new(0), AtomicU64::new(0)],
            ack_switch: AtomicU64::new(0),
            idle: AtomicBool::new(true),
            underruns: AtomicU64::new(0),
            clipped_starts: AtomicU64::new(0),
            late_switches: AtomicU64::new(0),
        }
    }
}

/// Shared stream view. Each stereo frame occupies one atomic 64-bit slot.
pub struct Stream<'a> {
    pub header: &'a StreamHeader,
    frames: &'a [[AtomicU64; FACE_FRAMES]; 2],
}

impl Stream<'_> {
    #[must_use]
    pub const fn capacity(&self) -> usize {
        FACE_FRAMES
    }

    #[must_use]
    pub fn load_frame(&self, face: usize, position: u64) -> [f32; 2] {
        let bits =
            self.frames[face][(position % FACE_FRAMES as u64) as usize].load(Ordering::Relaxed);
        [
            f32::from_bits(bits as u32),
            f32::from_bits((bits >> 32) as u32),
        ]
    }

    pub fn store_frame(&self, face: usize, position: u64, frame: [f32; 2]) {
        let bits = u64::from(frame[0].to_bits()) | (u64::from(frame[1].to_bits()) << 32);
        self.frames[face][(position % FACE_FRAMES as u64) as usize].store(bits, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_roundtrip_and_epoch() {
        let writer = StreamRegion::create().unwrap();
        let reader = StreamRegion::open(writer.name(), writer.epoch()).unwrap();
        let a = writer.stream(0).unwrap();
        let b = reader.stream(0).unwrap();
        assert_eq!(a.capacity(), FACE_FRAMES);
        assert!(a.header.idle.load(Ordering::Acquire));
        a.store_frame(1, FACE_FRAMES as u64, [0.25, -0.5]);
        a.header.write_pos[1].store(1, Ordering::Release);
        assert_eq!(b.header.write_pos[1].load(Ordering::Acquire), 1);
        assert_eq!(b.load_frame(1, FACE_FRAMES as u64), [0.25, -0.5]);
        assert!(StreamRegion::open(writer.name(), writer.epoch() ^ 1).is_err());
        assert!(writer.stream(MAX_STREAMS).is_none());
        assert_eq!(reader.input_id(0), Some(String::new()));
        writer.set_input_id(0, "bgm-deck").unwrap();
        assert_eq!(reader.input_id(0).as_deref(), Some("bgm-deck"));
        writer.set_input_id(0, "").unwrap();
        assert_eq!(reader.input_id(0).as_deref(), Some(""));
        assert!(
            writer
                .set_input_id(0, &"x".repeat(mapping::INPUT_ID_BYTES + 1))
                .is_err()
        );
    }

    #[test]
    fn input_id_reader_never_returns_a_torn_value() {
        let region = std::sync::Arc::new(StreamRegion::create().unwrap());
        let long_a = "A".repeat(mapping::INPUT_ID_BYTES);
        let long_b = "B".repeat(mapping::INPUT_ID_BYTES);
        region.set_input_id(0, &long_a).unwrap();
        let writer = std::sync::Arc::clone(&region);
        let a = long_a.clone();
        let b = long_b.clone();
        let worker = std::thread::spawn(move || {
            for i in 0..500 {
                writer
                    .set_input_id(0, if i & 1 == 0 { &b } else { &a })
                    .unwrap();
            }
        });
        for _ in 0..1000 {
            let read = region.input_id(0);
            assert!(
                read.is_none()
                    || read.as_deref() == Some(&long_a)
                    || read.as_deref() == Some(&long_b)
            );
        }
        worker.join().unwrap();
    }

    #[test]
    fn input_id_table_batch_is_seen_as_one_generation() {
        let region = std::sync::Arc::new(StreamRegion::create().unwrap());
        let reader = StreamRegion::open(region.name(), region.epoch()).unwrap();
        let table = |tag: &str, kind, block_frames| {
            let mut table = DeckTable {
                streams: std::array::from_fn(|_| None),
                active_profile: Some(format!("{tag}-profile")),
                block_frames,
                sample_rate_hz: 48_000,
            };
            table.streams[0] = Some((format!("{tag}-a"), kind));
            table.streams[MAX_STREAMS - 1] = Some((format!("{tag}-b"), StreamKind::SeQueue));
            table
        };
        let old = table("old", StreamKind::BgmDeck, 128);
        let new = table("new", StreamKind::FoleyLoops, 512);
        region.replace_table(&old).unwrap();
        let writer = std::sync::Arc::clone(&region);
        let both = [old, new];
        let written = both.clone();
        let worker = std::thread::spawn(move || {
            for i in 0..500 {
                writer.replace_table(&written[1 - i % 2]).unwrap();
            }
        });
        for _ in 0..1000 {
            if let Some((_, table)) = reader.table() {
                assert!(both.contains(&table), "{table:?}");
            }
        }
        worker.join().unwrap();
        let before = region.table().unwrap();
        let mut invalid = both[0].clone();
        invalid.active_profile = Some("x".repeat(mapping::INPUT_ID_BYTES + 1));
        assert!(region.replace_table(&invalid).is_err());
        assert_eq!(region.table().unwrap(), before);
        invalid.active_profile = None;
        region.replace_table(&invalid).unwrap();
        assert_eq!(region.table().unwrap().1, invalid);
    }

    #[cfg(unix)]
    #[test]
    fn daemon_restart_unlinks_the_prior_epoch_name() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "voxid-stream-restart-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let first = StreamRegion::create_for_daemon(&dir).unwrap();
        let old_name = first.name().to_string();
        let old_epoch = first.epoch();
        let second = StreamRegion::create_for_daemon(&dir).unwrap();
        assert_ne!(second.epoch(), old_epoch);
        assert!(StreamRegion::open(&old_name, old_epoch).is_err());
        drop(second);
        drop(first);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn daemon_epoch_marker_replaces_symlink_without_following_it() {
        use std::os::unix::fs::symlink;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "voxid-stream-marker-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let sentinel = dir.join("sentinel");
        std::fs::write(&sentinel, b"keep").unwrap();
        let marker = dir.join("stream-shm-epoch");
        symlink(&sentinel, &marker).unwrap();
        let region = StreamRegion::create_for_daemon(&dir).unwrap();
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"keep");
        assert!(
            std::fs::symlink_metadata(&marker)
                .unwrap()
                .file_type()
                .is_file()
        );
        drop(region);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
