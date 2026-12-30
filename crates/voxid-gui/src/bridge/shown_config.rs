//! The configuration of the bridge: what the daemon runs, and on top of it the items of the decks,
//! which the player has (root ADR 0262).

use std::cell::OnceCell;
use std::ops::{Deref, DerefMut};

use voxid::config::VoxidConfig;
#[cfg(not(target_family = "wasm"))]
use voxid::player::config::PlayerConfig;

/// Reads and writes as the configuration of the daemon, which has no tracks, queues, pads, and
/// assets. [`Self::shown`] has them.
pub(in crate::bridge) struct BridgeConfig {
    daemon: VoxidConfig,
    /// `None` when one process does everything, as in the browser. `daemon` has the items then.
    #[cfg(not(target_family = "wasm"))]
    items: Option<PlayerConfig>,
    shown: OnceCell<VoxidConfig>,
}

impl BridgeConfig {
    pub(in crate::bridge) const fn whole(config: VoxidConfig) -> Self {
        Self {
            daemon: config,
            #[cfg(not(target_family = "wasm"))]
            items: None,
            shown: OnceCell::new(),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(in crate::bridge) fn split(config: VoxidConfig, items: PlayerConfig) -> Self {
        Self {
            daemon: config.without_items(),
            items: Some(items),
            shown: OnceCell::new(),
        }
    }

    /// Takes over a configuration of the daemon. An older one may still have items.
    pub(in crate::bridge) fn set(&mut self, config: VoxidConfig) {
        #[cfg(not(target_family = "wasm"))]
        let config = if self.items.is_some() {
            config.without_items()
        } else {
            config
        };
        **self = config;
    }

    pub(in crate::bridge) fn take(&mut self) -> VoxidConfig {
        std::mem::take(&mut **self)
    }

    /// Returns whether the screen shows something else now.
    #[cfg(not(target_family = "wasm"))]
    pub(in crate::bridge) fn set_items(&mut self, items: PlayerConfig) -> bool {
        if self.items.as_ref().is_none_or(|known| *known == items) {
            return false;
        }
        let before = self.shown().clone();
        self.items = Some(items);
        self.shown = OnceCell::new();
        *self.shown() != before
    }

    /// What the screen shows.
    pub(in crate::bridge) fn shown(&self) -> &VoxidConfig {
        #[cfg(not(target_family = "wasm"))]
        if let Some(items) = &self.items {
            return self
                .shown
                .get_or_init(|| voxid::player::diff::with_items(&self.daemon, items).normalized());
        }
        &self.daemon
    }
}

impl Deref for BridgeConfig {
    type Target = VoxidConfig;

    fn deref(&self) -> &VoxidConfig {
        &self.daemon
    }
}

impl DerefMut for BridgeConfig {
    fn deref_mut(&mut self) -> &mut VoxidConfig {
        self.shown = OnceCell::new();
        &mut self.daemon
    }
}
