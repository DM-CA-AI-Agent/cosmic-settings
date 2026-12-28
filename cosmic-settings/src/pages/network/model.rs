//! Rules about networks that need neither a window nor NetworkManager.

use std::collections::BTreeSet;

use super::backend::NetworkManagerState;
use super::backend::available_wifi::{AccessPoint, NetworkType};
use super::backend::current_networks::ActiveConnectionInfo;
use super::backend::devices::DeviceState;
use super::backend::nm_secret_agent::PasswordFlag;

/// Where a VPN's password comes from, as far as connecting is concerned.
#[derive(Clone, Debug, Default)]
pub struct Vpn {
    pub name: String,
    pub username: Option<String>,
    pub password: Option<PasswordFlag>,
}

impl Vpn {
    /// Whether to ask for the password before connecting.
    pub fn asks_first(&self) -> bool {
        matches!(
            self.password,
            Some(PasswordFlag::NotSaved | PasswordFlag::AgentOwned)
        )
    }
}

pub fn password_flag(value: u32) -> PasswordFlag {
    match value {
        0 => PasswordFlag::None,
        2 => PasswordFlag::NotSaved,
        4 => PasswordFlag::NotRequired,
        _ => PasswordFlag::AgentOwned,
    }
}

pub fn wifi_icon(strength: u8) -> &'static str {
    match strength {
        0..25 => "network-wireless-signal-weak-symbolic",
        25..50 => "network-wireless-signal-ok-symbolic",
        50..75 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    }
}

pub fn state_label(state: DeviceState, wired: bool) -> String {
    match state {
        DeviceState::Activated => fl!("network-device-state", "activated"),
        DeviceState::Config => fl!("network-device-state", "config"),
        DeviceState::Deactivating => fl!("network-device-state", "deactivating"),
        DeviceState::Disconnected => fl!("network-device-state", "disconnected"),
        DeviceState::Failed => fl!("network-device-state", "failed"),
        DeviceState::IpCheck => fl!("network-device-state", "ip-check"),
        DeviceState::IpConfig => fl!("network-device-state", "ip-config"),
        DeviceState::NeedAuth => fl!("network-device-state", "need-auth"),
        DeviceState::Prepare => fl!("network-device-state", "prepare"),
        DeviceState::Secondaries => fl!("network-device-state", "secondaries"),
        DeviceState::Unavailable if wired => fl!("network-device-state", "unplugged"),
        DeviceState::Unavailable => fl!("network-device-state", "unavailable"),
        DeviceState::Unmanaged => fl!("network-device-state", "unmanaged"),
        DeviceState::Unknown | DeviceState::Other(_) => fl!("network-device-state", "unknown"),
    }
}

pub fn is_connected(state: &NetworkManagerState, ssid: &str) -> bool {
    state.active_conns.iter().any(
        |active| matches!(active, ActiveConnectionInfo::WiFi { name, .. } if name.as_str() == ssid),
    )
}

/// The networks with a saved profile (in range first), then the others in range.
pub fn split(state: &NetworkManagerState) -> (Vec<&AccessPoint>, Vec<&AccessPoint>) {
    let saved: BTreeSet<&str> = state
        .known_access_points
        .iter()
        .map(|ap| ap.ssid.as_ref())
        .chain(state.active_conns.iter().filter_map(|active| match active {
            ActiveConnectionInfo::WiFi { name, .. } => Some(name.as_str()),
            _ => None,
        }))
        .collect();
    let (mut known, visible): (Vec<_>, Vec<_>) = state
        .wireless_access_points
        .iter()
        .partition(|ap| saved.contains(ap.ssid.as_ref()));
    let out_of_range: Vec<_> = state
        .known_access_points
        .iter()
        .filter(|ap| !known.iter().any(|seen| seen.ssid == ap.ssid))
        .collect();
    known.extend(out_of_range);
    (known, visible)
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace(':', "\\:")
        .replace('"', "\\\"")
}

/// The text a phone's camera reads to join the network.
pub fn qr_text(ssid: &str, password: Option<&str>, kind: NetworkType) -> String {
    let ssid = escape(ssid);
    match password {
        Some(password) => {
            let security = if kind == NetworkType::Open { "" } else { "WPA" };
            format!("WIFI:T:{security};S:{ssid};P:{};;", escape(password))
        }
        None => format!("WIFI:T:;S:{ssid};;"),
    }
}

/// An interface name from a WireGuard file's name: letters and digits, at most 15.
pub fn device_name(file_stem: &str) -> String {
    file_stem
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(15)
        .collect::<String>()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_text_escapes_the_separators() {
        assert_eq!(
            qr_text("a;b", Some("p:q\\"), NetworkType::PskOrSae),
            "WIFI:T:WPA;S:a\\;b;P:p\\:q\\\\;;"
        );
        assert_eq!(qr_text("cafe", None, NetworkType::Open), "WIFI:T:;S:cafe;;");
    }

    #[test]
    fn device_names_are_short_and_plain() {
        assert_eq!(device_name("My Office-VPN (2)"), "myofficevpn2");
        assert_eq!(device_name("abcdefghijklmnopqrst").len(), 15);
        assert_eq!(device_name("é-"), "");
    }

    #[test]
    fn only_unsaved_and_agent_passwords_are_asked_for() {
        let vpn = |flag| Vpn {
            password: Some(password_flag(flag)),
            ..Vpn::default()
        };
        assert!(vpn(1).asks_first());
        assert!(vpn(2).asks_first());
        assert!(!vpn(0).asks_first());
        assert!(!vpn(4).asks_first());
        assert!(!Vpn::default().asks_first());
    }
}
