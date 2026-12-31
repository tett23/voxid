//! Physical devices that went away while [`PlatformAudioIoDriver`] uses them, and those it
//! could not open (root ADR 0259). When to close and reopen them is decided by the engine host.

use super::PlatformAudioIoDriver;
#[cfg(target_os = "macos")]
use super::{IoDriverBackend, open_macos_capture_stream};
use crate::config::VoxidConfig;
#[cfg(target_os = "macos")]
use crate::config::{InputDevice, InputSourceKind, OutputTargetKind};
use crate::engine::{EngineError, FaultedSourceKind};
#[cfg(target_os = "macos")]
use crate::engine::{FaultReasonKind, FaultedDeviceDirection, FaultedDeviceEntry};

/// How the loss of an open device was noticed first (root ADR 0259).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LossDetection {
    DeviceNotAlive,
    CurrentDeviceChanged,
    PeriodicCheck,
}

impl LossDetection {
    const ALL: [Self; 3] = [
        Self::DeviceNotAlive,
        Self::CurrentDeviceChanged,
        Self::PeriodicCheck,
    ];

    /// Non-zero code for an atomic; 0 is left for "not lost".
    pub(crate) const fn as_u8(self) -> u8 {
        match self {
            Self::DeviceNotAlive => 1,
            Self::CurrentDeviceChanged => 2,
            Self::PeriodicCheck => 3,
        }
    }

    pub(crate) fn from_u8(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.as_u8() == code)
    }

    /// Identifier used in `daemon.log`.
    pub(crate) const fn log_name(self) -> &'static str {
        match self {
            Self::DeviceNotAlive => "device_not_alive",
            Self::CurrentDeviceChanged => "current_device_changed",
            Self::PeriodicCheck => "periodic_check",
        }
    }
}

/// Physical devices that can be opened now (root ADR 0259).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UsableDevices {
    pub(crate) uids: Vec<String>,
    pub(crate) default_input: Option<String>,
    pub(crate) default_output: Option<String>,
}

/// Names one use of a physical device: its role and the id in the configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeviceKey {
    pub(crate) kind: FaultedSourceKind,
    pub(crate) id: String,
}

impl DeviceKey {
    pub(crate) fn new(kind: FaultedSourceKind, id: &str) -> Self {
        Self {
            kind,
            id: id.to_string(),
        }
    }
}

/// An open stream whose device went away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LostDevice {
    pub(crate) key: DeviceKey,
    pub(crate) uid: Option<String>,
    pub(crate) detected_by: &'static str,
}

/// A device in use, with its UID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenDevice {
    pub(crate) key: DeviceKey,
    pub(crate) uid: Option<String>,
}

/// A device that the configuration uses and the driver cannot use now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AbsentDevice {
    pub(crate) key: DeviceKey,
    /// Only this device may replace it; `None` waits for the OS default device, for a
    /// `System Default` that was never opened.
    pub(crate) uid: Option<String>,
    pub(crate) reason: String,
    /// The stream of the lost device is still open and silent.
    pub(crate) still_open: bool,
}

/// UIDs of the devices that `System Default` was opened on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DefaultDevices {
    enabled: bool,
    uids: Vec<(DeviceKey, String)>,
}

impl PlatformAudioIoDriver {
    /// Makes later starts open `System Default` on the device it was opened on before, until the
    /// user changes that device setting. Without this, an automatic restart after a loss would
    /// move the sound to whatever the OS chose next.
    pub(crate) const fn remember_default_devices(&mut self) {
        self.default_devices.enabled = true;
    }

    /// What `System Default` was opened on. The engine host hands it to the next driver when this one
    /// is lost (root ADR 0289).
    pub(crate) const fn default_devices(&self) -> &DefaultDevices {
        &self.default_devices
    }

    pub(crate) fn set_default_devices(&mut self, devices: DefaultDevices) {
        self.default_devices = devices;
    }

    /// Changes whenever a start or a configuration change may have opened or closed streams.
    pub(crate) const fn stream_epoch(&self) -> u64 {
        self.stream_epoch
    }

    /// The configuration of the last start, with the ON and OFF of each device as the driver has it.
    pub(crate) const fn running_config(&self) -> Option<&VoxidConfig> {
        self.active_config.as_ref()
    }

    /// Opens and closes the devices that a change of the configuration turned on or off, each given
    /// by its number. Leaves the rest once a stream has lost its device; the engine host brings
    /// them to the configuration after that stream is closed (root ADR 0287). A device that does
    /// not open is in `faulted_devices`.
    pub(crate) fn switch_devices(&mut self, inputs: &[(usize, bool)], outputs: &[(usize, bool)]) {
        for &(index, enabled) in inputs {
            if self.has_lost_stream() {
                return;
            }
            let _ = self.set_input_enabled(index, enabled);
        }
        for &(index, enabled) in outputs {
            if self.has_lost_stream() {
                return;
            }
            let _ = self.set_output_enabled(index, enabled);
        }
    }

    pub(crate) fn record_warnings(&mut self, warnings: Vec<String>) {
        self.warnings.extend(warnings);
    }
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::unused_self, clippy::needless_pass_by_ref_mut)]
impl PlatformAudioIoDriver {
    pub(crate) const fn check_devices(&self) {}

    pub(crate) const fn has_lost_stream(&self) -> bool {
        false
    }

    pub(crate) const fn needs_restart_for(
        &self,
        _next: &VoxidConfig,
        _switches_system_audio: bool,
    ) -> bool {
        false
    }

    pub(crate) const fn take_new_losses(&mut self) -> Vec<LostDevice> {
        Vec::new()
    }

    pub(crate) const fn absent_devices(&self) -> Vec<AbsentDevice> {
        Vec::new()
    }

    pub(crate) const fn open_devices(&self) -> Vec<OpenDevice> {
        Vec::new()
    }

    pub(crate) const fn close_lost_stream(&mut self, _key: &DeviceKey) {}

    pub(crate) const fn reopen_stream(&mut self, _key: &DeviceKey) -> Result<(), EngineError> {
        Ok(())
    }

    pub(crate) const fn record_master_output_missing(&mut self, _config: &VoxidConfig) {}
}

#[cfg(target_os = "macos")]
fn is_default_device(uid: Option<&str>) -> bool {
    uid.is_none_or(|uid| uid.is_empty() || uid == "System Default")
}

/// Key of the master physical output, chosen as in `select_clock_plan_with_resolver`.
#[cfg(target_os = "macos")]
fn master_output_key(config: &VoxidConfig) -> Option<DeviceKey> {
    let id = if config
        .monitor_device
        .as_deref()
        .is_some_and(|uid| !uid.is_empty())
    {
        "master-output"
    } else {
        config
            .outputs
            .iter()
            .find(|out| out.target_kind == OutputTargetKind::PhysicalDevice)?
            .id
            .as_str()
    };
    Some(DeviceKey::new(FaultedSourceKind::MasterOutput, id))
}

/// Device setting of `key`, or `None` when the configuration does not use such a device.
#[cfg(target_os = "macos")]
fn device_setting<'a>(
    config: &'a mut VoxidConfig,
    key: &DeviceKey,
) -> Option<&'a mut Option<String>> {
    match key.kind {
        FaultedSourceKind::Input => config
            .inputs
            .iter_mut()
            .find(|inp| inp.id == key.id && inp.source_kind == InputSourceKind::PhysicalDevice)
            .map(|inp| &mut inp.driver_device),
        FaultedSourceKind::OutputBus => config
            .outputs
            .iter_mut()
            .find(|out| out.id == key.id && out.target_kind == OutputTargetKind::PhysicalDevice)
            .map(|out| &mut out.driver_device),
        FaultedSourceKind::MasterOutput => {
            if master_output_key(config).as_ref() != Some(key) {
                return None;
            }
            if config
                .monitor_device
                .as_deref()
                .is_some_and(|uid| !uid.is_empty())
            {
                return Some(&mut config.monitor_device);
            }
            config
                .outputs
                .iter_mut()
                .find(|out| out.id == key.id)
                .map(|out| &mut out.driver_device)
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
impl PlatformAudioIoDriver {
    /// `config` with each remembered device in place of `System Default`.
    pub(super) fn with_remembered_devices(&self, config: &VoxidConfig) -> VoxidConfig {
        let mut config = config.clone();
        for (key, uid) in &self.default_devices.uids {
            if let Some(setting) = device_setting(&mut config, key)
                && is_default_device(setting.as_deref())
            {
                *setting = Some(uid.clone());
            }
        }
        config
    }

    /// Forgets the devices that `config` turned off or no longer leaves to the OS.
    pub(super) fn forget_changed_devices(&mut self, config: &VoxidConfig) {
        let mut config = config.clone();
        self.default_devices.uids.retain(|(key, _)| {
            let turned_off = match key.kind {
                FaultedSourceKind::Input => {
                    config.inputs.iter().any(|i| i.id == key.id && !i.enabled)
                }
                FaultedSourceKind::OutputBus => {
                    config.outputs.iter().any(|o| o.id == key.id && !o.enabled)
                }
                _ => false,
            };
            !turned_off
                && device_setting(&mut config, key)
                    .is_some_and(|setting| is_default_device(setting.as_deref()))
        });
    }

    pub(super) fn forget_device(&mut self, kind: FaultedSourceKind, id: &str) {
        self.default_devices
            .uids
            .retain(|(key, _)| !(key.kind == kind && key.id == id));
    }

    pub(super) fn remember_device(
        &mut self,
        key: DeviceKey,
        setting: Option<&str>,
        opened_uid: Option<&str>,
    ) {
        if let Some(uid) = opened_uid
            && self.default_devices.enabled
            && is_default_device(setting)
        {
            self.forget_device(key.kind, &key.id);
            self.default_devices.uids.push((key, uid.to_string()));
        }
    }

    pub(super) fn remember_input_device(
        &mut self,
        inp: &InputDevice,
        stream: &crate::io_macos::MacOsCaptureStream,
    ) {
        if let Some(watch) = stream.watch() {
            self.remember_device(
                DeviceKey::new(FaultedSourceKind::Input, &inp.id),
                inp.driver_device.as_deref(),
                watch.opened_uid(),
            );
        }
    }

    /// Remembers the device of the master stream that just started, also for the inputs that a
    /// full-duplex stream captures.
    pub(super) fn remember_master_device(&mut self, config: &VoxidConfig) {
        let Some(opened_uid) = self
            .master_watch()
            .and_then(|watch| watch.opened_uid())
            .map(str::to_string)
        else {
            return;
        };
        let direct_inputs = config
            .inputs
            .iter()
            .zip(self.direct_input_slots)
            .filter(|(_, direct)| *direct)
            .map(|(inp, _)| DeviceKey::new(FaultedSourceKind::Input, &inp.id));
        let mut config = config.clone();
        for key in master_output_key(&config)
            .into_iter()
            .chain(direct_inputs.collect::<Vec<_>>())
        {
            let setting = device_setting(&mut config, &key).and_then(|s| s.clone());
            self.remember_device(key, setting.as_deref(), Some(&opened_uid));
        }
    }

    const fn master_watch(&self) -> Option<&crate::io_macos::StreamWatch> {
        match &self.backend {
            IoDriverBackend::MacOsDirect { stream, .. } => Some(stream.watch()),
            IoDriverBackend::MacOsFullDuplex { stream, .. } => Some(stream.watch()),
            IoDriverBackend::Idle | IoDriverBackend::TimerThread { .. } => None,
        }
    }

    pub(super) fn has_lost_master_output(&self) -> bool {
        self.master_watch()
            .is_some_and(|watch| watch.loss().is_some())
    }

    pub(super) const fn input_streams(&self) -> &[Option<crate::io_macos::MacOsCaptureStream>] {
        match &self.backend {
            IoDriverBackend::Idle => &[],
            IoDriverBackend::TimerThread { keep_inputs, .. }
            | IoDriverBackend::MacOsDirect { keep_inputs, .. }
            | IoDriverBackend::MacOsFullDuplex { keep_inputs, .. } => keep_inputs.as_slice(),
        }
    }

    const fn extra_output_streams(&self) -> &[Option<crate::io_macos::MacOsOutputStream>] {
        match &self.backend {
            IoDriverBackend::Idle | IoDriverBackend::TimerThread { .. } => &[],
            IoDriverBackend::MacOsDirect {
                keep_extra_outputs, ..
            }
            | IoDriverBackend::MacOsFullDuplex {
                keep_extra_outputs, ..
            } => keep_extra_outputs.as_slice(),
        }
    }

    /// Every open physical stream with the watch of its device.
    fn watched_streams(&self) -> Vec<(DeviceKey, &crate::io_macos::StreamWatch)> {
        let master = self
            .active_config
            .as_ref()
            .and_then(master_output_key)
            .zip(self.master_watch());
        let inputs = self
            .input_configs
            .iter()
            .zip(self.input_streams())
            .filter_map(|(inp, stream)| {
                let watch = stream.as_ref()?.watch()?;
                Some((DeviceKey::new(FaultedSourceKind::Input, &inp.id), watch))
            });
        let outputs = self
            .output_configs
            .iter()
            .zip(self.extra_output_streams())
            .filter_map(|(out, stream)| {
                let watch = stream.as_ref()?.watch();
                Some((DeviceKey::new(FaultedSourceKind::OutputBus, &out.id), watch))
            });
        master.into_iter().chain(inputs).chain(outputs).collect()
    }

    /// Asks every open stream for its current device, for when no notification arrives.
    pub(crate) fn check_devices(&self) {
        for (_, watch) in self.watched_streams() {
            watch.check_device();
        }
    }

    /// Whether an open stream has lost its device. Until it is closed, AUHAL may still be moving it
    /// to another device, so no device is opened or closed meanwhile (root ADR 0287).
    pub(crate) fn has_lost_stream(&self) -> bool {
        self.watched_streams()
            .iter()
            .any(|(_, watch)| watch.loss().is_some())
    }

    /// Devices lost since the last call. They are reported as faulted at once, and a lost input
    /// stops counting xruns, although the streams stay open until [`Self::close_lost_stream`].
    pub(crate) fn take_new_losses(&mut self) -> Vec<LostDevice> {
        let lost: Vec<LostDevice> = self
            .watched_streams()
            .into_iter()
            .filter(|(key, _)| !self.is_faulted(key))
            .filter_map(|(key, watch)| {
                Some(LostDevice {
                    key,
                    uid: watch.opened_uid().map(str::to_string),
                    detected_by: watch.loss().map(LossDetection::log_name)?,
                })
            })
            .collect();
        for device in &lost {
            if device.key.kind == FaultedSourceKind::Input
                && let Some(idx) = self.input_index(&device.key.id)
                && let Some(producer) = self.input_producers.get(idx).and_then(Option::as_ref)
            {
                producer.mark_faulted();
            }
            self.record_lost_device(device);
        }
        lost
    }

    fn is_faulted(&self, key: &DeviceKey) -> bool {
        self.faulted_devices
            .iter()
            .any(|e| e.source_kind == key.kind && e.device_id == key.id)
    }

    fn record_lost_device(&mut self, device: &LostDevice) {
        let config = self.active_config.as_ref();
        let id = device.key.id.as_str();
        let input = config.and_then(|c| c.inputs.iter().find(|inp| inp.id == id));
        let output = config.and_then(|c| c.outputs.iter().find(|out| out.id == id));
        let (display_name, setting) = match (device.key.kind, input, output) {
            (FaultedSourceKind::Input, Some(inp), _) => {
                (inp.name.clone(), inp.driver_device.clone())
            }
            (FaultedSourceKind::Input, None, _) => (id.to_string(), None),
            (_, _, Some(out)) => (out.name.clone(), out.driver_device.clone()),
            (_, _, None) => {
                let name = config.map_or_else(|| id.to_string(), super::monitor_display_name);
                (name, config.and_then(|c| c.monitor_device.clone()))
            }
        };
        self.record_faulted_device(FaultedDeviceEntry {
            device_id: id.to_string(),
            display_name,
            source_kind: device.key.kind,
            direction: Some(if device.key.kind == FaultedSourceKind::Input {
                FaultedDeviceDirection::Input
            } else {
                FaultedDeviceDirection::Output
            }),
            driver_device: setting
                .filter(|uid| !is_default_device(Some(uid)))
                .or_else(|| device.uid.clone()),
            reason_kind: FaultReasonKind::DeviceNotFound,
            raw_error: format!(
                "audio device {} went away while in use ({})",
                device.uid.as_deref().unwrap_or("default"),
                device.detected_by
            ),
        });
    }

    /// Records that the master output could not be opened.
    pub(super) fn record_master_output_fault(
        &mut self,
        (device_id, display_name): (String, String),
        driver_device: Option<String>,
        raw_error: String,
    ) {
        self.record_faulted_device(FaultedDeviceEntry {
            device_id,
            display_name,
            source_kind: FaultedSourceKind::MasterOutput,
            direction: Some(FaultedDeviceDirection::Output),
            driver_device,
            reason_kind: crate::engine::classify_fault_reason(&raw_error, false),
            raw_error,
        });
    }

    /// Records the master output of `config` as missing when the driver runs on the timer
    /// without having tried to open it.
    pub(crate) fn record_master_output_missing(&mut self, config: &VoxidConfig) {
        let Some(key) = master_output_key(config) else {
            return;
        };
        let display_name = config
            .outputs
            .iter()
            .find(|out| out.id == key.id)
            .map_or_else(
                || super::monitor_display_name(config),
                |out| out.name.clone(),
            );
        let driver_device = self.waited_uid(config, &key);
        let raw_error = format!(
            "no macOS output device found for {}",
            driver_device.as_deref().unwrap_or("default")
        );
        self.record_master_output_fault((key.id, display_name), driver_device, raw_error);
    }

    /// Devices that the running configuration uses and that are lost or could not be opened.
    /// Waiting does not bring a permission back, so those are left out.
    pub(crate) fn absent_devices(&self) -> Vec<AbsentDevice> {
        let Some(config) = self.active_config.as_ref() else {
            return Vec::new();
        };
        let open = self.watched_streams();
        self.faulted_devices
            .iter()
            .filter(|e| e.reason_kind != FaultReasonKind::PermissionDenied)
            .filter(|e| match e.source_kind {
                FaultedSourceKind::Input => config.inputs.iter().any(|inp| {
                    inp.id == e.device_id && inp.source_kind == InputSourceKind::PhysicalDevice
                }),
                FaultedSourceKind::OutputBus | FaultedSourceKind::MasterOutput => true,
                _ => false,
            })
            .map(|e| {
                let key = DeviceKey::new(e.source_kind, &e.device_id);
                AbsentDevice {
                    uid: self.waited_uid(config, &key),
                    reason: e.raw_error.clone(),
                    still_open: open.iter().any(|(open_key, _)| *open_key == key),
                    key,
                }
            })
            .collect()
    }

    /// The only device that may be opened for `key`; `None` leaves the choice to the OS.
    fn waited_uid(&self, config: &VoxidConfig, key: &DeviceKey) -> Option<String> {
        let mut config = self.with_remembered_devices(config);
        device_setting(&mut config, key)
            .and_then(|setting| setting.clone())
            .filter(|uid| !is_default_device(Some(uid)))
    }

    /// Devices in use now, including the inputs that a full-duplex master stream captures.
    pub(crate) fn open_devices(&self) -> Vec<OpenDevice> {
        let direct_inputs = self
            .input_configs
            .iter()
            .zip(self.direct_input_slots)
            .filter(|(_, direct)| *direct)
            .filter_map(|(inp, _)| {
                let watch = self.master_watch()?;
                Some((DeviceKey::new(FaultedSourceKind::Input, &inp.id), watch))
            });
        self.watched_streams()
            .into_iter()
            .chain(direct_inputs)
            .filter(|(key, _)| !self.is_faulted(key))
            .map(|(key, watch)| OpenDevice {
                key,
                uid: watch.opened_uid().map(str::to_string),
            })
            .collect()
    }

    fn input_index(&self, id: &str) -> Option<usize> {
        self.input_configs.iter().position(|inp| inp.id == id)
    }

    fn output_index(&self, id: &str) -> Option<usize> {
        self.output_configs.iter().position(|out| out.id == id)
    }

    /// Closes the stream of a lost input or extra output and leaves its configuration as it is.
    /// The other streams keep running.
    pub(crate) fn close_lost_stream(&mut self, key: &DeviceKey) {
        match key.kind {
            FaultedSourceKind::Input => {
                if let Some(idx) = self.input_index(&key.id)
                    && let Some(slot) = self.input_streams_mut().and_then(|s| s.get_mut(idx))
                {
                    drop(slot.take());
                    self.capture_stream_metrics.retain(|r| r.input_id != key.id);
                    self.refresh_input_latency();
                }
            }
            FaultedSourceKind::OutputBus => {
                if let Some(idx) = self.output_index(&key.id) {
                    self.close_extra_output(idx);
                }
            }
            _ => {}
        }
    }

    /// Opens one lost input or extra output again without touching the other streams.
    pub(crate) fn reopen_stream(&mut self, key: &DeviceKey) -> Result<(), EngineError> {
        let not_running = || EngineError::Ipc(format!("`{}` has no stream to reopen", key.id));
        self.close_lost_stream(key);
        match key.kind {
            FaultedSourceKind::Input => {
                let idx = self.input_index(&key.id).ok_or_else(not_running)?;
                let process_taps_enabled = self.process_taps_enabled;
                self.open_input_slot(idx, |inp, producer, frames| {
                    open_macos_capture_stream(inp, producer, frames, process_taps_enabled)
                })
            }
            FaultedSourceKind::OutputBus => {
                let idx = self.output_index(&key.id).ok_or_else(not_running)?;
                self.open_extra_output(idx, crate::io_macos::MacOsOutputStream::open)
            }
            _ => Err(not_running()),
        }
    }

    /// Input as it should be opened: `System Default` becomes the remembered device.
    pub(super) fn input_to_open(&self, inp: &InputDevice) -> InputDevice {
        let mut inp = inp.clone();
        if is_default_device(inp.driver_device.as_deref())
            && let Some(uid) = self.remembered_uid(FaultedSourceKind::Input, &inp.id)
        {
            inp.driver_device = Some(uid);
        }
        inp
    }

    pub(super) fn remembered_uid(&self, kind: FaultedSourceKind, id: &str) -> Option<String> {
        self.default_devices
            .uids
            .iter()
            .find(|(key, _)| key.kind == kind && key.id == id)
            .map(|(_, uid)| uid.clone())
    }
}
