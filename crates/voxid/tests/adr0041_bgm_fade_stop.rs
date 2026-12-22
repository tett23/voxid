//! Tests for ADR 0041 `I1`: a `Fade` stop of the BGM deck starts from the volume heard at that
//! moment, also when it interrupts another fade, and publishes the phases of root ADR 0238.
#![cfg(not(target_arch = "wasm32"))]

use voxid::config::BgmTransitionMode::{Fade, Instant};
use voxid::engine::BgmPlaybackPhase::{FadingOut, Playing, Stopped};
use voxid::file_source::{BgmDeckProcessor, DecodedAudioClip};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// 0.1 s at 48 kHz, the shortest fade.
const FADE: usize = 4_800;
/// Rounding error allowed on top of the slope of the fades.
const EPS: f32 = 1e-6;
const A: f32 = 0.4;
const B: f32 = 0.8;

/// Deck with constant clips: track 0 is `A`, track 1 is `B`, track 2 holds no frames.
fn deck() -> BgmDeckProcessor {
    let mut deck = BgmDeckProcessor::new(48_000, 3);
    for (idx, value, frames) in [(0, A, 1_000), (1, B, 1_000), (2, 0.0, 0)] {
        let clip = DecodedAudioClip {
            sample_rate_hz: 48_000,
            frames: vec![[value, value]; frames].into(),
        };
        assert!(deck.load_track_clip(idx, clip).is_none());
    }
    deck
}

fn playing(track_idx: usize) -> BgmDeckProcessor {
    let mut deck = deck();
    deck.play(Some(track_idx), Instant, 0.1);
    deck
}

/// Renders `frames` samples and returns the left channel, after checking both are finite.
fn render(deck: &mut BgmDeckProcessor, frames: usize) -> Vec<f32> {
    let mut out = vec![[0.0; 2]; frames];
    deck.fill_block(&mut out);
    assert!(out.iter().flatten().all(|x| x.is_finite()));
    out.iter().map(|frame| frame[0]).collect()
}

fn last(samples: &[f32]) -> f32 {
    *samples.last().unwrap()
}

/// Stops `deck` with a fade of `frames` samples after it played `before` last, and checks that the
/// output falls from there to zero in exactly that time without a jump. `slope` is how much the
/// interrupted fade changes per sample.
#[track_caller]
fn assert_smooth_stop(
    deck: &mut BgmDeckProcessor,
    before: f32,
    slope: f32,
    seconds: f32,
    frames: usize,
) {
    deck.stop(Fade, seconds);
    let out = render(deck, frames);
    let step = (out[0] - before).abs();
    assert!(
        step <= slope + EPS,
        "jump at the stop: {before} -> {} (step {step}, allowed {slope})",
        out[0]
    );
    let max_fall = out[0] / frames as f32 + EPS;
    for (i, pair) in out.windows(2).enumerate() {
        let fall = pair[0] - pair[1];
        assert!(
            (-EPS..=max_fall).contains(&fall),
            "sample {}: {} -> {} (allowed fall {max_fall})",
            i + 1,
            pair[0],
            pair[1]
        );
    }
    assert!(last(&out) > 0.0, "the fade ended early");
    assert!(last(&out) <= max_fall, "the fade is cut at {}", last(&out));
    assert_eq!(deck.playback_state(), (Stopped, None));
    assert!(!deck.is_playing());
    assert!(render(deck, 64).iter().all(|x| *x == 0.0));
}

/// Both tracks can be played again, from their start and at full volume.
#[track_caller]
fn assert_tracks_replay(deck: &mut BgmDeckProcessor) {
    for (idx, value) in [(0, A), (1, B), (0, A)] {
        deck.play(Some(idx), Instant, 0.1);
        assert_eq!(deck.playback_state(), (Playing, Some(idx)));
        assert!(render(deck, 1_500).iter().all(|x| *x == value));
    }
}

#[test]
fn adr0041_i1_stop_during_fade_in_is_smooth() {
    // First sample, middle, and the last sample of the fade-in.
    for played in [2, FADE / 2, FADE - 1] {
        let mut deck = deck();
        deck.play(Some(1), Fade, 0.1);
        let before = last(&render(&mut deck, played));
        assert_smooth_stop(&mut deck, before, B / FADE as f32, 0.1, FADE);
        assert_tracks_replay(&mut deck);
    }
}

#[test]
fn adr0041_i1_stop_during_cross_fade_is_smooth() {
    for (from, to) in [(0, 1), (1, 0)] {
        for played in [1, FADE / 4, FADE * 3 / 4, FADE - 1] {
            let mut deck = playing(from);
            render(&mut deck, 10);
            deck.switch(to, Fade, 0.1);
            let before = last(&render(&mut deck, played));
            assert_smooth_stop(&mut deck, before, (B - A) / FADE as f32, 0.1, FADE);
            assert_tracks_replay(&mut deck);
        }
    }
}

#[test]
fn adr0041_i1_second_stop_during_fade_out_is_smooth() {
    for played in [1, FADE / 2, FADE - 1] {
        let mut deck = playing(1);
        render(&mut deck, 10);
        deck.stop(Fade, 0.1);
        let before = last(&render(&mut deck, played));
        assert_smooth_stop(&mut deck, before, B / FADE as f32, 0.1, FADE);
        assert_tracks_replay(&mut deck);
    }

    // The same while two tracks fade out together.
    let mut deck = playing(0);
    deck.switch(1, Fade, 0.1);
    render(&mut deck, FADE / 2);
    deck.stop(Fade, 0.1);
    let before = last(&render(&mut deck, FADE / 2));
    assert_smooth_stop(&mut deck, before, B / FADE as f32, 0.2, FADE * 2);
    assert_tracks_replay(&mut deck);
}

#[test]
fn adr0041_i1_stop_clamps_fade_seconds() {
    for (seconds, frames) in [(0.0, FADE), (99.0, 480_000)] {
        let mut deck = deck();
        deck.play(Some(1), Fade, 0.1);
        let before = last(&render(&mut deck, FADE / 2));
        assert_smooth_stop(&mut deck, before, B / FADE as f32, seconds, frames);
    }
}

#[test]
fn adr0041_i1_stop_outside_a_fade_is_unchanged() {
    let mut deck = playing(1);
    render(&mut deck, 10);
    deck.stop(Fade, 0.1);
    let out = render(&mut deck, FADE);
    for (i, sample) in out.iter().enumerate() {
        let t = 1.0 - (FADE - i) as f32 / FADE as f32;
        assert_eq!(*sample, B * (1.0 - t), "sample {i}");
    }
    assert_eq!(deck.playback_state(), (Stopped, None));

    // Stopping a stopped deck stays silent.
    deck.stop(Fade, 0.1);
    assert_eq!(deck.playback_state(), (Stopped, None));
    assert!(!deck.is_playing());
}

#[test]
fn adr0041_i1_stop_before_the_new_track_sounds() {
    // Nothing has been heard yet, so there is nothing to fade.
    let mut silent = deck();
    silent.play(Some(1), Fade, 0.1);
    silent.stop(Fade, 0.1);
    assert_eq!(silent.playback_state(), (Stopped, None));
    assert!(!silent.is_playing());

    // A track without audio fades in silently.
    let mut empty = deck();
    empty.play(Some(2), Fade, 0.1);
    render(&mut empty, FADE / 2);
    empty.stop(Fade, 0.1);
    assert_eq!(empty.playback_state(), (Stopped, None));
    assert!(!empty.is_playing());

    // Only the old track has been heard, so it is the one that fades.
    let mut deck = playing(0);
    render(&mut deck, 10);
    deck.switch(1, Fade, 0.1);
    deck.stop(Fade, 0.1);
    assert_eq!(deck.playback_state(), (FadingOut, Some(0)));
    assert_smooth_stop(&mut deck, A, 0.0, 0.1, FADE);

    // The same when the new track holds no audio.
    let mut deck = playing(0);
    deck.switch(2, Fade, 0.1);
    let before = last(&render(&mut deck, FADE / 2));
    deck.stop(Fade, 0.1);
    assert_eq!(deck.playback_state(), (FadingOut, Some(0)));
    assert_smooth_stop(&mut deck, before, A / FADE as f32, 0.1, FADE);
}

#[test]
fn adr0238_i1_stop_during_fade_reports_the_destination() {
    for from in [None, Some(0)] {
        let mut deck = from.map_or_else(deck, playing);
        deck.switch(1, Fade, 0.1);
        render(&mut deck, FADE / 4);
        assert_eq!(deck.playback_state(), (Playing, Some(1)));
        deck.stop(Fade, 0.1);
        assert_eq!(deck.playback_state(), (FadingOut, Some(1)));
        render(&mut deck, FADE - 1);
        assert_eq!(deck.playback_state(), (FadingOut, Some(1)));
        render(&mut deck, 1);
        assert_eq!(deck.playback_state(), (Stopped, None));
        // The deck resumes the track it reported.
        deck.play(None, Instant, 0.1);
        assert_eq!(deck.playback_state(), (Playing, Some(1)));
        assert!(render(&mut deck, 64).iter().all(|x| *x == B));
    }
}

#[test]
fn adr0041_i1_instant_stop_and_resume_during_the_stop_fade() {
    let stopping = || {
        let mut deck = playing(0);
        deck.switch(1, Fade, 0.1);
        render(&mut deck, FADE / 2);
        deck.stop(Fade, 0.1);
        deck
    };

    for played in [0, FADE / 2] {
        let mut deck = stopping();
        render(&mut deck, played);
        deck.stop(Instant, 0.1);
        assert_eq!(deck.playback_state(), (Stopped, None));
        assert!(!deck.is_playing());
        assert!(render(&mut deck, 64).iter().all(|x| *x == 0.0));
        assert_tracks_replay(&mut deck);
    }

    // Resuming plays only the reported track, and leaves nothing of the other one behind.
    let mut deck = stopping();
    render(&mut deck, FADE / 2);
    deck.play(None, Instant, 0.1);
    assert_eq!(deck.playback_state(), (Playing, Some(1)));
    assert!(render(&mut deck, 64).iter().all(|x| *x == B));
    deck.stop(Instant, 0.1);
    assert!(!deck.is_playing());
}

#[test]
fn adr0041_i1_stop_fade_survives_a_track_list_change() {
    // The track list keeps both tracks, or loses one of them, in the middle of the stop.
    for (kept, state) in [
        ([Some(1), Some(0)], (FadingOut, Some(0))),
        ([None, Some(0)], (FadingOut, Some(0))),
        ([Some(0), None], (FadingOut, Some(0))),
    ] {
        let mut old = playing(0);
        old.switch(1, Fade, 0.1);
        render(&mut old, FADE / 2);
        old.stop(Fade, 0.1);
        render(&mut old, FADE / 2);
        let mut deck = BgmDeckProcessor::new(48_000, 2);
        deck.take_over_playback(&mut old, |i| kept.get(i).copied().flatten());
        assert_eq!(deck.playback_state(), state);
        // Each track was at half volume at the stop, and the stop is half done.
        let expected = [A, B]
            .iter()
            .zip(kept)
            .filter_map(|(value, kept)| kept.map(|_| value * 0.25))
            .sum::<f32>();
        let out = render(&mut deck, FADE / 2);
        assert!((out[0] - expected).abs() < 1e-3, "{} != {expected}", out[0]);
        assert_eq!(deck.playback_state(), (Stopped, None));
        assert!(!deck.is_playing());
    }
}

#[test]
fn adr0041_i1_stop_during_fade_does_not_allocate() {
    let mut out = [[0.0; 2]; 256];
    let mut deck = playing(0);
    reset_thread_counters();
    set_thread_counting(true);
    deck.switch(1, Fade, 0.1);
    deck.fill_block(&mut out);
    for _ in 0..2 {
        deck.stop(Fade, 0.1);
        deck.fill_block(&mut out);
    }
    for _ in 0..FADE / out.len() + 1 {
        deck.fill_block(&mut out);
    }
    deck.play(None, Instant, 0.1);
    deck.fill_block(&mut out);
    set_thread_counting(false);
    assert_eq!((thread_alloc_count(), thread_dealloc_count()), (0, 0));
}

#[test]
fn adr0041_fade_switch_during_fade_stop_starts_from_the_current_volume() {
    // Stopped during a fade-in, and stopped at full volume.
    let mut fading_in = deck();
    fading_in.play(Some(0), Fade, 0.1);
    render(&mut fading_in, FADE / 2);
    for mut deck in [fading_in, playing(0)] {
        deck.stop(Fade, 0.1);
        let before = last(&render(&mut deck, FADE / 2));
        assert!(before > 0.0 && before < 0.6 * A);

        deck.switch(1, Fade, 0.1);
        let samples = render(&mut deck, FADE);
        let slope = B / FADE as f32 + EPS;
        assert!(
            (samples[0] - before).abs() <= A / FADE as f32 + EPS,
            "jump at the switch: {before} -> {}",
            samples[0]
        );
        assert!(samples.windows(2).all(|w| (w[1] - w[0]).abs() <= slope));

        // The next switch starts from full volume again.
        assert_eq!(last(&render(&mut deck, 1)), B);
        deck.switch(0, Fade, 0.1);
        assert!((render(&mut deck, 1)[0] - B).abs() <= EPS);
        assert_eq!(deck.playback_state(), (Playing, Some(0)));
    }
}
