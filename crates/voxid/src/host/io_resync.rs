//! Brings the ON and OFF of the devices to the configuration after the I/O driver was away or had
//! a lost stream (root ADR 0287). Changes that arrived meanwhile reached only the configuration
//! and the command queue.

use crate::config::{InputSourceKind, VoxidConfig};
use crate::engine::{
    AudioEngineRuntime, AudioGraph, EngineError, FaultedDeviceEntry, FaultedSourceKind,
};
use crate::io::{AudioIoDriver, PlatformAudioIoDriver};

use super::DaemonLogger;

/// What the resync needs of the I/O driver.
pub(super) trait SwitchableIo {
    /// The configuration of the last start, with ON and OFF as the driver has them.
    fn running_config(&self) -> Option<&VoxidConfig>;
    fn faulted_devices(&self) -> &[FaultedDeviceEntry];
    fn has_lost_stream(&self) -> bool;
    /// Whether switching to the ON and OFF of `next` takes a restart of all streams.
    fn needs_restart_for(&self, next: &VoxidConfig) -> bool;
    fn set_input_enabled(&mut self, index: usize, enabled: bool) -> Result<(), EngineError>;
    fn set_output_enabled(&mut self, index: usize, enabled: bool) -> Result<(), EngineError>;
    /// Closes all streams and opens those that are ON in `next`. `faults` belong to devices that
    /// `next` leaves OFF, and stay reported. Returns the graph when nothing could start, and an
    /// error when the streams gave no graph back to start with.
    fn restart_with(
        &mut self,
        next: &VoxidConfig,
        faults: &[FaultedDeviceEntry],
    ) -> Result<Option<AudioGraph>, EngineError>;
}

impl SwitchableIo for PlatformAudioIoDriver {
    fn running_config(&self) -> Option<&VoxidConfig> {
        self.running_config()
    }

    fn faulted_devices(&self) -> &[FaultedDeviceEntry] {
        self.faulted_devices()
    }

    fn has_lost_stream(&self) -> bool {
        self.has_lost_stream()
    }

    fn needs_restart_for(&self, next: &VoxidConfig) -> bool {
        let switches_system_audio = self.running_config().is_some_and(|running| {
            running.inputs.iter().zip(&next.inputs).any(|(now, then)| {
                now.source_kind == InputSourceKind::SystemAudio && now.enabled != then.enabled
            })
        });
        self.needs_restart_for(next, switches_system_audio)
    }

    fn set_input_enabled(&mut self, index: usize, enabled: bool) -> Result<(), EngineError> {
        self.set_input_enabled(index, enabled)
    }

    fn set_output_enabled(&mut self, index: usize, enabled: bool) -> Result<(), EngineError> {
        self.set_output_enabled(index, enabled)
    }

    fn restart_with(
        &mut self,
        next: &VoxidConfig,
        faults: &[FaultedDeviceEntry],
    ) -> Result<Option<AudioGraph>, EngineError> {
        let graph = self.stop()?.ok_or(EngineError::NotRunning)?;
        let outcome = self.start_with_config_and_fallback(graph, next, "audio driver resync");
        self.restore_faulted_devices(faults);
        self.record_warnings(outcome.warnings);
        Ok(outcome.unrecovered_graph)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Switch {
    kind: FaultedSourceKind,
    index: usize,
    id: String,
    enabled: bool,
}

/// Which switches a resync makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResyncPart {
    /// Only what turns off. A scene that waits may turn off what is to turn on.
    Off,
    All,
}

/// What a resync did.
#[derive(Default)]
pub(super) struct Resync {
    /// The devices that are as configured now.
    done: Vec<Switch>,
    /// Whether any stream was opened, closed, or tried to open.
    has_touched_devices: bool,
    /// Why the restart of all streams did not begin.
    error: Option<EngineError>,
    /// The graph, when a restart of all streams failed.
    unrecovered_graph: Option<AudioGraph>,
}

impl Resync {
    /// The line for `daemon.log`, or `None` when no device switched.
    fn log_line(&self) -> Option<String> {
        if self.done.is_empty() {
            return None;
        }
        let ids = |kind, enabled| {
            let switches = self.done.iter();
            let ids: Vec<&str> = switches
                .filter(|switch| switch.kind == kind && switch.enabled == enabled)
                .map(|switch| switch.id.as_str())
                .collect();
            ids.join(",")
        };
        Some(format!(
            "resynced inputs_off={} inputs_on={} outputs_off={} outputs_on={}",
            ids(FaultedSourceKind::Input, false),
            ids(FaultedSourceKind::Input, true),
            ids(FaultedSourceKind::OutputBus, false),
            ids(FaultedSourceKind::OutputBus, true),
        ))
    }
}

/// The devices of `io` that `wanted` has the other way round. A device that could not be opened is
/// left to root ADR 0259, which tries it again, unless it is OFF by now: the driver has it OFF
/// since the failure, but would still wait for it.
fn differing_switches(io: &impl SwitchableIo, wanted: &VoxidConfig) -> Vec<Switch> {
    let Some(running) = io.running_config() else {
        return Vec::new();
    };
    let inputs = running
        .inputs
        .iter()
        .enumerate()
        .filter_map(|(index, now)| {
            let input = wanted.inputs.iter().find(|input| input.id == now.id)?;
            let kind = FaultedSourceKind::Input;
            needs_switch(io, kind, &now.id, now.enabled, input.enabled).then(|| Switch {
                kind,
                index,
                id: now.id.clone(),
                enabled: input.enabled,
            })
        });
    let outputs = running
        .outputs
        .iter()
        .enumerate()
        .filter_map(|(index, now)| {
            let output = wanted.outputs.iter().find(|output| output.id == now.id)?;
            let kind = FaultedSourceKind::OutputBus;
            needs_switch(io, kind, &now.id, now.enabled, output.enabled).then(|| Switch {
                kind,
                index,
                id: now.id.clone(),
                enabled: output.enabled,
            })
        });
    inputs.chain(outputs).collect()
}

fn needs_switch(
    io: &impl SwitchableIo,
    kind: FaultedSourceKind,
    id: &str,
    is_on: bool,
    wants_on: bool,
) -> bool {
    let mut faults = io.faulted_devices().iter();
    let is_faulted = faults.any(|fault| fault.source_kind == kind && fault.device_id == id);
    if is_faulted {
        !wants_on
    } else {
        is_on != wants_on
    }
}

/// Opens and closes the devices whose ON or OFF differs from `wanted`: first every OFF, because an
/// open takes seconds at times. Stops as soon as a stream is lost; the caller comes again when that
/// stream is closed. When any of the switches takes a restart of all streams, one restart makes them
/// all, whatever `part` says.
pub(super) fn resync_switches(
    io: &mut impl SwitchableIo,
    wanted: &VoxidConfig,
    part: ResyncPart,
) -> Resync {
    let mut resync = Resync::default();
    let switches = differing_switches(io, wanted);
    let Some(mut next) = io.running_config().cloned() else {
        return resync;
    };
    if switches.is_empty() || io.has_lost_stream() {
        return resync;
    }
    // All together may need no restart although one on the way does, such as when the only capture
    // of the system audio moves to another input.
    let mut needs_restart = false;
    for enabled in [false, true] {
        for switch in switches.iter().filter(|switch| switch.enabled == enabled) {
            if switch.kind == FaultedSourceKind::Input {
                next.inputs[switch.index].enabled = enabled;
            } else {
                next.outputs[switch.index].enabled = enabled;
            }
            needs_restart = needs_restart || io.needs_restart_for(&next);
        }
    }
    if needs_restart {
        // A device that did not open or was lost is not tried again here.
        let faults: Vec<FaultedDeviceEntry> = io
            .faulted_devices()
            .iter()
            .filter(|fault| is_on(wanted, fault))
            .cloned()
            .collect();
        for fault in &faults {
            turn_off(&mut next, fault);
        }
        match io.restart_with(&next, &faults) {
            Ok(unrecovered_graph) => {
                resync.has_touched_devices = true;
                resync.unrecovered_graph = unrecovered_graph;
                resync.done = switches;
                resync.done.retain(|switch| has_switched(io, switch));
            }
            Err(err) => resync.error = Some(err),
        }
        return resync;
    }
    let stages: &[bool] = match part {
        ResyncPart::Off => &[false],
        ResyncPart::All => &[false, true],
    };
    for &enabled in stages {
        for switch in differing_switches(io, wanted) {
            if switch.enabled != enabled {
                continue;
            }
            if io.has_lost_stream() {
                return resync;
            }
            // A device that does not open is in the faults of the driver.
            let _ = match switch.kind {
                FaultedSourceKind::Input => io.set_input_enabled(switch.index, enabled),
                _ => io.set_output_enabled(switch.index, enabled),
            };
            resync.has_touched_devices = true;
            if has_switched(io, &switch) {
                resync.done.push(switch);
            }
        }
    }
    resync
}

/// Whether the driver has the device of `switch` ON or OFF as it should be, and open if ON.
fn has_switched(io: &impl SwitchableIo, switch: &Switch) -> bool {
    let Some(running) = io.running_config() else {
        return false;
    };
    let mut faults = io.faulted_devices().iter();
    let is_faulted =
        faults.any(|fault| fault.source_kind == switch.kind && fault.device_id == switch.id);
    let enabled = if switch.kind == FaultedSourceKind::Input {
        running.inputs.get(switch.index).map(|input| input.enabled)
    } else {
        let output = running.outputs.get(switch.index);
        output.map(|output| output.enabled)
    };
    enabled == Some(switch.enabled) && !(switch.enabled && is_faulted)
}

fn is_on(config: &VoxidConfig, fault: &FaultedDeviceEntry) -> bool {
    let id = &fault.device_id;
    match fault.source_kind {
        FaultedSourceKind::Input => config.inputs.iter().any(|i| i.id == *id && i.enabled),
        FaultedSourceKind::OutputBus => config.outputs.iter().any(|o| o.id == *id && o.enabled),
        _ => false,
    }
}

fn turn_off(config: &mut VoxidConfig, fault: &FaultedDeviceEntry) {
    let id = &fault.device_id;
    if fault.source_kind == FaultedSourceKind::Input {
        for input in config.inputs.iter_mut().filter(|i| i.id == *id) {
            input.enabled = false;
        }
    } else {
        for output in config.outputs.iter_mut().filter(|o| o.id == *id) {
            output.enabled = false;
        }
    }
}

/// Resyncs `driver` with the configuration of `runtime`. Returns whether it touched a device, even
/// if none switched.
pub(super) fn resync_driver(
    driver: &mut PlatformAudioIoDriver,
    runtime: &mut AudioEngineRuntime,
    logger: &mut DaemonLogger,
    part: ResyncPart,
) -> bool {
    let mut resync = resync_switches(driver, runtime.config(), part);
    if let Some(graph) = resync.unrecovered_graph.take() {
        runtime.restore_graph(graph);
    }
    if let Some(line) = resync.log_line() {
        logger.info("io_recovery", &line);
    }
    if let Some(err) = resync.error {
        logger.warn("io_recovery", &format!("resync did not start: {err}"));
    }
    resync.has_touched_devices
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{InputDevice, OutputDevice};
    use crate::engine::FaultReasonKind;

    /// Records what the resync does to the devices.
    struct FakeIo {
        config: VoxidConfig,
        faults: Vec<FaultedDeviceEntry>,
        calls: Vec<String>,
        fails_to_open: Vec<&'static str>,
        /// The device whose ON or OFF changes the clock plan.
        clock_device: Option<&'static str>,
        /// Devices with one capture in common, whose start or end restarts all streams.
        shares_capture: Vec<&'static str>,
        /// How many calls come before a stream is lost.
        calls_until_loss: Option<usize>,
        /// The restart gets no graph back, and does nothing.
        has_no_graph: bool,
    }

    impl FakeIo {
        fn new(config: VoxidConfig) -> Self {
            Self {
                config,
                faults: Vec::new(),
                calls: Vec::new(),
                fails_to_open: Vec::new(),
                clock_device: None,
                shares_capture: Vec::new(),
                calls_until_loss: None,
                has_no_graph: false,
            }
        }

        fn record(&mut self, id: &str, enabled: bool) {
            let word = if enabled { "on" } else { "off" };
            self.calls.push(format!("{word} {id}"));
        }

        fn fault(&mut self, id: &str, source_kind: FaultedSourceKind) {
            self.faults.push(FaultedDeviceEntry {
                device_id: id.to_string(),
                display_name: id.to_string(),
                source_kind,
                direction: None,
                driver_device: None,
                reason_kind: FaultReasonKind::DeviceNotFound,
                raw_error: "gone".to_string(),
            });
        }
    }

    fn is_enabled(config: &VoxidConfig, id: &str) -> bool {
        let inputs = config.inputs.iter().map(|i| (&i.id, i.enabled));
        let mut all = inputs.chain(config.outputs.iter().map(|o| (&o.id, o.enabled)));
        all.any(|(known, enabled)| known == id && enabled)
    }

    impl SwitchableIo for FakeIo {
        fn running_config(&self) -> Option<&VoxidConfig> {
            Some(&self.config)
        }

        fn faulted_devices(&self) -> &[FaultedDeviceEntry] {
            &self.faults
        }

        fn has_lost_stream(&self) -> bool {
            self.calls_until_loss.is_some_and(|n| self.calls.len() >= n)
        }

        fn needs_restart_for(&self, next: &VoxidConfig) -> bool {
            let captures = |cfg| self.shares_capture.iter().any(|id| is_enabled(cfg, id));
            self.clock_device
                .is_some_and(|id| is_enabled(&self.config, id) != is_enabled(next, id))
                || captures(&self.config) != captures(next)
        }

        fn set_input_enabled(&mut self, index: usize, enabled: bool) -> Result<(), EngineError> {
            let id = self.config.inputs[index].id.clone();
            self.record(&id, enabled);
            self.faults.retain(|fault| fault.device_id != id);
            if enabled && self.fails_to_open.contains(&id.as_str()) {
                self.fault(&id, FaultedSourceKind::Input);
                return Err(EngineError::Ipc("gone".to_string()));
            }
            self.config.inputs[index].enabled = enabled;
            Ok(())
        }

        fn set_output_enabled(&mut self, index: usize, enabled: bool) -> Result<(), EngineError> {
            let id = self.config.outputs[index].id.clone();
            self.record(&id, enabled);
            self.config.outputs[index].enabled = enabled;
            Ok(())
        }

        fn restart_with(
            &mut self,
            next: &VoxidConfig,
            faults: &[FaultedDeviceEntry],
        ) -> Result<Option<AudioGraph>, EngineError> {
            if self.has_no_graph {
                return Err(EngineError::NotRunning);
            }
            self.calls.push("restart".to_string());
            self.config = next.clone();
            self.faults = faults.to_vec();
            for id in self.fails_to_open.clone() {
                if is_enabled(next, id) {
                    self.fault(id, FaultedSourceKind::Input);
                }
            }
            Ok(None)
        }
    }

    /// `a`, `b`, and `x` are ON; `c` and `y` are OFF.
    fn config() -> VoxidConfig {
        let mut cfg = VoxidConfig::default();
        for id in ["a", "b", "c"] {
            cfg.inputs.push(InputDevice::new(id, id));
        }
        for id in ["x", "y"] {
            cfg.outputs.push(OutputDevice::new(id, id));
        }
        cfg.inputs[2].enabled = false;
        cfg.outputs[1].enabled = false;
        cfg
    }

    fn with(changes: &[(&str, bool)]) -> VoxidConfig {
        let mut cfg = config();
        for &(id, enabled) in changes {
            for input in cfg.inputs.iter_mut().filter(|i| i.id == id) {
                input.enabled = enabled;
            }
            for output in cfg.outputs.iter_mut().filter(|o| o.id == id) {
                output.enabled = enabled;
            }
        }
        cfg
    }

    #[test]
    fn adr0287_i1_toggles_during_recovery_reach_the_driver() {
        let mut io = FakeIo::new(config());
        let wanted = with(&[("a", false), ("c", true), ("x", false), ("y", true)]);
        let resync = resync_switches(&mut io, &wanted, ResyncPart::All);
        assert_eq!(io.config, wanted);
        assert_eq!(
            resync.log_line().as_deref(),
            Some("resynced inputs_off=a inputs_on=c outputs_off=x outputs_on=y")
        );
    }

    #[test]
    fn adr0287_i1_i2_only_changed_devices_are_touched() {
        let mut io = FakeIo::new(config());
        assert_eq!(
            resync_switches(&mut io, &config(), ResyncPart::All).log_line(),
            None
        );
        assert_eq!(io.calls, Vec::<String>::new());

        // The order and the other settings of the devices do not matter.
        let mut wanted = with(&[("c", true)]);
        wanted.inputs.reverse();
        wanted.inputs[1].gain_db = -3.0;
        resync_switches(&mut io, &wanted, ResyncPart::All);
        assert_eq!(io.calls, ["on c"]);

        let mut io = FakeIo::new(config());
        io.clock_device = Some("b");
        let wanted = with(&[("a", false), ("b", false), ("c", true)]);
        resync_switches(&mut io, &wanted, ResyncPart::All);
        assert_eq!(io.calls, ["restart"]);
        assert_eq!(io.config, wanted);
    }

    /// Turning `a` off ends the shared capture, and turning `c` on starts it again.
    #[test]
    fn adr0287_i2_restart_on_the_way_is_made_once() {
        let mut io = FakeIo::new(config());
        io.shares_capture = vec!["a", "c"];
        let wanted = with(&[("a", false), ("c", true)]);
        resync_switches(&mut io, &wanted, ResyncPart::All);
        assert_eq!(io.calls, ["restart"]);
        assert_eq!(io.config, wanted);
    }

    #[test]
    fn adr0287_i1_scene_changes_are_compared_again() {
        // The client turned `c` on and `a` off. The scene that waited turns `c` off again.
        let mut io = FakeIo::new(config());
        let wanted = with(&[("a", false), ("c", true)]);
        resync_switches(&mut io, &wanted, ResyncPart::Off);
        assert_eq!(io.calls, ["off a"]);
        let after_scene = with(&[("a", false)]);
        resync_switches(&mut io, &after_scene, ResyncPart::All);
        assert_eq!(io.calls, ["off a"]);

        // The scene has the devices in another order and turns `y` on.
        let mut io = FakeIo::new(config());
        resync_switches(&mut io, &wanted, ResyncPart::Off);
        let mut after_scene = with(&[("a", false), ("c", true), ("y", true)]);
        after_scene.inputs.reverse();
        resync_switches(&mut io, &after_scene, ResyncPart::All);
        assert_eq!(io.calls, ["off a", "on c", "on y"]);
    }

    #[test]
    fn adr0287_i3_off_is_applied_before_on_and_scene() {
        let mut io = FakeIo::new(config());
        resync_switches(
            &mut io,
            &with(&[("b", false), ("c", true), ("x", false)]),
            ResyncPart::All,
        );
        assert_eq!(io.calls, ["off b", "off x", "on c"]);
    }

    #[test]
    fn adr0287_i4_failed_open_is_tried_once() {
        let mut io = FakeIo::new(config());
        io.fails_to_open = vec!["c"];
        let wanted = with(&[("c", true)]);
        resync_switches(&mut io, &wanted, ResyncPart::All);
        resync_switches(&mut io, &wanted, ResyncPart::All);
        assert_eq!(io.calls, ["on c"]);
        assert_eq!(io.faults.len(), 1);

        // Neither does the restart for another device try it, and its fault stays.
        io.clock_device = Some("b");
        resync_switches(
            &mut io,
            &with(&[("b", false), ("c", true)]),
            ResyncPart::All,
        );
        assert_eq!(io.calls, ["on c", "restart"]);
        assert!(!is_enabled(&io.config, "c"));
        assert_eq!(io.faults.len(), 1);
    }

    #[test]
    fn adr0287_i1_device_turned_off_after_it_failed_is_not_waited_for() {
        let mut io = FakeIo::new(config());
        io.fault("c", FaultedSourceKind::Input);
        resync_switches(&mut io, &config(), ResyncPart::All);
        assert_eq!(io.calls, ["off c"]);
        assert_eq!(io.faults, []);
    }

    #[test]
    fn adr0287_i10_no_device_is_touched_while_losses_wait() {
        let wanted = with(&[("a", false), ("b", false), ("c", true)]);
        for clock_device in [None, Some("b")] {
            let mut io = FakeIo::new(config());
            io.clock_device = clock_device;
            io.calls_until_loss = Some(0);
            assert_eq!(
                resync_switches(&mut io, &wanted, ResyncPart::All).log_line(),
                None
            );
            assert_eq!(io.calls, Vec::<String>::new());
        }

        // A stream is lost after the first device.
        let mut io = FakeIo::new(config());
        io.calls_until_loss = Some(1);
        resync_switches(&mut io, &wanted, ResyncPart::All);
        assert_eq!(io.calls, ["off a"]);
        io.calls_until_loss = None;
        resync_switches(&mut io, &wanted, ResyncPart::All);
        assert_eq!(io.calls, ["off a", "off b", "on c"]);
    }

    #[test]
    fn adr0287_i1_log_names_only_devices_that_switched() {
        let mut io = FakeIo::new(config());
        io.fails_to_open = vec!["c"];
        let resync = resync_switches(
            &mut io,
            &with(&[("a", false), ("c", true)]),
            ResyncPart::All,
        );
        assert_eq!(io.calls, ["off a", "on c"]);
        assert_eq!(
            resync.log_line().as_deref(),
            Some("resynced inputs_off=a inputs_on= outputs_off= outputs_on=")
        );

        let mut io = FakeIo::new(config());
        io.fails_to_open = vec!["c"];
        let resync = resync_switches(&mut io, &with(&[("c", true)]), ResyncPart::All);
        assert_eq!(resync.log_line(), None);

        // The restart opens the others.
        let mut io = FakeIo::new(config());
        io.clock_device = Some("b");
        io.fails_to_open = vec!["c"];
        let resync = resync_switches(
            &mut io,
            &with(&[("b", false), ("c", true)]),
            ResyncPart::All,
        );
        assert_eq!(
            resync.log_line().as_deref(),
            Some("resynced inputs_off=b inputs_on= outputs_off= outputs_on=")
        );

        let mut io = FakeIo::new(config());
        io.clock_device = Some("b");
        io.has_no_graph = true;
        let resync = resync_switches(&mut io, &with(&[("b", false)]), ResyncPart::All);
        assert_eq!(resync.log_line(), None);
    }
}
