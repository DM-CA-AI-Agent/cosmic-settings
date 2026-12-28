//! What bluetoothd has told us, and which devices to list.

use std::collections::HashMap;

use cosmic_settings_bluetooth_subscription::{Active, Adapter, Device, DeviceUpdate, Event};
use zbus::OwnedObjectPath;

#[derive(Default)]
pub struct Model {
    pub adapters: HashMap<OwnedObjectPath, Adapter>,
    pub selected: Option<OwnedObjectPath>,
    pub devices: HashMap<OwnedObjectPath, Device>,
}

impl Model {
    /// Takes in a change. Pairing requests and errors are left to the page.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::SetAdapters(adapters) => self.adapters = adapters,
            Event::SetDevices(devices) => self.devices = devices,
            Event::AddedAdapter(path, adapter) => {
                self.adapters.insert(path, adapter);
            }
            Event::RemovedAdapter(path) => {
                self.adapters.remove(&path);
            }
            Event::UpdatedAdapter(path, updates) => {
                if let Some(adapter) = self.adapters.get_mut(&path) {
                    adapter.update(updates);
                }
            }
            Event::AddedDevice(path, device) => {
                self.devices.insert(path, device);
            }
            Event::RemovedDevice(path) => {
                self.devices.remove(&path);
            }
            Event::UpdatedDevice(path, updates) => {
                if let Some(device) = self.devices.get_mut(&path) {
                    device.update(updates);
                }
            }
            // Undo the "connecting" or "disconnecting" that was assumed.
            Event::DeviceFailed(path) => {
                if let Some(device) = self.devices.get_mut(&path) {
                    device.enabled = match device.enabled {
                        Active::Disabling => Active::Enabled,
                        Active::Enabling => Active::Disabled,
                        other => other,
                    };
                }
            }
            _ => {}
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|path| !self.adapters.contains_key(path))
        {
            self.selected = None;
        }
        // With one adapter there is nothing to choose.
        if self.selected.is_none() && self.adapters.len() == 1 {
            self.selected = self.adapters.keys().next().cloned();
        }
    }

    pub fn adapter(&self) -> Option<&Adapter> {
        self.adapters.get(self.selected.as_ref()?)
    }

    /// Whether the switch shows as on: the chosen adapter's state, or any
    /// adapter's when none is chosen.
    pub fn enabled(&self) -> bool {
        let on = |a: &Adapter| matches!(a.enabled, Active::Enabled | Active::Enabling);
        match self.adapter() {
            Some(adapter) => on(adapter),
            None => self.adapters.values().any(on),
        }
    }

    pub fn has_connection(&self, adapter: &OwnedObjectPath) -> bool {
        self.devices
            .values()
            .any(|device| device.adapter == *adapter && device.is_connected())
    }

    /// The chosen adapter's devices: those paired or connected, and those
    /// merely nearby that have something to call them by. Each by name.
    pub fn listed(&self) -> [Vec<(&OwnedObjectPath, &Device)>; 2] {
        let mut lists = [Vec::new(), Vec::new()];
        for (path, device) in &self.devices {
            if Some(&device.adapter) != self.selected.as_ref() {
                continue;
            }
            if device.paired || device.is_connected() {
                lists[0].push((path, device));
            } else if device.is_known_device_type() || device.has_alias() {
                lists[1].push((path, device));
            }
        }
        for list in &mut lists {
            list.sort_by(|a, b| {
                (a.1.alias_or_addr(), a.0.as_str()).cmp(&(b.1.alias_or_addr(), b.0.as_str()))
            });
        }
        lists
    }
}

/// Whether this update means a pairing has finished.
pub fn paired(updates: &[DeviceUpdate]) -> bool {
    updates
        .iter()
        .any(|update| matches!(update, DeviceUpdate::Paired(true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(path: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(path).unwrap()
    }

    fn device(alias: Option<&str>, paired: bool) -> Device {
        Device {
            alias: alias.map(str::to_string),
            address: "AA:BB:CC:DD:EE:FF".into(),
            adapter: path("/org/bluez/hci0"),
            icon: "bluetooth-symbolic",
            paired,
            ..Device::default()
        }
    }

    fn model() -> Model {
        let mut model = Model::default();
        let adapter = Adapter::default();
        model.apply(Event::SetAdapters(
            [(path("/org/bluez/hci0"), adapter)].into(),
        ));
        model
    }

    #[test]
    fn a_lone_adapter_is_chosen_and_forgotten_when_it_goes() {
        let mut model = model();
        assert!(model.adapter().is_some());
        model.apply(Event::RemovedAdapter(path("/org/bluez/hci0")));
        assert!(model.selected.is_none());
    }

    #[test]
    fn nameless_unpaired_devices_are_not_listed() {
        let mut model = model();
        model.apply(Event::SetDevices(
            [
                (path("/a"), device(Some("Mouse"), true)),
                (path("/b"), device(Some("Phone"), false)),
                (path("/c"), device(None, false)),
            ]
            .into(),
        ));
        let [known, nearby] = model.listed();
        assert_eq!(known.len(), 1);
        assert_eq!(nearby.len(), 1);
        assert_eq!(nearby[0].1.alias_or_addr(), "Phone");
    }

    #[test]
    fn a_failed_connection_goes_back_to_disconnected() {
        let mut model = model();
        let mut connecting = device(Some("Mouse"), true);
        connecting.enabled = Active::Enabling;
        model.apply(Event::AddedDevice(path("/a"), connecting));
        model.apply(Event::DeviceFailed(path("/a")));
        assert_eq!(model.devices[&path("/a")].enabled, Active::Disabled);
    }
}
