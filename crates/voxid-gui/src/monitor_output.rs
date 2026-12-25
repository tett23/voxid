//! What the `Monitor Out:` button shows for the chosen device
//! (docs/adr/0254-show-monitor-device-by-name.md).

use voxid::catalog::CatalogSnapshot;
use voxid::config::VoxidConfig;

/// UID in `monitor_device` that stands for the default output of the OS.
const SYSTEM_DEFAULT: &str = "System Default";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorOutputLabel {
    pub text: String,
    pub not_connected: bool,
}

/// UID of the chosen device, when `config` names one device.
pub(crate) fn chosen_monitor_uid(config: &VoxidConfig) -> Option<&str> {
    config
        .monitor_device
        .as_deref()
        .filter(|uid| !uid.is_empty() && *uid != SYSTEM_DEFAULT)
}

#[must_use]
pub fn monitor_output_label(config: &VoxidConfig, catalog: &CatalogSnapshot) -> MonitorOutputLabel {
    let connected = |text: &str| MonitorOutputLabel {
        text: text.to_string(),
        not_connected: false,
    };
    let Some(uid) = chosen_monitor_uid(config) else {
        let is_default = config.monitor_device.as_deref() == Some(SYSTEM_DEFAULT);
        return connected(if is_default { SYSTEM_DEFAULT } else { "None" });
    };
    let outputs = &catalog.physical_outputs;
    match outputs.iter().find(|dev| dev.uid == uid) {
        Some(dev) => connected(&dev.name),
        None => MonitorOutputLabel {
            text: config.saved_monitor_name(uid).unwrap_or(uid).to_string(),
            // An empty list also means that the devices could not be listed.
            not_connected: !outputs.is_empty(),
        },
    }
}
