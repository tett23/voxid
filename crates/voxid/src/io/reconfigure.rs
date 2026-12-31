//! What a change of the configuration needs of the I/O driver (root ADR 0279).

use std::time::{Duration, Instant};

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
    fn must_restart_for(
        &self,
        committed: &VoxidConfig,
        next: &VoxidConfig,
        from: &[Option<usize>],
    ) -> bool;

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

    fn must_restart_for(
        &self,
        committed: &VoxidConfig,
        next: &VoxidConfig,
        from: &[Option<usize>],
    ) -> bool {
        if !self.is_running() {
            return true;
        }
        #[cfg(target_os = "macos")]
        return self.inputs_need_restart(
            committed,
            next,
            from,
            |config| {
                compute_updated_clock_plan(config, crate::io_macos::default_device_uid, |uid| {
                    crate::io_macos::full_duplex_device_sample_rate_hz(uid)
                        .is_some_and(crate::io_macos::should_fallback_full_duplex_for_sample_rate)
                })
            },
            crate::io_macos::MacOsDirectOutputDriver::validated_output,
        );
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (committed, next, from);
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
    /// `from` is the old number of each input that stays. Such an input counts as ON or OFF as the
    /// driver has it, unless the change switches it: one that did not open is no difference.
    /// While the timer runs, the devices of the master stream are absent, and there is nothing to
    /// compare.
    fn inputs_need_restart(
        &self,
        committed: &VoxidConfig,
        next: &VoxidConfig,
        from: &[Option<usize>],
        plan_of: impl FnOnce(&VoxidConfig) -> IoClockPlan,
        probe: impl FnOnce(&crate::io_macos::MacOsDirectOutputDriver) -> (bool, Option<(u32, u32)>),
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
        // The input of the validated profile is gone or selected anew. The new slots are not made for
        // the profile, and the output would keep its cycle usage.
        if self.capture_profile.slot().is_some()
            && self.capture_profile.renumbered(from).slot().is_none()
        {
            return true;
        }
        let mut next = next.clone();
        for (input, old) in next.inputs.iter_mut().zip(from) {
            let Some(old) = *old else { continue };
            let is_on = |config: &VoxidConfig| config.inputs.get(old).map(|input| input.enabled);
            if is_on(committed) == Some(input.enabled) {
                input.enabled = is_on(running).unwrap_or(input.enabled);
            }
        }
        let next = &next;
        let next_plan = plan_of(&self.with_remembered_devices(next));
        // An input that is selected anew loses its place in the master stream, too.
        let kept = renumbered(&plan.direct_input_slots, from);
        let count = |slots: &[bool; MAX_IO_SLOTS]| slots.iter().filter(|is_on| **is_on).count();
        if plan.mode != next_plan.mode
            || kept != next_plan.direct_input_slots
            || count(&kept) != count(&plan.direct_input_slots)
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
        self.capture_profile_changed_with(
            self.capture_profile.renumbered(from),
            next,
            &next_plan,
            probe,
        )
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
impl MacOsCaptureProfile {
    /// The same profile with the new number of its input, or `Legacy` when that does not stay.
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
pub(crate) mod tests {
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

    /// Old number of each input of `next` that stays, as the plan has it.
    #[cfg(target_os = "macos")]
    fn from_of(committed: &VoxidConfig, next: &VoxidConfig) -> Vec<Option<usize>> {
        match crate::engine::EngineReconciler::diff(committed, next).unwrap() {
            ReconcilePlan::InputTopology(plan) => plan.inputs().to_vec(),
            other => panic!("{other:?}"),
        }
    }

    /// A driver whose audio thread goes on by `beat`. It never opens all devices again, as that
    /// would open those of this machine: its time runs so slowly that no swap comes too late.
    pub(crate) struct Driven<'a> {
        driver: &'a mut PlatformAudioIoDriver,
        beat: fn(&mut PlatformAudioIoDriver),
        since: Instant,
    }

    impl<'a> Driven<'a> {
        pub(crate) fn new(
            driver: &'a mut PlatformAudioIoDriver,
            beat: fn(&mut PlatformAudioIoDriver),
        ) -> Self {
            let since = Instant::now();
            Self {
                driver,
                beat,
                since,
            }
        }
    }

    impl ReconfigurableIo for Driven<'_> {
        fn stop_streams(&mut self) -> Option<AudioGraph> {
            panic!("the streams must go on");
        }

        fn start_streams(
            &mut self,
            _graph: AudioGraph,
            _config: &VoxidConfig,
            _runtime: &AudioEngineRuntime,
        ) -> IoStartupOutcome {
            unreachable!()
        }

        fn switch_devices(&mut self, inputs: &[(usize, bool)], outputs: &[(usize, bool)]) {
            self.driver.switch_devices(inputs, outputs);
        }

        fn has_lost_stream(&self) -> bool {
            self.driver.has_lost_stream()
        }

        fn has_lost_master(&self) -> bool {
            self.driver.has_lost_master()
        }

        fn must_restart_for(
            &self,
            committed: &VoxidConfig,
            next: &VoxidConfig,
            from: &[Option<usize>],
        ) -> bool {
            self.driver.must_restart_for(committed, next, from)
        }

        fn new_inputs(
            &self,
            config: &VoxidConfig,
            from: &[Option<usize>],
        ) -> (IoInputs, IoInputHandles) {
            self.driver.new_inputs(config, from)
        }

        fn adopt_inputs(
            &mut self,
            config: &VoxidConfig,
            from: &[Option<usize>],
            handles: IoInputHandles,
        ) {
            self.driver.adopt_inputs(config, from, handles);
        }

        fn has_lost_ending_input(&self) -> bool {
            self.driver.has_lost_ending_input()
        }

        fn close_ending_inputs(&mut self) {
            self.driver.close_ending_inputs();
        }

        fn now(&self) -> Instant {
            self.since + self.since.elapsed() / 1_000
        }

        fn wait_a_moment(&mut self) {
            (self.beat)(self.driver);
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
        let mut next = config.clone();
        next.inputs.push(mic("in-1", false));
        let mut io = Driven::new(&mut driver, |_| {
            std::thread::sleep(Duration::from_millis(1));
        });
        let plan = commit_config_on_runtime(&mut runtime, next, Some(&mut io)).unwrap();
        assert!(matches!(plan, ReconcilePlan::InputTopology(_)));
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
            driver.direct_input_slots[1] = true;
            let mut plan = select_clock_plan_with_resolver(&config, |_| None);
            plan.direct_input_slots = driver.direct_input_slots;
            driver.active_clock_plan = Some(plan);
            let kept_switch = driver.slot_enabled_handles[2].clone().unwrap();
            let epoch = driver.stream_epoch;

            // `b` is gone, `c` is selected anew, and `a` is new.
            let next = config_of(&["a", "c", "d"]);
            let from = [None, None, Some(2)];
            let (_inputs, handles) = driver.new_inputs(&next, &from);
            driver.adopt_inputs(&next, &from, handles);

            assert_eq!(
                driver.opened_inputs(),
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
            let plan = driver.active_clock_plan.as_ref().unwrap();
            assert_eq!(plan.direct_input_slots, driver.direct_input_slots);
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
            let need = |driver: &PlatformAudioIoDriver, next: &VoxidConfig| {
                let from = from_of(&config, next);
                driver.inputs_need_restart(&config, next, &from, plan_of, |_| (false, None))
            };
            assert!(!need(&driver, &next));
            let mut anew = config.clone();
            anew.inputs[1].mute_system_output = !anew.inputs[1].mute_system_output;
            assert!(need(&driver, &anew));
            let mut without = config.clone();
            without.inputs.remove(1);
            assert!(need(&driver, &without));
            next.inputs[0].driver_device = Some("uid-headphones".to_string());
            assert!(need(&driver, &next));
            next.inputs[0].enabled = false;
            assert!(!need(&driver, &next));
            // A driver that does not run opens all.
            assert!(PlatformAudioIoDriver::new(128).must_restart_for(
                &config,
                &next,
                &from_of(&config, &next)
            ));
        }

        /// A driver on a 44.1 kHz output with the validated tap of `system`, and its configuration.
        fn driver_with_validated_tap() -> (VoxidConfig, PlatformAudioIoDriver) {
            let mut config = config_of(&["b", "system"]);
            config.inputs[1].source_kind = InputSourceKind::SystemAudio;
            config.inputs[1].driver_device = None;
            config.audio.buffer_frames = 512;
            config.audio.capture_block_policy = crate::config::CaptureBlockPolicy::MatchOutput;
            let config = config.normalized();
            let mut driver = driver_with_open_devices(&config);
            driver.block_frames = 512;
            driver.process_taps_enabled = true;
            driver.capture_profile = MacOsCaptureProfile::validated(1);
            driver.active_clock_plan = Some(select_clock_plan_with_resolver(&config, |_| None));
            (config, driver)
        }

        /// Whether `change` opens all devices again on an output that lets the validated tap run.
        fn restarts(
            driver: &PlatformAudioIoDriver,
            config: &VoxidConfig,
            change: impl FnOnce(&mut VoxidConfig),
        ) -> bool {
            let mut next = config.clone();
            change(&mut next);
            let next = next.normalized();
            driver.inputs_need_restart(
                config,
                &next,
                &from_of(config, &next),
                |config| select_clock_plan_with_resolver(config, |_| None),
                |_| (true, Some((512, 44_100))),
            )
        }

        #[test]
        fn adr0279_i9_change_of_the_validated_tap_opens_all_again() {
            let (config, mut driver) = driver_with_validated_tap();
            let tap = |config: &mut VoxidConfig, id: &str| {
                config.inputs.push(InputDevice {
                    source_kind: InputSourceKind::SystemAudio,
                    ..InputDevice::new(id, id)
                });
            };
            assert!(!restarts(&driver, &config, |c| c
                .inputs
                .push(mic("a", true))));
            assert!(!restarts(&driver, &config, |c| {
                c.inputs.remove(0);
            }));
            // The cycle usage of the output belongs to the tap.
            assert!(restarts(&driver, &config, |c| {
                c.inputs.remove(1);
            }));
            assert!(restarts(&driver, &config, |c| {
                c.inputs[1].mute_system_output = !c.inputs[1].mute_system_output;
            }));
            assert!(restarts(&driver, &config, |c| {
                c.inputs.push(mic("a", true));
                c.inputs[1].enabled = false;
            }));
            assert!(restarts(&driver, &config, |c| tap(c, "tap")));

            // Without the profile, only a first tap would bring it.
            driver.capture_profile = MacOsCaptureProfile::Legacy;
            let mut two = config.clone();
            tap(&mut two, "tap");
            let two = two.normalized();
            driver.active_config = Some(two.clone());
            driver.input_configs.clone_from(&two.inputs);
            assert!(!restarts(&driver, &two, |c| tap(c, "zap")));
            assert!(restarts(&driver, &two, |c| {
                c.inputs.pop();
            }));
        }

        /// The device of `b` is the one of the master output, but did not open.
        #[test]
        fn adr0279_i7_input_that_did_not_open_is_no_reason_to_restart() {
            let plan_of = |config: &VoxidConfig| select_clock_plan_with_resolver(config, |_| None);
            let mut config = config_of(&["b", "c"]);
            config.inputs[0].driver_device = Some("uid-headphones".to_string());
            config.monitor_device = Some("uid-headphones".to_string());
            let mut driver = driver_with_open_devices(&config);
            let mut running = config.clone();
            running.inputs[0].enabled = false;
            driver.active_clock_plan = Some(plan_of(&running));
            driver.input_configs.clone_from(&running.inputs);
            driver.active_config = Some(running);

            let with_a = |c: &mut VoxidConfig| c.inputs.push(mic("a", true));
            assert!(!restarts(&driver, &config, with_a));
            // Switched ON by the same change, it needs one restart and no swap before that.
            let mut off = config.clone();
            off.inputs[0].enabled = false;
            assert!(restarts(&driver, &off, |c| {
                with_a(c);
                c.inputs[0].enabled = true;
            }));
        }

        #[test]
        fn adr0279_i9_new_slots_have_the_period_of_the_output() {
            let config = config_of(&["a", "b"]);
            let mut driver = driver_with_open_devices(&config);
            driver.block_frames = 512;
            driver.capture_period_frames = 128;
            let shape = |(mut inputs, _): (IoInputs, IoInputHandles)| {
                let mut pool = crate::capture::CaptureBridgePool::new(&[], 512);
                inputs.swap_slots_of(&mut pool);
                pool.slot_shape(0)
            };
            let from = [None, Some(1)];
            let slot = shape(driver.new_inputs(&config, &from));
            assert_eq!(slot, shape(IoInputs::new(&config, &from, 512, 128)));
            assert_ne!(slot, shape(IoInputs::new(&config, &from, 512, 512)));
        }

        #[test]
        fn adr0279_i4_profile_keeps_its_input() {
            let profile = MacOsCaptureProfile::validated(1);
            let slot = |from: &[Option<usize>]| profile.renumbered(from).slot();
            assert_eq!(slot(&[None, Some(0), Some(1)]), Some(2));
            // Removed, and selected anew. Either opens all again.
            assert_eq!(slot(&[Some(0)]), None);
            assert_eq!(slot(&[Some(0), None]), None);
        }
    }
}
