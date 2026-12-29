//! One module per settings page or family of pages.

pub mod about;
pub mod accessibility;
pub mod appearance;
pub mod bluetooth;
pub mod date_time;
pub mod default_apps;
pub mod displays;
pub mod input;
pub mod keyboard;
pub mod legacy_apps;
pub mod network;
pub mod panel;
pub mod power;
pub mod region;
pub mod shortcuts;
pub mod sound;
pub mod startup_apps;
pub mod tablet;
#[cfg(feature = "pop-os")]
pub mod updates;
pub mod users;
pub mod wallpaper;
pub mod windows;
pub mod workspaces;

use cosmic_config::ConfigGet;
use serde::de::DeserializeOwned;

use crate::page::PageId;

/// Sent by a page that links to another one.
pub struct Open(pub PageId);

/// Version 1 of a component's settings, or `None` with the reason logged.
pub fn config(name: &str) -> Option<cosmic_config::Config> {
    cosmic_config::Config::new(name, 1)
        .inspect_err(|error| tracing::error!(%error, name, "failed to open settings"))
        .ok()
}

/// The stored value of `key`, or `default` while nothing has been stored.
pub fn read<T: DeserializeOwned>(
    config: Option<&cosmic_config::Config>,
    key: &str,
    default: T,
) -> T {
    config
        .and_then(|config| {
            config
                .get(key)
                .inspect_err(|error| {
                    if error.is_err() {
                        tracing::error!(%error, key, "failed to read a setting");
                    }
                })
                .ok()
        })
        .unwrap_or(default)
}

/// Stores `value`, logging the reason if it can't be.
pub fn write<T: serde::Serialize>(config: Option<&cosmic_config::Config>, key: &str, value: T) {
    use cosmic_config::ConfigSet;
    if let Some(config) = config
        && let Err(error) = config.set(key, value)
    {
        tracing::error!(%error, key, "failed to save a setting");
    }
}
