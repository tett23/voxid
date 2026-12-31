//! What a change of the configuration needs of the I/O driver (root ADR 0279).

use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use std::collections::BTreeSet;

use super::input_swap::{IoInputHandles, IoInputs, move_kept};
use super::{AudioIoDriver, IoStartupOutcome, PlatformAudioIoDriver};
#[cfg(target_os = "macos")]
use super::{
    IoClockPlan, IoDriverBackend, MAX_IO_SLOTS, MacOsCaptureProfile, compute_updated_clock_plan,
    input_swap::renumbered,
};
use crate::config::VoxidConfig;
#[cfg(target_os = "macos")]
use crate::config::{InputDevice, InputSourceKind};
use crate::engine::{AudioEngineRuntime, AudioGraph, FaultedSourceKind};

/// I/O driver whose devices follow the configuration.
pub trait ReconfigurableIo {
    /// Closes all streams and returns the graph, unless none ran or it was lost.
    fn stop_streams(&mut self) -> Option<AudioGraph>;

    /// Opens the streams of `config`, whose virtual devices `runtime` knows.
    fn start_streams(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        runtime: &AudioEngineRuntime,
    ) -> IoStartupOutcome;

    /// Opens and closes devices by their numbers. Leaves the rest once a stream has lost its device
    /// (root ADR 0287).
    fn switch_devices(&mut self, inputs: &[(usize, bool)], outputs: &[(usize, bool)]);

    /// Whether a stream that stays open has lost its device.
    fn has_lost_stream(&self) -> bool;

    /// Whether the stream that drives the graph has lost its device.
    fn has_lost_master(&self) -> bool;

    /// Whether the inputs of `next` take a restart of all streams, or none of them runs.
    fn must_restart_for(&self, next: &VoxidConfig) -> bool;

    /// Makes the slots for the inputs of `config`, with the block and the capture period of the
    /// running streams. `from` is the old number of each input that stays.
    fn new_inputs(
        &self,
        config: &VoxidConfig,
        from: &[Option<usize>],
    ) -> (IoInputs, IoInputHandles);

    /// Takes the numbers of `config` over after the audio thread did. The streams of the inputs that
    /// are gone stay open until [`Self::close_ending_inputs`], and the new inputs are OFF.
    fn adopt_inputs(
        &mut self,
        config: &VoxidConfig,
        from: &[Option<usize>],
        handles: IoInputHandles,
    );

    /// Whether a stream that waits for [`Self::close_ending_inputs`] has lost its device.
    fn has_lost_ending_input(&self) -> bool;

    fn close_ending_inputs(&mut self);

    fn now(&self) -> Instant;

    /// Lets the audio thread go on for about a millisecond.
    fn wait_a_moment(&mut self);
}

impl ReconfigurableIo for PlatformAudioIoDriver {
    fn stop_streams(&mut self) -> Option<AudioGraph> {
        self.stop().ok().flatten()
    }

    fn start_streams(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        runtime: &AudioEngineRuntime,
    ) -> IoStartupOutcome {
        #[cfg(target_os = "linux")]
        self.set_virtual_device_ids(runtime.virtual_backend_device_ids().clone());
        #[cfg(any(unix, target_os = "windows"))]
        self.set_virtual_slots(runtime.virtual_slot_map());
        #[cfg(not(any(unix, target_os = "windows")))]
        let _ = runtime;
        let resized = self.set_block_frames(config.audio.buffer_frames as usize);
        let mut outcome =
            self.start_with_config_and_fallback(graph, config, "audio driver config reload");
        if let Err(err) = resized {
            let warning = format!("failed to update audio driver block frames ({err})");
            outcome.warnings.insert(0, warning);
        }
        outcome
    }

    fn switch_devices(&mut self, inputs: &[(usize, bool)], outputs: &[(usize, bool)]) {
        self.switch_devices(inputs, outputs);
    }

    fn has_lost_stream(&self) -> bool {
        self.has_lost_stream()
    }

    fn has_lost_master(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.has_lost_master_output();
        #[cfg(not(target_os = "macos"))]
        false
    }

    fn must_restart_for(&self, next: &VoxidConfig) -> bool {
        if !self.is_running() {
            return true;
        }
        #[cfg(target_os = "macos")]
        return self.inputs_need_restart(next, |config| {
            compute_updated_clock_plan(config, crate::io_macos::default_device_uid, |uid| {
                crate::io_macos::full_duplex_device_sample_rate_hz(uid)
                    .is_some_and(crate::io_macos::should_fallback_full_duplex_for_sample_rate)
            })
        });
        #[cfg(not(target_os = "macos"))]
        {
            let _ = next;
            false
        }
    }

    fn new_inputs(
        &self,
        config: &VoxidConfig,
        from: &[Option<usize>],
    ) -> (IoInputs, IoInputHandles) {
        #[cfg(target_os = "macos")]
        let period = self.capture_period_frames;
        #[cfg(not(target_os = "macos"))]
        let period = self.block_frames;
        IoInputs::new(config, from, self.block_frames, period)
    }

    fn adopt_inputs(
        &mut self,
        config: &VoxidConfig,
        from: &[Option<usize>],
        handles: IoInputHandles,
    ) {
        let kept: Vec<&str> = from
            .iter()
            .flatten()
            .filter_map(|old| self.input_configs.get(*old))
            .map(|input| input.id.as_str())
            .collect();
        let gone: Vec<String> = self
            .input_configs
            .iter()
            .filter(|input| !kept.contains(&input.id.as_str()))
            .map(|input| input.id.clone())
            .collect();

        let mut next = config.clone();
        for (input, old) in next.inputs.iter_mut().zip(from) {
            let old = old.and_then(|old| self.input_configs.get(old));
            input.enabled = old.is_some_and(|old| old.enabled);
        }
        if let Some(running) = &self.active_config {
            for output in &mut next.outputs {
                if let Some(old) = running.outputs.iter().find(|old| old.id == output.id) {
                    output.enabled = old.enabled;
                }
            }
        }
        #[cfg(target_os = "macos")]
        self.renumber_streams(from, handles.producers);
        let IoInputHandles {
            mut resets,
            mut enabled,
            ..
        } = handles;
        move_kept(&mut resets, &mut self.slot_reset_handles, from);
        self.slot_reset_handles = resets;
        move_kept(&mut enabled, &mut self.slot_enabled_handles, from);
        self.slot_enabled_handles = enabled;
        #[cfg(any(unix, target_os = "windows"))]
        {
            let mut switches = vec![None; from.len()];
            move_kept(&mut switches, &mut self.virtual_input_enabled, from);
            self.virtual_input_enabled = switches;
        }
        self.input_configs.clone_from(&next.inputs);
        self.active_config = Some(next);

        for id in &gone {
            self.clear_faulted_device(id, FaultedSourceKind::Input);
            #[cfg(target_os = "macos")]
            self.forget_device(FaultedSourceKind::Input, id);
        }
        self.capture_stream_metrics
            .retain(|metrics| !gone.contains(&metrics.input_id));
        // Last, as the engine host lists the absent devices anew when it changes.
        self.stream_epoch += 1;
    }

    fn has_lost_ending_input(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.ending_inputs.iter().any(|stream| {
            let watch = stream.watch();
            watch.is_some_and(|watch| watch.loss().is_some())
        });
        #[cfg(not(target_os = "macos"))]
        false
    }

    fn close_ending_inputs(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.ending_inputs.clear();
            self.refresh_input_latency();
        }
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wait_a_moment(&mut self) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(target_os = "macos")]
impl PlatformAudioIoDriver {
    /// Inputs are compared by `id`, as their numbers may move. While the timer runs, the devices of
    /// the master stream are absent, and there is nothing to compare.
    fn inputs_need_restart(
        &self,
        next: &VoxidConfig,
        plan_of: impl FnOnce(&VoxidConfig) -> IoClockPlan,
    ) -> bool {
        let is_direct = matches!(
            self.backend,
            IoDriverBackend::MacOsDirect { .. } | IoDriverBackend::MacOsFullDuplex { .. }
        );
        let (Some(plan), Some(running)) = (&self.active_clock_plan, &self.active_config) else {
            return false;
        };
        if !is_direct {
            return false;
        }
        let next_plan = plan_of(&self.with_remembered_devices(next));
        if plan.mode != next_plan.mode
            || direct_inputs(running, &plan.direct_input_slots)
                != direct_inputs(next, &next_plan.direct_input_slots)
        {
            return true;
        }
        // Opening the tap of the whole system would change the profile, and that restarts all.
        let taps = |config: &VoxidConfig| -> Vec<InputDevice> {
            let inputs = config.inputs.iter();
            inputs
                .filter(|i| i.enabled && i.source_kind == InputSourceKind::SystemAudio)
                .cloned()
                .collect()
        };
        let source =
            |i: &InputDevice| (i.id.clone(), i.driver_device.clone(), i.mute_system_output);
        let (now, then) = (taps(running), taps(next));
        if now.iter().map(source).eq(then.iter().map(source)) {
            return false;
        }
        let from: Vec<Option<usize>> = next
            .inputs
            .iter()
            .map(|input| running.inputs.iter().position(|old| old.id == input.id))
            .collect();
        self.capture_profile_changed_from(self.capture_profile.renumbered(&from), next, &next_plan)
    }

    fn renumber_streams(
        &mut self,
        from: &[Option<usize>],
        mut producers: Vec<Option<super::CaptureProducer>>,
    ) {
        move_kept(&mut producers, &mut self.input_producers, from);
        self.input_producers = producers;
        self.direct_input_slots = renumbered(&self.direct_input_slots, from);
        if let Some(plan) = &mut self.active_clock_plan {
            plan.direct_input_slots = renumbered(&plan.direct_input_slots, from);
        }
        self.capture_profile = self.capture_profile.renumbered(from);
        if let Some(streams) = self.input_streams_mut() {
            let mut next: Vec<_> = from.iter().map(|_| None).collect();
            move_kept(&mut next, streams, from);
            let gone = std::mem::replace(streams, next);
            self.ending_inputs.extend(gone.into_iter().flatten());
        }
    }
}

#[cfg(target_os = "macos")]
fn direct_inputs<'a>(config: &'a VoxidConfig, slots: &[bool; MAX_IO_SLOTS]) -> BTreeSet<&'a str> {
    let inputs = config.inputs.iter().zip(slots);
    inputs
        .filter(|(_, is_direct)| **is_direct)
        .map(|(input, _)| input.id.as_str())
        .collect()
}

#[cfg(target_os = "macos")]
impl MacOsCaptureProfile {
    /// The same profile with the new number of its input.
    fn renumbered(self, from: &[Option<usize>]) -> Self {
        match self.slot() {
            None => self,
            Some(slot) => from
                .iter()
                .position(|old| *old == Some(slot))
                .map_or(Self::Legacy, Self::validated),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{InputDevice, InputSourceKind, OutputDevice, VoxidConfig};
    use crate::engine::{ReconcilePlan, RuntimeMode, commit_config_on_runtime};

    fn mic(id: &str, enabled: bool) -> InputDevice {
        InputDevice {
            source_kind: InputSourceKind::PhysicalDevice,
            driver_device: Some(format!("uid-{id}")),
            enabled,
            ..InputDevice::new(id, id)
        }
    }

    /// The timer thread makes the swap as the callbacks do. The new input is OFF, so no device is
    /// opened here.
    #[test]
    fn adr0279_i1_timer_thread_goes_on_through_a_swap() {
        let mut config = VoxidConfig::default();
        config.inputs.push(mic("in-2", false));
        config.outputs.push(OutputDevice::new("main", "Main"));
        let mut runtime =
            AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon).unwrap();
        let config = runtime.config().clone();
        let mut driver = PlatformAudioIoDriver::new(128);
        let graph = runtime.take_graph().unwrap();
        assert!(driver.start_timer_fallback(graph, &config).is_ok());
        // A busy machine may hold the thread up for longer than the swap waits.
        let has_swapped = (0..10).any(|_| {
            let mut next = config.clone();
            commit_config_on_runtime(&mut runtime, next.clone(), Some(&mut driver)).unwrap();
            next.inputs.push(mic("in-1", false));
            let plan = commit_config_on_runtime(&mut runtime, next, Some(&mut driver)).unwrap();
            matches!(plan, ReconcilePlan::InputTopology(_))
        });
        assert!(has_swapped);
        assert!(driver.is_running());
        let ids: Vec<&str> = driver.input_configs.iter().map(|i| &*i.id).collect();
        assert_eq!(ids, ["in-1", "in-2"]);
        assert_eq!(runtime.config().inputs.len(), 2);
        let _ = driver.stop();
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use std::sync::Arc;

        use super::*;
        use crate::engine::{FaultReasonKind, FaultedDeviceEntry};
        use crate::io::tests::{driver_with_open_devices, driver_with_remembered_devices};
        use crate::io::{IoClockMode, select_clock_plan_with_resolver};

        fn config_of(ids: &[&str]) -> VoxidConfig {
            let inputs = ids.iter().map(|id| mic(id, true)).collect();
            let mut config = VoxidConfig {
                inputs,
                ..VoxidConfig::default()
            };
            for id in ["speakers", "headphones"] {
                config.outputs.push(OutputDevice {
                    target_kind: crate::config::OutputTargetKind::PhysicalDevice,
                    driver_device: Some(format!("uid-{id}")),
                    ..OutputDevice::new(id, id)
                });
            }
            config.normalized()
        }

        fn fault(id: &str) -> FaultedDeviceEntry {
            FaultedDeviceEntry {
                device_id: id.to_string(),
                display_name: id.to_string(),
                source_kind: FaultedSourceKind::Input,
                direction: None,
                driver_device: None,
                reason_kind: FaultReasonKind::DeviceNotFound,
                raw_error: String::new(),
            }
        }

        fn opened(driver: &PlatformAudioIoDriver) -> Vec<Option<String>> {
            let streams = driver.input_streams().iter();
            streams
                .map(|stream| {
                    let watch = stream.as_ref()?.watch()?;
                    watch.opened_uid().map(str::to_string)
                })
                .collect()
        }

        #[test]
        fn adr0279_i1_i6_streams_and_records_follow_the_ids() {
            let mut config = config_of(&["b", "c", "d"]);
            config.inputs[0].driver_device = None;
            config.inputs[2].driver_device = None;
            let mut driver = driver_with_remembered_devices(&config);
            for (index, id) in ["b", "c", "d"].into_iter().enumerate() {
                let input = driver.input_configs[index].clone();
                let uid = format!("opened-in-{index}");
                driver.remember_device(
                    crate::io::DeviceKey::new(FaultedSourceKind::Input, id),
                    input.driver_device.as_deref(),
                    Some(&uid),
                );
                driver.record_faulted_device(fault(id));
            }
            driver.lose("b");
            assert!(driver.has_lost_stream());
            driver.capture_profile = MacOsCaptureProfile::validated(2);
            driver.direct_input_slots[2] = true;
            let kept_switch = driver.slot_enabled_handles[2].clone().unwrap();
            let epoch = driver.stream_epoch;

            // `b` is gone, `c` is selected anew, and `a` is new.
            let next = config_of(&["a", "c", "d"]);
            let from = [None, None, Some(2)];
            let (_inputs, handles) = driver.new_inputs(&next, &from);
            driver.adopt_inputs(&next, &from, handles);

            assert_eq!(
                opened(&driver),
                [None, None, Some("opened-in-2".to_string())]
            );
            let running = driver.active_config.as_ref().unwrap();
            assert_eq!(running.inputs, driver.input_configs);
            let on: Vec<(&str, bool)> =
                running.inputs.iter().map(|i| (&*i.id, i.enabled)).collect();
            assert_eq!(on, [("a", false), ("c", false), ("d", true)]);
            let switch = driver.slot_enabled_handles[2].as_ref().unwrap();
            assert!(Arc::ptr_eq(switch, &kept_switch));
            assert_eq!(driver.slot_reset_handles.len(), 3);
            assert_eq!(driver.input_producers.len(), 3);
            assert_eq!(driver.capture_profile.slot(), Some(2));
            assert_eq!(driver.direct_input_slots[..4], [false, false, true, false]);
            let faults: Vec<&str> = driver
                .faulted_devices
                .iter()
                .map(|f| &*f.device_id)
                .collect();
            assert_eq!(faults, ["d"]);
            let remembered = driver.with_remembered_devices(&config);
            assert_eq!(remembered.inputs[0].driver_device, None);
            assert_eq!(
                remembered.inputs[2].driver_device.as_deref(),
                Some("opened-in-2")
            );
            assert!(driver.stream_epoch > epoch);

            // The lost stream is one of those that are to be closed.
            assert!(!driver.has_lost_stream());
            assert!(driver.has_lost_ending_input());
            assert_eq!(driver.ending_inputs.len(), 2);
            driver.close_ending_inputs();
            assert!(!driver.has_lost_ending_input());
        }

        #[test]
        fn adr0279_i7_only_other_direct_inputs_need_a_restart() {
            let plan_of = |config: &VoxidConfig| select_clock_plan_with_resolver(config, |_| None);
            let mut config = config_of(&["b", "c"]);
            config.inputs[1].driver_device = Some("uid-headphones".to_string());
            config.monitor_device = Some("uid-headphones".to_string());
            let mut driver = driver_with_open_devices(&config);
            let plan = plan_of(&config);
            assert_eq!(plan.mode, IoClockMode::FullDuplexCallback);
            driver.active_clock_plan = Some(plan);

            // The direct input only gets another number.
            let mut next = config.clone();
            next.inputs.insert(0, mic("a", true));
            assert!(!driver.inputs_need_restart(&next, plan_of));
            let mut without = config.clone();
            without.inputs.remove(1);
            assert!(driver.inputs_need_restart(&without, plan_of));
            next.inputs[0].driver_device = Some("uid-headphones".to_string());
            assert!(driver.inputs_need_restart(&next, plan_of));
            next.inputs[0].enabled = false;
            assert!(!driver.inputs_need_restart(&next, plan_of));
            // A driver that does not run opens all.
            assert!(PlatformAudioIoDriver::new(128).must_restart_for(&next));
        }

        #[test]
        fn adr0279_i4_profile_keeps_its_input() {
            let profile = MacOsCaptureProfile::validated(1);
            let slot = |from: &[Option<usize>]| profile.renumbered(from).slot();
            assert_eq!(slot(&[None, Some(0), Some(1)]), Some(2));
            assert_eq!(slot(&[Some(0)]), None);
        }
    }
}
