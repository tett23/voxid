//! Preallocated per-input state for shared audio streams.

use crate::mixer::StereoFrame;
use crate::stream_shm::protocol::ReadState;

pub(super) struct GraphStreamInput {
    pub(super) stream_index: usize,
    pub(super) state: ReadState,
    pub(super) scratch: Vec<StereoFrame>,
}

impl GraphStreamInput {
    pub(super) fn new(stream_index: usize) -> Self {
        Self {
            stream_index,
            state: ReadState::default(),
            scratch: vec![[0.0, 0.0]; crate::config::MAX_BUFFER_FRAMES as usize],
        }
    }
}
