//! Preallocated per-input state for shared audio streams.

use std::sync::Arc;

use super::AudioGraph;
use crate::mixer::StereoFrame;
use crate::stream_shm::StreamRegion;
use crate::stream_shm::protocol::ReadState;

#[derive(Clone)]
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

/// Streams for the inputs of a running graph, looked up by input ID because the graph may be
/// rebuilt before it gets them. After [`Self::swap_into`] it holds what the graph had before, to be
/// dropped off the audio thread.
#[derive(Clone)]
pub struct StreamBindings {
    region: Option<Arc<StreamRegion>>,
    by_id: Vec<(String, Option<GraphStreamInput>)>,
    slots: Vec<Option<GraphStreamInput>>,
}

impl std::fmt::Debug for StreamBindings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamBindings")
            .field("inputs", &self.by_id.len())
            .finish_non_exhaustive()
    }
}

/// Commands are compared in tests only, and no two swaps are the same.
impl PartialEq for StreamBindings {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl StreamBindings {
    /// `streams` holds an input ID and the index of its stream in `region` for each binding.
    pub(in crate::engine) fn new<'a>(
        region: Arc<StreamRegion>,
        streams: impl IntoIterator<Item = (&'a str, usize)>,
    ) -> Self {
        Self {
            region: Some(region),
            by_id: streams
                .into_iter()
                .map(|(id, index)| (id.to_string(), Some(GraphStreamInput::new(index))))
                .collect(),
            slots: std::iter::repeat_with(|| None)
                .take(crate::config::MAX_MIXER_INPUTS)
                .collect(),
        }
    }

    /// Exchanges the streams of `graph` for these without allocating. A stream that the input
    /// already had goes on from where it is.
    pub(super) fn swap_into(&mut self, graph: &mut AudioGraph) {
        let ids = graph.config_input_ids.as_deref().unwrap_or_default();
        let is_same_region = match (&self.region, &graph.stream_region) {
            (Some(next), Some(current)) => Arc::ptr_eq(next, current),
            _ => false,
        };
        for (id, binding) in &mut self.by_id {
            let Some(index) = ids.iter().position(|known| known == id) else {
                continue;
            };
            let Some(slot) = self.slots.get_mut(index) else {
                continue;
            };
            let current = graph.stream_inputs.get(index).and_then(Option::as_ref);
            if let (Some(next), Some(current)) = (binding.as_mut(), current)
                && is_same_region
                && next.stream_index == current.stream_index
            {
                next.state = current.state;
            }
            *slot = binding.take();
        }
        std::mem::swap(&mut graph.stream_inputs, &mut self.slots);
        std::mem::swap(&mut graph.stream_region, &mut self.region);
    }
}

/// Which stream each deck input has. Only the control thread uses it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::engine) struct StreamSlots([StreamSlot; crate::stream_shm::MAX_STREAMS]);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct StreamSlot {
    /// The input that has the stream, or had it last.
    owner: Option<String>,
    is_listed: bool,
}

impl StreamSlots {
    /// Lists exactly `ids`. An input gets the stream that it had last. Another input gets it only
    /// when no unused stream is left and `is_idle` says that no samples wait in it. Inputs without
    /// a stream stay out of the table.
    pub(in crate::engine) fn relist<'a>(
        &self,
        ids: impl Iterator<Item = &'a str> + Clone,
        is_idle: impl Fn(usize) -> bool,
    ) -> Self {
        let mut next = self.clone();
        for slot in &mut next.0 {
            slot.is_listed = ids.clone().any(|id| slot.owner.as_deref() == Some(id));
        }
        for id in ids {
            if next.0.iter().any(|slot| slot.owner.as_deref() == Some(id)) {
                continue;
            }
            let unused = next.0.iter().position(|slot| slot.owner.is_none());
            let released =
                || (0..next.0.len()).find(|&index| !next.0[index].is_listed && is_idle(index));
            if let Some(index) = unused.or_else(released) {
                next.0[index] = StreamSlot {
                    owner: Some(id.to_string()),
                    is_listed: true,
                };
            }
        }
        next
    }

    pub(in crate::engine) fn listed(&self) -> impl Iterator<Item = (&str, usize)> {
        self.table()
            .into_iter()
            .enumerate()
            .filter_map(|(index, id)| Some((id?, index)))
    }

    /// The input ID of each stream, as the player reads it.
    pub(in crate::engine) fn table(&self) -> [Option<&str>; crate::stream_shm::MAX_STREAMS] {
        self.0
            .each_ref()
            .map(|slot| slot.owner.as_deref().filter(|_| slot.is_listed))
    }
}
