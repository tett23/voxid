//! What one stream plays. A sound can be cloned at any position and rendered again from there, so
//! that an operation takes effect before the end of what is already written (root ADR 0262).

use crate::config::{BgmTransitionMode, FoleyPlaybackMode};
use crate::engine::BgmPlaybackPhase;
use crate::file_source::{
    BgmDeckProcessor, DecodedAudioClip, FilePlaybackMode, FilePlaybackSlot, SeQueueSlot,
};
use crate::mixer::StereoFrame;
use crate::stream_shm::StreamKind;

/// Names a track or a pad. Sound goes on only while both stay the same (root ADR 0252).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemKey {
    pub id: String,
    pub path: String,
}

/// A track, and its audio once it has been read.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackItem {
    pub key: ItemKey,
    pub playback_mode: FoleyPlaybackMode,
    pub clip: Option<DecodedAudioClip>,
}

/// A change of what a stream plays.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundOp {
    /// Replaces the tracks of a BGM or Foley deck.
    SetTracks(Vec<TrackItem>),
    /// Drops the sounds of other pads from an SE queue, in which `capacity` sounds may wait.
    SetPads {
        pads: Vec<ItemKey>,
        capacity: usize,
    },
    /// Plays the track, or goes on with the last one.
    BgmPlay {
        track_id: Option<String>,
        mode: BgmTransitionMode,
        fade_seconds: f32,
    },
    BgmStop {
        mode: BgmTransitionMode,
        fade_seconds: f32,
    },
    FoleyPlay {
        track_id: String,
        playing: bool,
    },
    SeEnqueue {
        key: ItemKey,
        clip: DecodedAudioClip,
    },
    /// Drops what waits. The sound that plays goes on to its end.
    SeClear,
}

/// Playback state for the status of the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundStatus {
    Bgm {
        phase: BgmPlaybackPhase,
        track_id: Option<String>,
    },
    Foley {
        playing: Vec<String>,
    },
    Se {
        active: usize,
        queued: usize,
        rejected: usize,
    },
}

#[derive(Debug, Clone)]
pub enum Sound {
    Bgm {
        keys: Vec<ItemKey>,
        deck: BgmDeckProcessor,
        sample_rate_hz: u32,
    },
    Foley {
        keys: Vec<ItemKey>,
        slots: Vec<FilePlaybackSlot>,
    },
    Se {
        queue: Box<SeQueueSlot>,
        /// Sounds that the queue refers to by index. An entry without audio is skipped.
        keys: Vec<ItemKey>,
        clips: Vec<Option<DecodedAudioClip>>,
        rejected: usize,
    },
}

impl Sound {
    #[must_use]
    pub fn new(kind: StreamKind, sample_rate_hz: u32) -> Self {
        match kind {
            StreamKind::BgmDeck => Self::Bgm {
                keys: Vec::new(),
                deck: BgmDeckProcessor::new(sample_rate_hz, 1),
                sample_rate_hz,
            },
            StreamKind::FoleyLoops => Self::Foley {
                keys: Vec::new(),
                slots: Vec::new(),
            },
            StreamKind::SeQueue => Self::Se {
                queue: Box::new(SeQueueSlot::new(1)),
                keys: Vec::new(),
                clips: Vec::new(),
                rejected: 0,
            },
        }
    }

    /// Whether something plays or waits to be played.
    #[must_use]
    pub fn is_active(&self) -> bool {
        match self {
            Self::Bgm { deck, .. } => deck.is_playing(),
            Self::Foley { slots, .. } => slots.iter().any(|slot| slot.playing),
            Self::Se { queue, .. } => queue.active_count() + queue.queued_count() > 0,
        }
    }

    /// Applies `op`. An operation for another kind of deck does nothing.
    pub fn apply(&mut self, op: &SoundOp) {
        match (self, op) {
            (
                Self::Bgm {
                    keys,
                    deck,
                    sample_rate_hz,
                },
                SoundOp::SetTracks(tracks),
            ) => {
                let mut next = BgmDeckProcessor::new(*sample_rate_hz, tracks.len().max(1));
                next.take_over_playback(deck, |old| index_of(tracks, keys.get(old)?));
                for (index, track) in tracks.iter().enumerate() {
                    if let Some(clip) = &track.clip {
                        next.load_track_clip(index, clip.clone());
                    }
                }
                *deck = next;
                *keys = tracks.iter().map(|track| track.key.clone()).collect();
            }
            (Self::Foley { keys, slots }, SoundOp::SetTracks(tracks)) => {
                let mut old = std::mem::take(slots);
                *slots = tracks
                    .iter()
                    .map(|track| {
                        let index = keys.iter().position(|key| *key == track.key);
                        let mut slot = index
                            .map(|index| std::mem::take(&mut old[index]))
                            .unwrap_or_default();
                        slot.mode = match track.playback_mode {
                            FoleyPlaybackMode::Loop => FilePlaybackMode::Loop,
                            FoleyPlaybackMode::OneShot => FilePlaybackMode::OneShot,
                        };
                        if let Some(clip) = &track.clip {
                            slot.replace_clip_preserving_playback(slot.mode, clip.clone());
                        }
                        slot
                    })
                    .collect();
                *keys = tracks.iter().map(|track| track.key.clone()).collect();
            }
            (
                Self::Bgm { keys, deck, .. },
                SoundOp::BgmPlay {
                    track_id,
                    mode,
                    fade_seconds,
                },
            ) => {
                let index = track_id
                    .as_ref()
                    .and_then(|id| keys.iter().position(|key| key.id == *id));
                if index.is_some() || track_id.is_none() {
                    deck.play(index, *mode, *fade_seconds);
                }
            }
            (Self::Bgm { deck, .. }, SoundOp::BgmStop { mode, fade_seconds }) => {
                deck.stop(*mode, *fade_seconds);
            }
            (Self::Foley { keys, slots }, SoundOp::FoleyPlay { track_id, playing }) => {
                let index = keys.iter().position(|key| key.id == *track_id);
                let Some(slot) = index.and_then(|index| slots.get_mut(index)) else {
                    return;
                };
                if !playing {
                    slot.stop();
                } else if !slot.playing {
                    slot.trigger_one_shot();
                }
            }
            (
                Self::Se {
                    queue,
                    keys,
                    clips,
                    rejected,
                },
                SoundOp::SeEnqueue { key, clip },
            ) => {
                if queue.active_count() + queue.queued_count() == 0 {
                    // Nothing refers to the entries any more.
                    keys.clear();
                    clips.clear();
                }
                let same = |index: &usize| {
                    keys[*index] == *key
                        && clips[*index].as_ref().is_some_and(|known| {
                            std::sync::Arc::ptr_eq(&known.frames, &clip.frames)
                        })
                };
                let index = (0..keys.len()).find(same).unwrap_or_else(|| {
                    keys.push(key.clone());
                    clips.push(Some(clip.clone()));
                    keys.len() - 1
                });
                if queue.enqueue(index).is_err() {
                    *rejected += 1;
                }
            }
            (Self::Se { queue, .. }, SoundOp::SeClear) => queue.clear_queued(),
            (
                Self::Se {
                    queue, keys, clips, ..
                },
                SoundOp::SetPads { pads, capacity },
            ) => {
                queue.set_capacity(*capacity);
                for (key, clip) in keys.iter().zip(clips) {
                    if !pads.contains(key) {
                        *clip = None;
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether `op` changes what this state goes on to play. New lists usually do not, as when a
    /// file has been read.
    #[must_use]
    pub fn is_changed_by(&self, op: &SoundOp) -> bool {
        match (self, op) {
            (Self::Bgm { keys, deck, .. }, SoundOp::SetTracks(tracks)) => deck
                .track_indices()
                .into_iter()
                .flatten()
                .any(|index| index_of(tracks, &keys[index]).is_none()),
            (Self::Foley { keys, slots }, SoundOp::SetTracks(tracks)) => {
                let mut playing = keys.iter().zip(slots).filter(|(_, slot)| slot.playing);
                playing.any(|(key, slot)| {
                    let Some(index) = index_of(tracks, key) else {
                        return true;
                    };
                    let track = &tracks[index];
                    let is_loop = track.playback_mode == FoleyPlaybackMode::Loop;
                    let is_same_clip = match (&track.clip, &slot.clip) {
                        (Some(new), Some(old)) => std::sync::Arc::ptr_eq(&new.frames, &old.frames),
                        (new, _) => new.is_none(),
                    };
                    is_loop != (slot.mode == FilePlaybackMode::Loop) || !is_same_clip
                })
            }
            (Self::Se { keys, clips, .. }, SoundOp::SetPads { pads, .. }) => {
                let mut held = keys.iter().zip(clips).filter(|(_, clip)| clip.is_some());
                self.is_active() && held.any(|(key, _)| !pads.contains(key))
            }
            (Self::Foley { keys, slots }, SoundOp::FoleyPlay { track_id, playing }) => {
                let mut tracks = keys.iter().zip(slots);
                tracks.any(|(key, slot)| key.id == *track_id && slot.playing != *playing)
            }
            (Self::Se { queue, .. }, SoundOp::SeClear) => queue.queued_count() > 0,
            _ => true,
        }
    }

    /// Renders the next frames, replacing `out`.
    pub fn render(&mut self, out: &mut [StereoFrame]) {
        match self {
            // As the graph does: a deck that does not play is not asked.
            Self::Bgm { deck, .. } if deck.is_playing() => deck.fill_block(out),
            Self::Bgm { .. } => out.fill([0.0; 2]),
            Self::Foley { slots, .. } => {
                out.fill([0.0; 2]);
                for slot in slots.iter_mut().filter(|slot| slot.playing) {
                    slot.mix_into(out);
                }
            }
            Self::Se { queue, clips, .. } => queue.fill_block(out, clips),
        }
    }

    #[must_use]
    pub fn status(&self) -> SoundStatus {
        match self {
            Self::Bgm { keys, deck, .. } => {
                let (phase, index) = deck.playback_state();
                let key = index.and_then(|index| keys.get(index));
                SoundStatus::Bgm {
                    phase,
                    track_id: key.map(|key| key.id.clone()),
                }
            }
            Self::Foley { keys, slots } => {
                let audible = keys.iter().zip(slots).filter(|(_, slot)| slot.is_audible());
                SoundStatus::Foley {
                    playing: audible.map(|(key, _)| key.id.clone()).collect(),
                }
            }
            Self::Se {
                queue, rejected, ..
            } => SoundStatus::Se {
                active: queue.active_count(),
                queued: queue.queued_count(),
                rejected: *rejected,
            },
        }
    }
}

fn index_of(tracks: &[TrackItem], key: &ItemKey) -> Option<usize> {
    tracks.iter().position(|track| track.key == *key)
}
