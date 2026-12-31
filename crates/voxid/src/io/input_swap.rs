//! What a swap of the inputs exchanges outside of the audio graph (root ADR 0279).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use super::{MAX_IO_SLOTS, MacOsCaptureProfile, build_asrc_slot_configs_with_period};
use crate::capture::{CaptureBridgePool, CaptureProducer, CaptureSlot};
use crate::config::VoxidConfig;

/// Capture slots and switches of all inputs, on the way to the audio thread and back.
pub struct IoInputs {
    slots: Vec<CaptureSlot>,
    #[cfg(unix)]
    virtual_input_enabled: Vec<Option<Arc<AtomicBool>>>,
    from: Vec<Option<usize>>,
}

/// The ends of the slots in [`IoInputs`] that the driver keeps. Only those of the new inputs are
/// used.
pub struct IoInputHandles {
    pub(super) resets: Vec<Option<Arc<AtomicU64>>>,
    pub(super) enabled: Vec<Option<Arc<AtomicBool>>>,
    pub(super) producers: Vec<Option<CaptureProducer>>,
}

impl IoInputHandles {
    /// Producer of the new input `index`.
    #[must_use]
    pub fn producer(&self, index: usize) -> Option<&CaptureProducer> {
        self.producers.get(index)?.as_ref()
    }

    /// Counter that makes the slot of the new input `index` start anew when it grows.
    #[must_use]
    pub fn reset_handle(&self, index: usize) -> Option<&Arc<AtomicU64>> {
        self.resets.get(index)?.as_ref()
    }

    /// Switch of the slot of the new input `index`.
    #[must_use]
    pub fn enabled_flag(&self, index: usize) -> Option<&Arc<AtomicBool>> {
        self.enabled.get(index)?.as_ref()
    }
}

impl IoInputs {
    /// Makes the slots for `config` as a start with this block and capture period does. `from` has the
    /// old number of each input that stays. The slots of the others are OFF until their devices are
    /// open.
    #[must_use]
    pub fn new(
        config: &VoxidConfig,
        from: &[Option<usize>],
        block_frames: usize,
        capture_period_frames: usize,
    ) -> (Self, IoInputHandles) {
        let frames = block_frames.max(64);
        let mut slots = build_asrc_slot_configs_with_period(
            config,
            frames,
            capture_period_frames.max(64),
            true,
            config.audio.capture_block_policy,
            // The input with the other profile is never a new one: that takes a restart.
            MacOsCaptureProfile::Legacy,
        );
        for slot in &mut slots {
            slot.enabled = false;
        }
        let pool = CaptureBridgePool::new(&slots, frames);
        let count = 0..config.inputs.len();
        let handles = IoInputHandles {
            resets: count.clone().map(|i| pool.slot_reset_handle(i)).collect(),
            enabled: count.clone().map(|i| pool.slot_enabled_handle(i)).collect(),
            producers: count.map(|i| pool.producer(i)).collect(),
        };
        let inputs = Self {
            slots: pool.into_slots(),
            #[cfg(unix)]
            virtual_input_enabled: vec![None; config.inputs.len()],
            from: from.to_vec(),
        };
        (inputs, handles)
    }

    pub(crate) fn swap_slots_of(&mut self, pool: &mut CaptureBridgePool) {
        pool.swap_slots(&mut self.slots, &self.from);
    }

    /// A virtual input always stays, and its route has no number.
    #[cfg(unix)]
    pub(super) fn swap_virtual_switches(&mut self, switches: &mut Vec<Option<Arc<AtomicBool>>>) {
        move_kept(&mut self.virtual_input_enabled, switches, &self.from);
        std::mem::swap(switches, &mut self.virtual_input_enabled);
    }

    /// Gives `direct` the new numbers. No new input gets its sound from the master stream.
    pub(super) fn renumber_direct_slots(&self, direct: &mut [bool; MAX_IO_SLOTS]) {
        *direct = renumbered(direct, &self.from);
    }
}

pub(super) fn renumbered(
    flags: &[bool; MAX_IO_SLOTS],
    from: &[Option<usize>],
) -> [bool; MAX_IO_SLOTS] {
    let mut next = [false; MAX_IO_SLOTS];
    for (flag, old) in next.iter_mut().zip(from) {
        *flag = old.is_some_and(|old| flags.get(old).copied().unwrap_or(false));
    }
    next
}

/// Exchanges each place of `next` that has an old number in `from` with that place of `old`. What is
/// left in `old` belongs to inputs that are gone. Drops nothing.
pub(super) fn move_kept<T>(next: &mut [T], old: &mut [T], from: &[Option<usize>]) {
    for (place, from) in next.iter_mut().zip(from) {
        if let Some(kept) = from.and_then(|from| old.get_mut(from)) {
            std::mem::swap(place, kept);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::config::{InputDevice, InputSourceKind};
    use crate::engine::{AudioEngineRuntime, RuntimeMode};
    use crate::io::{DirectCallbackProcessor, IoClockMode, select_clock_plan_with_resolver};

    struct Counted<'a>(u32, &'a Cell<u32>);

    impl Drop for Counted<'_> {
        fn drop(&mut self) {
            self.1.set(self.1.get() + 1);
        }
    }

    #[test]
    fn adr0279_i1_moving_the_streams_closes_none_that_stays() {
        let drops = Cell::new(0);
        let mut old: Vec<_> = (0..4).map(|n| Some(Counted(n, &drops))).collect();
        // Number 1 is gone, one is new in front, and one is selected anew at the end.
        let from = [None, Some(0), Some(2), None];
        let mut next: Vec<Option<Counted<'_>>> = from.iter().map(|_| None).collect();
        move_kept(&mut next, &mut old, &from);
        let numbers = |streams: &[Option<Counted<'_>>]| -> Vec<Option<u32>> {
            streams.iter().map(|s| s.as_ref().map(|s| s.0)).collect()
        };
        assert_eq!(numbers(&next), [None, Some(0), Some(2), None]);
        assert_eq!(numbers(&old), [None, Some(1), None, Some(3)]);
        assert_eq!(drops.get(), 0);
        drop(old);
        assert_eq!(drops.get(), 2);
    }

    /// Runs `blocks` callbacks of 512 frames, before each of which every device delivers four times
    /// 128 frames, and returns how many frames wait in the slots after each.
    fn fills(
        processor: &mut DirectCallbackProcessor,
        producers: &[CaptureProducer],
        blocks: usize,
    ) -> Vec<Vec<usize>> {
        let frames = [[0.1_f32, -0.1]; 128];
        let mut master = vec![[0.0, 0.0]; 512];
        let mut fill = |_| {
            for producer in producers {
                for _ in 0..4 {
                    producer.push_stereo_frames(&frames);
                }
            }
            processor.process_callback(None, &mut master);
            let slots = 0..producers.len();
            slots
                .map(|slot| processor.pool.slot_available_frames(slot).unwrap())
                .collect()
        };
        (0..blocks).map(&mut fill).collect()
    }

    #[test]
    fn adr0279_i9_new_slot_is_like_one_from_the_start_and_the_others_do_not_change() {
        let config = |ids: &[&str]| {
            let mut config = VoxidConfig {
                monitor_device: Some("speaker".to_string()),
                ..Default::default()
            };
            config.audio.buffer_frames = 512;
            config.inputs = ids
                .iter()
                .map(|id| InputDevice {
                    source_kind: InputSourceKind::PhysicalDevice,
                    driver_device: Some(format!("uid-{id}")),
                    ..InputDevice::new(*id, *id)
                })
                .collect();
            config.normalized()
        };
        for period in [512, 128] {
            let start = |config: &VoxidConfig| {
                let graph =
                    AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                        .unwrap()
                        .into_graph();
                DirectCallbackProcessor::from_plan_with_capture_period(
                    graph,
                    config,
                    512,
                    period,
                    IoClockMode::OutputCallbackDirect,
                    &select_clock_plan_with_resolver(config, |_| None),
                    Arc::new(AtomicU64::new(0)),
                    Arc::default(),
                    true,
                    MacOsCaptureProfile::Legacy,
                )
            };
            let (one, two) = (config(&["b"]), config(&["a", "b"]));
            let mut whole = start(&two);
            let producers = [0, 1].map(|slot| whole.input_producer(slot).unwrap());
            let expected = fills(&mut whole, &producers, 400);

            let mut swapped = start(&one);
            let kept = swapped.input_producer(0).unwrap();
            fills(&mut swapped, std::slice::from_ref(&kept), 60);
            let (mut inputs, handles) = IoInputs::new(&two, &[None, Some(0)], 512, period);
            let before = swapped.pool.slot_available_frames(0);
            inputs.swap_slots_of(&mut swapped.pool);
            assert_eq!(swapped.pool.slot_available_frames(1), before);
            assert_eq!(swapped.pool.slot_shape(0), whole.pool.slot_shape(0));
            assert_eq!(swapped.pool.slot_shape(1), whole.pool.slot_shape(1));
            handles
                .enabled_flag(0)
                .unwrap()
                .store(true, Ordering::Release);
            let producers = [handles.producer(0).unwrap().clone(), kept];
            let after = fills(&mut swapped, &producers, 400);
            // The one that was there goes on as without the swap.
            for (after, expected) in after.iter().zip(&expected[60..]) {
                assert_eq!(after[1], expected[1], "period {period}");
            }
            let (new, first) = (after[399][0], expected[399][0]);
            assert!(new.abs_diff(first) <= 1, "period {period}: {new} {first}");
        }
    }

    #[test]
    fn adr0279_i9_xruns_of_a_gone_slot_still_count() {
        let mut config = VoxidConfig::default();
        config.inputs.push(InputDevice {
            source_kind: InputSourceKind::PhysicalDevice,
            ..InputDevice::new("a", "a")
        });
        let slots = crate::io::build_asrc_slot_configs(&config, 128, false);
        let mut pool = CaptureBridgePool::new(&slots, 128);
        let producer = pool.producer(0).unwrap();
        for _ in 0..400 {
            producer.push_stereo_frames(&[[0.0, 0.0]; 128]);
        }
        let xruns = pool.xrun_count();
        assert!(xruns > 0);
        let (mut inputs, _) = IoInputs::new(&config, &[None], 128, 128);
        inputs.swap_slots_of(&mut pool);
        assert_eq!(pool.xrun_count(), xruns);
    }
}
