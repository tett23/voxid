//! What the BGM deck and the foley loops show as playing (root ADR 0238).
//!
//! The daemon owns the playback state. [`DeckPlaybackView`] holds its latest answer, or the result
//! the GUI just asked for while the daemon has not applied it yet, and keeps "unknown" apart from
//! "stopped".

use std::collections::{BTreeMap, BTreeSet};

use voxid::engine::{BgmPlaybackPhase, PlaybackSnapshot};

/// Known state of the BGM deck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgmPlayback {
    pub phase: BgmPlaybackPhase,
    /// `None` also when the GUI started playback without choosing a track.
    pub track_id: Option<String>,
}

impl BgmPlayback {
    const STOPPED: Self = Self {
        phase: BgmPlaybackPhase::Stopped,
        track_id: None,
    };

    fn is_playing(&self, track_id: &str) -> bool {
        self.phase == BgmPlaybackPhase::Playing && self.track_id.as_deref() == Some(track_id)
    }
}

/// Playback state shown by the decks. The default is unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeckPlaybackView {
    /// `None` while unknown.
    bgm: Option<BgmPlayback>,
    /// Known loops. A loop without an entry is stopped if `from_daemon`, unknown otherwise.
    foley: BTreeMap<String, bool>,
    /// The contents come from a `PlaybackSnapshot`.
    from_daemon: bool,
    /// Results the GUI asked for and has not seen confirmed. `None` when not waiting.
    pending: Option<PendingPlayback>,
}

/// The latest request per deck; used to tell that a track did not start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PendingPlayback {
    bgm_track_id: Option<String>,
    foley_started: BTreeSet<String>,
}

/// Effect of one [`PlaybackSnapshot`] on the view.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaybackUpdate {
    /// The shown contents changed.
    pub changed: bool,
    /// The BGM track that is now playing and was not shown as playing before.
    pub bgm_now_playing: Option<String>,
    /// Tracks the GUI started that are not playing after the daemon applied the request.
    pub not_started: Vec<String>,
}

impl DeckPlaybackView {
    /// Returns the BGM deck state, or `None` while unknown.
    #[must_use]
    pub const fn bgm(&self) -> Option<&BgmPlayback> {
        self.bgm.as_ref()
    }

    /// Returns the BGM deck phase, or `None` while unknown.
    #[must_use]
    pub fn bgm_phase(&self) -> Option<BgmPlaybackPhase> {
        self.bgm.as_ref().map(|bgm| bgm.phase)
    }

    /// Returns whether the BGM deck plays and is not fading out.
    #[must_use]
    pub fn is_bgm_playing(&self) -> bool {
        self.bgm_phase() == Some(BgmPlaybackPhase::Playing)
    }

    /// Returns whether the foley loop plays, or `None` while unknown.
    #[must_use]
    pub fn foley(&self, track_id: &str) -> Option<bool> {
        self.foley
            .get(track_id)
            .copied()
            .or_else(|| self.from_daemon.then_some(false))
    }

    /// Returns whether the foley loop is known to play.
    #[must_use]
    pub fn is_foley_playing(&self, track_id: &str) -> bool {
        self.foley(track_id) == Some(true)
    }

    /// Returns the number of foley loops known to play.
    #[must_use]
    pub fn foley_playing_count(&self) -> usize {
        self.foley.values().filter(|playing| **playing).count()
    }

    /// Returns whether the contents come from the daemon.
    #[must_use]
    pub const fn is_from_daemon(&self) -> bool {
        self.from_daemon
    }

    /// Shows that the GUI started BGM playback; `None` resumes without choosing a track.
    pub fn request_bgm_play(&mut self, track_id: Option<String>) {
        self.pending_mut().bgm_track_id.clone_from(&track_id);
        self.bgm = Some(BgmPlayback {
            phase: BgmPlaybackPhase::Playing,
            track_id,
        });
    }

    /// Shows that the GUI stopped BGM playback, with a fade-out when `fade`.
    pub fn request_bgm_stop(&mut self, fade: bool) {
        self.pending_mut().bgm_track_id = None;
        self.bgm = Some(if fade {
            BgmPlayback {
                phase: BgmPlaybackPhase::FadingOut,
                track_id: self.bgm.take().and_then(|bgm| bgm.track_id),
            }
        } else {
            BgmPlayback::STOPPED
        });
    }

    /// Shows that the GUI started or stopped one foley loop.
    pub fn request_foley(&mut self, track_id: &str, playing: bool) {
        self.foley.insert(track_id.to_string(), playing);
        let started = &mut self.pending_mut().foley_started;
        if playing {
            started.insert(track_id.to_string());
        } else {
            started.remove(track_id);
        }
    }

    /// Shows the BGM deck stopped when its playing track fails `can_play`, which happens when an
    /// edit removed the track or the deck's input.
    pub fn retain_bgm(&mut self, can_play: impl Fn(Option<&str>) -> bool) {
        let sounding = self
            .bgm
            .as_ref()
            .is_some_and(|bgm| bgm.phase != BgmPlaybackPhase::Stopped);
        if sounding && !can_play(self.bgm.as_ref().and_then(|bgm| bgm.track_id.as_deref())) {
            self.request_bgm_stop(false);
        }
    }

    /// Shows the foley loops that fail `can_play` stopped, for the same edits.
    pub fn retain_foley(&mut self, can_play: impl Fn(&str) -> bool) {
        let gone: Vec<String> = self
            .foley
            .iter()
            .filter(|(id, playing)| **playing && !can_play(id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.request_foley(&id, false);
        }
    }

    /// Takes over a `Playback` answer. While a GUI request waits, an answer from before the
    /// request is ignored.
    pub fn apply_snapshot(&mut self, snapshot: PlaybackSnapshot) -> PlaybackUpdate {
        if self.pending.is_some() && !snapshot.settled {
            return PlaybackUpdate::default();
        }
        let next = Self {
            bgm: Some(BgmPlayback {
                phase: snapshot.bgm_phase,
                track_id: snapshot.bgm_track_id,
            }),
            foley: snapshot
                .foley_playing
                .into_iter()
                .map(|id| (id, true))
                .collect(),
            from_daemon: true,
            pending: None,
        };
        let prev = std::mem::replace(self, next);
        let pending = prev.pending.clone().unwrap_or_default();
        let not_started = pending
            .bgm_track_id
            .filter(|id| !self.is_bgm_track_playing(id))
            .into_iter()
            .chain(
                pending
                    .foley_started
                    .into_iter()
                    .filter(|id| !self.is_foley_playing(id)),
            )
            .collect();
        PlaybackUpdate {
            changed: !self.shows_same_as(&prev),
            bgm_now_playing: self
                .bgm
                .as_ref()
                .and_then(|bgm| bgm.track_id.clone())
                .filter(|id| self.is_bgm_track_playing(id) && !prev.is_bgm_track_playing(id)),
            not_started,
        }
    }

    /// Handles an answer other than `Playback`, which an older daemon gives. State taken from a
    /// daemon becomes unknown; results of GUI requests stay. Returns whether the contents changed.
    pub fn apply_unsupported(&mut self) -> bool {
        self.pending = None;
        self.from_daemon && self.clear()
    }

    /// Forgets everything after a failed request or a new connection. Returns whether the shown
    /// contents changed.
    pub fn clear(&mut self) -> bool {
        let prev = std::mem::take(self);
        !self.shows_same_as(&prev)
    }

    fn pending_mut(&mut self) -> &mut PendingPlayback {
        self.pending.get_or_insert_default()
    }

    fn is_bgm_track_playing(&self, track_id: &str) -> bool {
        self.bgm
            .as_ref()
            .is_some_and(|bgm| bgm.is_playing(track_id))
    }

    /// Compares what the decks show, ignoring `pending` and entries equal to the default.
    fn shows_same_as(&self, other: &Self) -> bool {
        self.bgm == other.bgm
            && self.from_daemon == other.from_daemon
            && self
                .foley
                .keys()
                .chain(other.foley.keys())
                .all(|id| self.foley(id) == other.foley(id))
    }
}
