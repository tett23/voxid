//! Lock-free in-process virtual audio ring slot arena shared between
//! `PlatformAudioIoDriver` and platform backends such as `PipeWireBackend`
//! (docs/adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md).

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use super::ring::OwnedSharedRing;
use super::{
    AudioBackendError, DEFAULT_MAX_INPUTS, DEFAULT_MAX_OUTPUTS, DeviceDirection, DeviceId,
    DeviceLifecycleState,
};

/// Ring buffer capacity per virtual device slot in stereo frames (4,096 frames).
pub const VIRTUAL_RING_FRAMES: usize = 4096;

/// Sentinel `DeviceId` value stored in an unallocated [`VirtualRingSlot`].
pub const VIRTUAL_SLOT_EMPTY: u32 = u32::MAX;

const STATE_DISABLED: u8 = 0;
const STATE_ENABLED: u8 = 1;
const STATE_FAULTED: u8 = 2;

/// Single lock-free virtual audio device slot.
///
/// `SharedRingHeader::active` and `SharedRingHeader::peer_alive` inside `ring`
/// serve as the single source of truth for stream activity and peer liveness.
pub struct VirtualRingSlot {
    pub device_id: AtomicU32,
    pub state: AtomicU8,
    pub ring: OwnedSharedRing,
}

impl VirtualRingSlot {
    /// Allocates a new empty slot with `ring_frames` stereo frame capacity.
    #[must_use]
    pub fn new(ring_frames: usize) -> Self {
        Self {
            device_id: AtomicU32::new(VIRTUAL_SLOT_EMPTY),
            state: AtomicU8::new(STATE_DISABLED),
            ring: OwnedSharedRing::new(ring_frames),
        }
    }

    /// Returns the assigned [`DeviceId`], or `None` if the slot is empty.
    #[must_use]
    pub fn load_device_id(&self) -> Option<DeviceId> {
        let raw = self.device_id.load(Ordering::Acquire);
        (raw != VIRTUAL_SLOT_EMPTY).then_some(DeviceId(raw))
    }

    /// Returns the current [`DeviceLifecycleState`] of this slot.
    #[must_use]
    pub fn load_state(&self) -> DeviceLifecycleState {
        match self.state.load(Ordering::Acquire) {
            STATE_ENABLED => DeviceLifecycleState::Enabled,
            STATE_FAULTED => DeviceLifecycleState::Faulted,
            _ => DeviceLifecycleState::Disabled,
        }
    }

    /// Stores a new [`DeviceLifecycleState`] for this slot.
    pub fn store_state(&self, state: DeviceLifecycleState) {
        let code = match state {
            DeviceLifecycleState::Disabled => STATE_DISABLED,
            DeviceLifecycleState::Enabled => STATE_ENABLED,
            DeviceLifecycleState::Faulted => STATE_FAULTED,
        };
        self.state.store(code, Ordering::Release);
    }

    /// Returns `true` when the slot is enabled, active, and its peer is alive.
    #[must_use]
    pub fn is_streaming_ready(&self) -> bool {
        if self.load_state() != DeviceLifecycleState::Enabled {
            return false;
        }
        let view = self.ring.as_view();
        let header = view.header();
        header.active.load(Ordering::Acquire) && header.peer_alive.load(Ordering::Acquire)
    }

    /// Sets the `active` header flag for this slot.
    pub fn set_active(&self, active: bool) {
        self.ring
            .as_view()
            .header()
            .active
            .store(active, Ordering::Release);
    }

    /// Sets the `peer_alive` header flag for this slot.
    pub fn set_peer_alive(&self, alive: bool) {
        self.ring
            .as_view()
            .header()
            .peer_alive
            .store(alive, Ordering::Release);
    }
}

/// Pre-allocated slot table shared between `PlatformAudioIoDriver` and
/// platform backends such as `PipeWireBackend`.
pub struct VirtualRingArena {
    pub inputs: Box<[VirtualRingSlot]>,
    pub outputs: Box<[VirtualRingSlot]>,
}

impl Default for VirtualRingArena {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualRingArena {
    /// Allocates a new arena with default capacities (32 inputs, 32 outputs).
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_MAX_INPUTS, DEFAULT_MAX_OUTPUTS)
    }

    /// Allocates a new arena with explicit input and output slot counts.
    #[must_use]
    pub fn with_capacity(max_inputs: usize, max_outputs: usize) -> Self {
        let mut inputs = Vec::with_capacity(max_inputs);
        inputs.resize_with(max_inputs, || VirtualRingSlot::new(VIRTUAL_RING_FRAMES));

        let mut outputs = Vec::with_capacity(max_outputs);
        outputs.resize_with(max_outputs, || VirtualRingSlot::new(VIRTUAL_RING_FRAMES));

        Self {
            inputs: inputs.into_boxed_slice(),
            outputs: outputs.into_boxed_slice(),
        }
    }

    /// Returns the slot slice for `direction`.
    #[must_use]
    pub fn slots(&self, direction: DeviceDirection) -> &[VirtualRingSlot] {
        match direction {
            DeviceDirection::Input => &self.inputs,
            DeviceDirection::Output => &self.outputs,
        }
    }

    /// Reserves an empty slot for `id` in `direction` and initializes its ring state.
    pub fn allocate_slot(
        &self,
        direction: DeviceDirection,
        id: DeviceId,
        enabled: bool,
    ) -> Result<usize, AudioBackendError> {
        if id.0 == VIRTUAL_SLOT_EMPTY {
            return Err(AudioBackendError::IpcError(
                "reserved sentinel device id".to_string(),
            ));
        }
        if self.find_slot(id).is_some() {
            return Err(AudioBackendError::DuplicateDeviceId(id));
        }
        let slots = self.slots(direction);
        let Some((idx, slot)) = slots
            .iter()
            .enumerate()
            .find(|(_, s)| s.device_id.load(Ordering::Acquire) == VIRTUAL_SLOT_EMPTY)
        else {
            return Err(AudioBackendError::CapacityExceeded(direction));
        };
        slot.ring.reset(enabled);
        slot.store_state(if enabled {
            DeviceLifecycleState::Enabled
        } else {
            DeviceLifecycleState::Disabled
        });
        slot.device_id.store(id.0, Ordering::Release);
        Ok(idx)
    }

    /// Releases the slot currently bound to `id` in `direction`, returning its index if found.
    pub fn release_slot(&self, direction: DeviceDirection, id: DeviceId) -> Option<usize> {
        let idx = self.slot_index_for(direction, id)?;
        let slot = &self.slots(direction)[idx];
        slot.set_active(false);
        slot.store_state(DeviceLifecycleState::Disabled);
        slot.device_id.store(VIRTUAL_SLOT_EMPTY, Ordering::Release);
        Some(idx)
    }

    /// Returns the fixed slot index bound to `id` in `direction`, if allocated.
    #[must_use]
    pub fn slot_index_for(&self, direction: DeviceDirection, id: DeviceId) -> Option<usize> {
        if id.0 == VIRTUAL_SLOT_EMPTY {
            return None;
        }
        self.slots(direction)
            .iter()
            .position(|slot| slot.device_id.load(Ordering::Acquire) == id.0)
    }

    /// Looks up a slot by direction and index.
    #[must_use]
    pub fn slot(&self, direction: DeviceDirection, slot_index: usize) -> Option<&VirtualRingSlot> {
        self.slots(direction).get(slot_index)
    }

    /// Finds an allocated slot across both input and output directions by `id`.
    #[must_use]
    pub fn find_slot(&self, id: DeviceId) -> Option<(DeviceDirection, usize, &VirtualRingSlot)> {
        if let Some(idx) = self.slot_index_for(DeviceDirection::Input, id) {
            return Some((DeviceDirection::Input, idx, &self.inputs[idx]));
        }
        if let Some(idx) = self.slot_index_for(DeviceDirection::Output, id) {
            return Some((DeviceDirection::Output, idx, &self.outputs[idx]));
        }
        None
    }

    /// Transitions all currently allocated slots to [`DeviceLifecycleState::Faulted`]
    /// with `peer_alive = false` and `active = false` (used on daemon disconnect).
    pub fn mark_all_faulted(&self) {
        for slot in self.inputs.iter().chain(self.outputs.iter()) {
            if slot.device_id.load(Ordering::Acquire) != VIRTUAL_SLOT_EMPTY {
                slot.set_peer_alive(false);
                slot.set_active(false);
                slot.store_state(DeviceLifecycleState::Faulted);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0190_i2_virtual_ring_arena_preserves_slot_indices_across_release() {
        let arena = VirtualRingArena::new();
        let idx_a = arena
            .allocate_slot(DeviceDirection::Input, DeviceId(1), true)
            .expect("allocate a");
        let idx_b = arena
            .allocate_slot(DeviceDirection::Input, DeviceId(2), true)
            .expect("allocate b");
        assert_ne!(idx_a, idx_b);
        assert_eq!(
            arena.slot_index_for(DeviceDirection::Input, DeviceId(2)),
            Some(idx_b)
        );

        assert_eq!(
            arena.release_slot(DeviceDirection::Input, DeviceId(1)),
            Some(idx_a)
        );
        assert_eq!(
            arena.slot_index_for(DeviceDirection::Input, DeviceId(1)),
            None
        );
        assert_eq!(
            arena.slot_index_for(DeviceDirection::Input, DeviceId(2)),
            Some(idx_b)
        );

        // Duplicate across directions is rejected.
        assert_eq!(
            arena.allocate_slot(DeviceDirection::Output, DeviceId(2), true),
            Err(AudioBackendError::DuplicateDeviceId(DeviceId(2)))
        );
    }

    #[test]
    fn adr0190_i2_virtual_ring_arena_enforces_capacity_and_fault_transition() {
        let arena = VirtualRingArena::with_capacity(2, 1);
        arena
            .allocate_slot(DeviceDirection::Input, DeviceId(0), true)
            .unwrap();
        arena
            .allocate_slot(DeviceDirection::Input, DeviceId(1), false)
            .unwrap();
        assert_eq!(
            arena.allocate_slot(DeviceDirection::Input, DeviceId(2), true),
            Err(AudioBackendError::CapacityExceeded(DeviceDirection::Input))
        );
        arena
            .allocate_slot(DeviceDirection::Output, DeviceId(3), true)
            .unwrap();
        assert_eq!(
            arena.allocate_slot(DeviceDirection::Output, DeviceId(4), true),
            Err(AudioBackendError::CapacityExceeded(DeviceDirection::Output))
        );

        arena.mark_all_faulted();
        for id in [DeviceId(0), DeviceId(1), DeviceId(3)] {
            let (_, _, slot) = arena.find_slot(id).expect("slot still allocated");
            assert_eq!(slot.load_state(), DeviceLifecycleState::Faulted);
            assert!(!slot.is_streaming_ready());
            assert!(
                !slot
                    .ring
                    .as_view()
                    .header()
                    .peer_alive
                    .load(Ordering::Acquire)
            );
        }
    }
}
