//! Tests for root ADR 0262 `I4` to `I8` and `A3` on the writing side. Reader and writer advance in
//! steps that the test chooses.

use std::sync::Arc;

use super::*;
use crate::config::{
    AudioTrackConfig, BgmTransitionMode, FoleyPlaybackMode, InputDevice, InputSourceKind,
    MixerSend, OutputDevice, SeButtonConfig, SeQueueConfig, SendTap, VoxidConfig,
};
use crate::engine::{AudioEngineRuntime, AudioGraph, BgmPlaybackPhase, RuntimeMode};
use crate::file_source::DecodedAudioClip;
use crate::player::sound::{ItemKey, TrackItem};
use crate::stream_shm::protocol::{FADE_FRAMES, ReadState};
use crate::stream_shm::{StreamKind, StreamRegion};

const BLOCK: usize = 512;

/// Every sample tells its clip and place.
fn clip(tag: u32, frames: usize) -> DecodedAudioClip {
    let sample = |n: usize| (tag * 100_000 + n as u32 + 1) as f32 / 4_194_304.0;
    DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: (0..frames).map(|n| [sample(n), -sample(n)]).collect(),
    }
}

fn key(id: &str) -> ItemKey {
    ItemKey {
        id: id.to_string(),
        path: format!("/{id}.wav"),
    }
}

fn track(id: &str, clip: Option<DecodedAudioClip>) -> TrackItem {
    TrackItem {
        key: key(id),
        playback_mode: FoleyPlaybackMode::Loop,
        clip,
    }
}

fn enqueue(id: &str, clip: &DecodedAudioClip) -> SoundOp {
    SoundOp::SeEnqueue {
        key: key(id),
        clip: clip.clone(),
    }
}

fn play(id: &str, playing: bool) -> SoundOp {
    SoundOp::FoleyPlay {
        track_id: id.to_string(),
        playing,
    }
}

fn pads(ids: &[&str]) -> SoundOp {
    SoundOp::SetPads {
        pads: ids.iter().map(|id| key(id)).collect(),
        capacity: 2,
    }
}

struct Rig {
    region: StreamRegion,
    writer: StreamWriter,
    state: ReadState,
}

impl Rig {
    fn new(kind: StreamKind) -> Self {
        let region = StreamRegion::create().unwrap();
        let mut sound = Sound::new(kind, 48_000);
        sound.apply(&pads(&[]));
        let writer = StreamWriter::new(sound, &region.stream(0).unwrap());
        Self {
            region,
            writer,
            state: ReadState::default(),
        }
    }

    fn step(&mut self) {
        let stream = self.region.stream(0).unwrap();
        while self.writer.step(&stream, BLOCK as u32).unwrap() {}
    }

    /// Reads `count` blocks and lets the writer work after each.
    fn read(&mut self, count: usize) -> Vec<StereoFrame> {
        let mut all = Vec::new();
        for _ in 0..count {
            let mut block = [[0.0; 2]; BLOCK];
            let stream = self.region.stream(0).unwrap();
            stream.read_block(&mut block, &mut self.state);
            all.extend(block);
            self.step();
        }
        all
    }

    fn do_now(&mut self, op: SoundOp) {
        self.writer.push(op);
        self.step();
        assert!(self.writer.is_settled());
    }

    fn header(&self, counter: fn(&crate::stream_shm::StreamHeader) -> u64) -> u64 {
        counter(self.region.stream(0).unwrap().header)
    }

    fn is_idle(&self) -> bool {
        self.region
            .stream(0)
            .unwrap()
            .header
            .idle
            .load(Ordering::Acquire)
    }

    fn assert_no_loss(&self) {
        assert_eq!(self.header(|h| h.underruns.load(Ordering::Relaxed)), 0);
        assert_eq!(self.header(|h| h.clipped_starts.load(Ordering::Relaxed)), 0);
    }
}

#[test]
fn adr0262_i7_queue_plays_in_order_without_gaps() {
    let mut rig = Rig::new(StreamKind::SeQueue);
    let clips = [clip(1, 700), clip(2, 1_000), clip(3, 300), clip(4, 100)];
    // One plays, two wait, and the last one finds the queue full.
    for (n, clip) in clips.iter().enumerate() {
        rig.writer.push(enqueue(&n.to_string(), clip));
    }
    rig.step();
    assert_eq!(
        rig.writer.status(),
        SoundStatus::Se {
            active: 1,
            queued: 2,
            rejected: 1
        }
    );
    let heard = rig.read(6);
    let expected: Vec<_> = clips[..3]
        .iter()
        .flat_map(|clip| clip.frames.iter().copied())
        .collect();
    // The daemon fades a stream in that was silent.
    assert_eq!(heard[FADE_FRAMES..2_000], expected[FADE_FRAMES..]);
    assert!(heard[2_000..].iter().all(|frame| *frame == [0.0; 2]));
    rig.assert_no_loss();
    assert!(rig.is_idle());
}

/// Frames that `read` gives, a block at a time, before the loud loop is in them.
fn frames_until_heard(
    writer: &mut StreamWriter,
    read: &mut impl FnMut(&mut StreamWriter) -> Vec<StereoFrame>,
    block: u32,
) -> u64 {
    let mut frames = 0;
    loop {
        let out = read(writer);
        if let Some(place) = out.iter().position(|frame| frame[0] > 0.4) {
            return frames + place as u64;
        }
        frames += u64::from(block);
        assert!(frames < 100_000);
    }
}

#[test]
fn adr0262_a3_operation_is_read_within_its_bound() {
    for block in [64_u32, 128, 512, 4_096] {
        let region = StreamRegion::create().unwrap();
        let stream = region.stream(0).unwrap();
        let mut writer = StreamWriter::new(Sound::new(StreamKind::FoleyLoops, 48_000), &stream);
        let quiet = clip(1, 48_000);
        let marked = DecodedAudioClip {
            sample_rate_hz: 48_000,
            frames: vec![[0.5; 2]; 48_000].into(),
        };
        writer.push(SoundOp::SetTracks(vec![
            track("bed", Some(quiet)),
            track("mark", Some(marked)),
        ]));
        writer.push(play("bed", true));
        let mut state = ReadState::default();
        let mut read = |writer: &mut StreamWriter| {
            let mut out = vec![[0.0; 2]; block as usize];
            stream.read_block(&mut out, &mut state);
            while writer.step(&stream, block).unwrap() {}
            out
        };
        while writer.step(&stream, block).unwrap() {}
        for _ in 0..20 {
            read(&mut writer);
        }
        let bound = switch_margin(block) + 240 + u64::from(block);
        writer.push(play("mark", true));
        writer.step(&stream, block).unwrap();
        assert!(
            frames_until_heard(&mut writer, &mut read, block) <= bound,
            "block {block}"
        );

        // Two operations in a row: the second waits for the switch of the first.
        writer.push(play("mark", false));
        writer.step(&stream, block).unwrap();
        writer.push(play("mark", true));
        writer.step(&stream, block).unwrap();
        assert!(!writer.is_settled());
        let mut frames = 0;
        while !writer.is_settled() {
            read(&mut writer);
            frames += u64::from(block);
        }
        frames += frames_until_heard(&mut writer, &mut read, block);
        assert!(frames <= 2 * bound, "block {block}: {frames}");
        assert_eq!(stream.header.underruns.load(Ordering::Relaxed), 0);
        assert_eq!(stream.header.clipped_starts.load(Ordering::Relaxed), 0);
    }
}

#[test]
fn adr0262_i6_other_loops_do_not_move_a_loop() {
    let mut rig = Rig::new(StreamKind::FoleyLoops);
    let (bed, other) = (clip(1, 5_000), clip(2, 777));
    let tracks = || {
        vec![
            track("bed", Some(bed.clone())),
            track("other", Some(other.clone())),
        ]
    };
    rig.do_now(SoundOp::SetTracks(tracks()));
    rig.do_now(play("bed", true));
    let mut heard = rig.read(4);
    rig.do_now(play("other", true));
    heard.extend(rig.read(4));
    rig.do_now(play("other", false));
    // A file that has been read does not disturb the loop either.
    let mut more = tracks();
    more.push(track("late", None));
    let switch = rig.header(|h| h.switch.load(Ordering::Acquire));
    heard.extend(rig.read(4));
    rig.do_now(SoundOp::SetTracks(more.clone()));
    more[2].clip = Some(clip(3, 10));
    rig.do_now(SoundOp::SetTracks(more));
    assert_eq!(rig.header(|h| h.switch.load(Ordering::Acquire)), switch);
    heard.extend(rig.read(200));

    let bed_at = |n: usize| bed.frames[n % 5_000][0];
    let start = (0..heard.len())
        .find(|&n| heard[n][0] != bed_at(n) && n >= FADE_FRAMES)
        .expect("the other loop is heard");
    let end = (start..heard.len())
        .find(|&n| heard[n][0] == bed_at(n))
        .expect("the other loop ends");
    for (n, frame) in heard.iter().enumerate().skip(FADE_FRAMES) {
        let other_part = if (start..end).contains(&n) {
            other.frames[(n - start) % 777][0]
        } else {
            0.0
        };
        assert_eq!(frame[0], bed_at(n) + other_part, "frame {n}");
    }
    rig.assert_no_loss();
}

#[test]
fn adr0262_i8_stalled_player_leaves_silence_and_recovers() {
    let mut rig = Rig::new(StreamKind::FoleyLoops);
    let bed = clip(1, 10_000);
    rig.do_now(SoundOp::SetTracks(vec![track("bed", Some(bed.clone()))]));
    rig.do_now(play("bed", true));
    rig.read(10);
    // No step for more than the two seconds that are written.
    let mut heard = Vec::new();
    for _ in 0..200 {
        let mut block = [[1.0; 2]; BLOCK];
        let stream = rig.region.stream(0).unwrap();
        stream.read_block(&mut block, &mut rig.state);
        heard.extend(block);
    }
    assert_eq!(heard.last(), Some(&[0.0; 2]));
    let stream = rig.region.stream(0).unwrap();
    let read_pos = stream.header.read_pos.load(Ordering::Acquire);
    assert_eq!(read_pos, written_end(&stream));
    rig.step();
    let after = rig.read(4);
    let expected = |n: usize| bed.frames[(read_pos as usize + n) % 10_000];
    for (n, frame) in after.iter().enumerate().skip(FADE_FRAMES) {
        assert_eq!(*frame, expected(n), "nothing is skipped");
    }
}

#[test]
fn adr0262_new_player_finishes_what_the_old_one_wrote() {
    let mut rig = Rig::new(StreamKind::FoleyLoops);
    let bed = clip(1, 10_000);
    rig.do_now(SoundOp::SetTracks(vec![track("bed", Some(bed.clone()))]));
    rig.do_now(play("bed", true));
    rig.read(10);

    // The old player is gone. The new one knows its tracks but plays nothing by itself.
    let sound = Sound::new(StreamKind::FoleyLoops, 48_000);
    rig.writer = StreamWriter::new(sound, &rig.region.stream(0).unwrap());
    rig.do_now(SoundOp::SetTracks(vec![track("bed", Some(bed.clone()))]));
    let heard = rig.read(220);
    for (n, frame) in heard.iter().enumerate().take(90_000) {
        assert_eq!(*frame, bed.frames[(n + 10 * BLOCK) % 10_000]);
    }
    assert_eq!(heard.last(), Some(&[0.0; 2]));
    assert!(rig.is_idle());

    // It can start again, and from the beginning.
    rig.do_now(play("bed", true));
    let heard = rig.read(3);
    assert_eq!(heard[FADE_FRAMES..], bed.frames[FADE_FRAMES..3 * BLOCK]);
}

/// The daemon stopped reading before it reached the last switch, because the input was removed.
#[test]
fn adr0262_stream_given_up_before_a_switch_plays_again() {
    let mut rig = Rig::new(StreamKind::FoleyLoops);
    let (old, new) = (clip(1, 10_000), clip(2, 10_000));
    let tracks = || {
        SoundOp::SetTracks(vec![
            track("old", Some(old.clone())),
            track("new", Some(new.clone())),
        ])
    };
    rig.do_now(tracks());
    rig.do_now(play("old", true));
    rig.read(10);
    rig.do_now(play("old", false));
    rig.region.stream(0).unwrap().mark_idle();

    let sound = Sound::new(StreamKind::FoleyLoops, 48_000);
    rig.writer = StreamWriter::new(sound, &rig.region.stream(0).unwrap());
    rig.writer.push(tracks());
    rig.writer.push(play("new", true));
    rig.step();
    let heard = rig.read(10);
    assert!(rig.writer.is_settled());
    let start = heard.iter().position(|frame| *frame != [0.0; 2]).unwrap();
    // The silence before it is the pause of the old switch, not a gap.
    assert_eq!(heard[start..], new.frames[..heard.len() - start]);
    rig.assert_no_loss();
}

/// Asking again for what plays already is not worth a switch.
#[test]
fn adr0262_repeated_request_makes_no_switch() {
    let mut rig = Rig::new(StreamKind::FoleyLoops);
    rig.do_now(SoundOp::SetTracks(vec![track("bed", Some(clip(1, 5_000)))]));
    rig.do_now(play("bed", true));
    rig.read(4);
    let switch = rig.header(|h| h.switch.load(Ordering::Acquire));
    rig.do_now(play("bed", true));
    rig.do_now(play("nobody", false));
    assert_eq!(rig.header(|h| h.switch.load(Ordering::Acquire)), switch);
}

#[test]
fn adr0252_i4_removed_items_stop_and_the_others_go_on() {
    let mut rig = Rig::new(StreamKind::BgmDeck);
    let (a, b) = (clip(1, 30_000), clip(2, 30_000));
    let start = |id: &str| SoundOp::BgmPlay {
        track_id: Some(id.to_string()),
        mode: BgmTransitionMode::Instant,
        fade_seconds: 1.0,
    };
    rig.do_now(SoundOp::SetTracks(vec![
        track("a", Some(a.clone())),
        track("b", Some(b.clone())),
    ]));
    rig.do_now(start("b"));
    rig.read(5);
    // Another profile has `b` at another place and no `a`.
    rig.do_now(SoundOp::SetTracks(vec![track("b", Some(b.clone()))]));
    let heard = rig.read(5);
    assert_eq!(heard, b.frames[5 * BLOCK..10 * BLOCK]);
    let playing = |id: &str| SoundStatus::Bgm {
        phase: BgmPlaybackPhase::Playing,
        track_id: Some(id.to_string()),
    };
    assert_eq!(rig.writer.status(), playing("b"));
    rig.do_now(SoundOp::SetTracks(vec![track("a", Some(a))]));
    rig.read(8);
    assert!(rig.read(1).iter().all(|frame| *frame == [0.0; 2]));

    // The same id with another file is another track.
    rig.do_now(start("a"));
    rig.read(5);
    let mut other = track("a", Some(b));
    other.key.path = "/elsewhere.wav".to_string();
    rig.do_now(SoundOp::SetTracks(vec![other]));
    rig.read(8);
    assert!(rig.read(1).iter().all(|frame| *frame == [0.0; 2]));

    let mut rig = Rig::new(StreamKind::SeQueue);
    let long = clip(3, 40_000);
    rig.writer.push(enqueue("x", &long));
    rig.writer.push(enqueue("y", &long));
    rig.step();
    rig.read(2);
    rig.do_now(pads(&["y"]));
    rig.read(8);
    assert_eq!(
        rig.writer.status(),
        SoundStatus::Se {
            active: 1,
            queued: 0,
            rejected: 0
        }
    );
    rig.do_now(pads(&[]));
    rig.read(8);
    assert!(rig.is_idle());
}

/// A configuration with one deck of each kind, routed to one output.
fn deck_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = BLOCK as u32;
    cfg.outputs.push(OutputDevice::new("out", "Output"));
    for (id, kind) in [
        ("bgm", InputSourceKind::BgmDeck),
        ("foley", InputSourceKind::FoleyLoops),
        ("pads", InputSourceKind::SeQueue),
    ] {
        let mut input = InputDevice::new(id, id);
        input.source_kind = kind;
        cfg.inputs.push(input);
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "out".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }
    let track = |id: &str| AudioTrackConfig {
        id: id.to_string(),
        name: id.to_string(),
        path: format!("/{id}.wav"),
        playback_mode: FoleyPlaybackMode::Loop,
    };
    cfg.bgm_deck.tracks = vec![track("a"), track("b")];
    cfg.foley_loops.tracks = vec![track("rain"), track("wind")];
    cfg.se_queues.push(SeQueueConfig {
        id: "pads".to_string(),
        name: "Pads".to_string(),
        max_queue_len: 4,
    });
    for id in ["x", "y"] {
        cfg.se_buttons.push(SeButtonConfig {
            id: id.to_string(),
            label: id.to_string(),
            queue_id: "pads".to_string(),
            asset_path: format!("/{id}.wav"),
            shortcut: None,
        });
    }
    cfg
}

/// Clips of `deck_config` by their files.
struct Files;

impl crate::file_source::AudioFileDecoder for Files {
    fn decode_stereo_48khz(
        &self,
        path: &std::path::Path,
    ) -> Result<DecodedAudioClip, crate::engine::EngineError> {
        Ok(match path.to_str().unwrap() {
            "/a.wav" => clip(1, 9_000),
            "/b.wav" => clip(2, 7_000),
            "/rain.wav" => clip(3, 5_000),
            "/wind.wav" => clip(4, 3_333),
            "/x.wav" => clip(5, 2_500),
            _ => clip(6, 1_234),
        })
    }

    fn decode_bytes(
        &self,
        _bytes: &[u8],
        _format_hint: Option<crate::file_source::AudioFormat>,
    ) -> Result<DecodedAudioClip, crate::engine::EngineError> {
        unreachable!("the test has no bytes")
    }
}

fn block_of(graph: &mut AudioGraph) -> Vec<StereoFrame> {
    let mut out = vec![[0.0; 2]; BLOCK];
    let mut monitor = vec![[0.0; 2]; BLOCK];
    graph.process_block(&[], &mut [&mut out], &mut monitor, BLOCK);
    out
}

/// The same operations on the decks of the daemon and on the player give the same samples at the
/// output, and the streams add nothing to the latency of the graph.
#[test]
fn adr0262_i4_streams_sound_like_the_decks_of_the_daemon() {
    let run = |ops: &[(StreamKind, SoundOp)], act: &dyn Fn(&mut AudioEngineRuntime)| {
        let cfg = deck_config();
        let new = || {
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap()
        };
        let mut decks = new();
        let mut graph = decks.take_graph().unwrap();
        // Loading sends a command for each clip.
        assert!(decks.load_file_sources(&Files).is_empty());
        block_of(&mut graph);
        act(&mut decks);

        let mut daemon = new();
        let region = Arc::new(StreamRegion::create().unwrap());
        daemon.attach_stream_region(Arc::clone(&region));
        daemon.sync_stream_inputs().unwrap();
        let mut streamed = daemon.take_graph().unwrap();
        assert_eq!(graph.latency_frames(), streamed.latency_frames());
        block_of(&mut streamed);
        let (_, table) = region.table().unwrap();
        let mut writers: Vec<_> = table
            .streams
            .iter()
            .enumerate()
            .filter_map(|(index, owner)| Some((index, owner.as_ref()?.1)))
            .map(|(index, kind)| {
                let stream = region.stream(index).unwrap();
                let mut writer = StreamWriter::new(Sound::new(kind, 48_000), &stream);
                let load = |id: &str| {
                    let path = format!("/{id}.wav");
                    let clip = crate::file_source::AudioFileDecoder::decode_stereo_48khz(
                        &Files,
                        path.as_ref(),
                    );
                    track(id, Some(clip.unwrap()))
                };
                match kind {
                    StreamKind::BgmDeck => {
                        writer.push(SoundOp::SetTracks(vec![load("a"), load("b")]));
                    }
                    StreamKind::FoleyLoops => {
                        writer.push(SoundOp::SetTracks(vec![load("rain"), load("wind")]));
                    }
                    StreamKind::SeQueue => writer.push(SoundOp::SetPads {
                        pads: vec![key("x"), key("y")],
                        capacity: 4,
                    }),
                }
                for (_, op) in ops.iter().filter(|(owner, _)| *owner == kind) {
                    writer.push(op.clone());
                }
                while writer.step(&stream, BLOCK as u32).unwrap() {}
                (index, writer)
            })
            .collect();
        let (mut expected, mut heard) = (Vec::new(), Vec::new());
        for _ in 0..400 {
            expected.extend(block_of(&mut graph));
            heard.extend(block_of(&mut streamed));
            for (index, writer) in &mut writers {
                let stream = region.stream(*index).unwrap();
                while writer.step(&stream, BLOCK as u32).unwrap() {}
            }
        }
        assert!(
            expected[FADE_FRAMES..]
                .iter()
                .any(|frame| *frame != [0.0; 2])
        );
        for n in FADE_FRAMES..expected.len() {
            assert_eq!(expected[n], heard[n], "frame {n} of {ops:?}");
        }
    };
    let bgm = |id: &str, mode| SoundOp::BgmPlay {
        track_id: Some(id.to_string()),
        mode,
        fade_seconds: 0.3,
    };
    run(
        &[(StreamKind::BgmDeck, bgm("a", BgmTransitionMode::Instant))],
        &|decks| {
            let mode = Some(BgmTransitionMode::Instant);
            decks.bgm_play(Some("a"), mode, Some(0.3)).unwrap();
        },
    );
    run(
        &[
            (StreamKind::BgmDeck, bgm("a", BgmTransitionMode::Instant)),
            (StreamKind::BgmDeck, bgm("b", BgmTransitionMode::Fade)),
        ],
        &|decks| {
            let mode = Some(BgmTransitionMode::Instant);
            decks.bgm_play(Some("a"), mode, Some(0.3)).unwrap();
            let mode = Some(BgmTransitionMode::Fade);
            decks.bgm_play(Some("b"), mode, Some(0.3)).unwrap();
        },
    );
    run(
        &[
            (StreamKind::FoleyLoops, play("rain", true)),
            (StreamKind::FoleyLoops, play("wind", true)),
        ],
        &|decks| {
            decks.foley_play("rain", true).unwrap();
            decks.foley_play("wind", true).unwrap();
        },
    );
    let (x, y) = (clip(5, 2_500), clip(6, 1_234));
    run(
        &[
            (StreamKind::SeQueue, enqueue("x", &x)),
            (StreamKind::SeQueue, enqueue("y", &y)),
            (StreamKind::SeQueue, enqueue("x", &x)),
        ],
        &|decks| {
            for id in ["x", "y", "x"] {
                decks.se_enqueue("pads", id).unwrap();
            }
        },
    );
}
