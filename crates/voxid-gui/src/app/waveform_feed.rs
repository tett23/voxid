//! Waveforms on their way to the screen: the ring between the engine and the histories, the
//! buffers that painting reuses, and the thinning of the redraws (root ADR 0240).

use std::cell::RefCell;
use std::rc::Rc;

use voxid::config::WaveformRefreshRate;
use voxid::ui_state::{
    ChannelId, WAVEFORM_RING_CAPACITY, WaveformBucket, WaveformConsumer, WaveformProducer,
    WaveformRing,
};

use super::regions::WaveformFrameGate;
use super::views::waveform::DecimatedWaveformColumn;

/// State of the waveform area that is neither a history nor a part of the layout.
pub struct WaveformFeed {
    producer: WaveformProducer,
    consumer: WaveformConsumer,
    sim_seq: u64,
    waveform_scratch_buckets: Rc<RefCell<Vec<WaveformBucket>>>,
    waveform_scratch_cols: Rc<RefCell<Vec<DecimatedWaveformColumn>>>,
    waveform_frame_gate: WaveformFrameGate,
    /// Recording shown by the recording row: the outer `None` means not recording, the inner
    /// `None` means the output path is unknown (root ADR 0237).
    recording_waveform_source: Option<Option<String>>,
    waveform_scroll_handle: gpui::ScrollHandle,
}

impl Default for WaveformFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl WaveformFeed {
    #[must_use]
    pub fn new() -> Self {
        let (producer, consumer) = WaveformRing::new(WAVEFORM_RING_CAPACITY);
        Self {
            producer,
            consumer,
            sim_seq: 0,
            waveform_scratch_buckets: Rc::new(RefCell::new(Vec::new())),
            waveform_scratch_cols: Rc::new(RefCell::new(Vec::new())),
            waveform_frame_gate: WaveformFrameGate::new(),
            recording_waveform_source: None,
            waveform_scroll_handle: gpui::ScrollHandle::new(),
        }
    }

    /// Puts a bucket into the ring. Returns `false` when the ring is full.
    pub fn push(&mut self, bucket: WaveformBucket) -> bool {
        self.producer.push(bucket)
    }

    /// Takes the oldest bucket from the ring.
    pub fn pop(&mut self) -> Option<WaveformBucket> {
        self.consumer.pop()
    }

    /// Reading end of the ring, for [`voxid::ui_state::VoxidShellState::drain_waveform_ring`].
    pub(super) const fn consumer(&mut self) -> &mut WaveformConsumer {
        &mut self.consumer
    }

    /// Puts one simulated bucket per channel into the ring, for the browser demo. Returns whether
    /// there was a channel.
    pub fn push_simulated(&mut self, channels: impl Iterator<Item = ChannelId>) -> bool {
        self.sim_seq = self.sim_seq.wrapping_add(1);
        let t = self.sim_seq as f32 * 0.12;
        let mut pushed = false;
        for channel_id in channels {
            pushed = true;
            let phase = t + channel_id.0 as f32 * 0.7;
            let amp = (phase.sin() * 0.5 + 0.5) * 0.55 + 0.05;
            let amp_r = ((phase + 0.4).cos() * 0.5 + 0.5) * 0.5 + 0.05;
            let db_approx = 20.0 * amp.max(1e-4).log10();
            let _ = self.push(WaveformBucket {
                channel_id,
                seq: self.sim_seq,
                peak_l_linear: amp,
                peak_r_linear: amp_r,
                rms_l_linear: amp * 0.65,
                rms_r_linear: amp_r * 0.65,
                true_peak_dbtp: db_approx,
                lufs_momentary: db_approx - 3.0,
                clipped: false,
            });
        }
        pushed
    }

    /// Follows the recording whose output path is `current`, or none. Returns whether it
    /// started, stopped, or changed its file since the last call (root ADR 0237).
    pub fn follow_recording(&mut self, current: Option<&Option<String>>) -> bool {
        if self.recording_waveform_source.as_ref() == current {
            return false;
        }
        self.recording_waveform_source = current.cloned();
        true
    }

    #[must_use]
    pub const fn is_recording(&self) -> bool {
        self.recording_waveform_source.is_some()
    }

    /// Advances one tick and returns whether to redraw only the waveforms now. `app_dirty` means
    /// that the whole window redraws anyway (root ADR 0222).
    pub fn plan_redraw(
        &mut self,
        waveform_updated: bool,
        app_dirty: bool,
        rate: WaveformRefreshRate,
    ) -> bool {
        self.waveform_frame_gate
            .on_tick(waveform_updated, app_dirty, rate)
    }

    /// Buckets of all rows of the frame being built. Painting reads them after the build.
    #[must_use]
    pub const fn scratch_buckets(&self) -> &Rc<RefCell<Vec<WaveformBucket>>> {
        &self.waveform_scratch_buckets
    }

    /// Columns of the row being painted.
    #[must_use]
    pub const fn scratch_columns(&self) -> &Rc<RefCell<Vec<DecimatedWaveformColumn>>> {
        &self.waveform_scratch_cols
    }

    #[must_use]
    pub const fn scroll_handle(&self) -> &gpui::ScrollHandle {
        &self.waveform_scroll_handle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_buckets_share_a_sequence_number_per_tick() {
        let mut feed = WaveformFeed::new();
        assert!(!feed.push_simulated(std::iter::empty()));
        assert!(feed.push_simulated([ChannelId(0), ChannelId(3)].into_iter()));
        let seen: Vec<_> = std::iter::from_fn(|| feed.pop())
            .map(|bucket| (bucket.channel_id, bucket.seq))
            .collect();
        assert_eq!(seen, [(ChannelId(0), 2), (ChannelId(3), 2)]);
    }

    #[test]
    fn recording_changes_are_reported_once() {
        let mut feed = WaveformFeed::new();
        let (unknown, a) = (None, Some("a.wav".to_string()));
        assert!(!feed.follow_recording(None) && !feed.is_recording());
        assert!(feed.follow_recording(Some(&unknown)) && feed.is_recording());
        assert!(!feed.follow_recording(Some(&unknown)));
        assert!(feed.follow_recording(Some(&a)));
        assert!(feed.follow_recording(None) && !feed.is_recording());
    }

    #[test]
    fn redraws_wait_for_the_refresh_rate() {
        let mut feed = WaveformFeed::new();
        let rate = WaveformRefreshRate::Fps10;
        assert!(feed.plan_redraw(true, false, rate));
        assert!(!feed.plan_redraw(true, false, rate));
        assert!(!feed.plan_redraw(false, false, rate));
        assert!(feed.plan_redraw(false, false, rate), "the update is kept");
        assert!(!feed.plan_redraw(true, true, rate), "the window redraws");
    }
}
