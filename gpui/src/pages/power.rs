//! Battery, power mode and automatic screen off and suspend.

use std::time::Duration;

use cosmic_config::CosmicConfigEntry;
use cosmic_idle_config::CosmicIdleConfig;
use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, Render, Task, Window, div, px};

use crate::ui::{self, Dropdown};

#[allow(dead_code, unused_imports)]
#[path = "../../../cosmic-settings/src/pages/power/backend/mod.rs"]
mod backend;
mod leds;

use backend::{
    Battery, ConnectedDevice, GetCurrentPowerProfile, PowerBackendEnum, PowerProfile,
    SetPowerProfile,
};

const SCREEN_OFF_MINUTES: &[u64] = &[2, 5, 10, 15, 30];
const SUSPEND_MINUTES: &[u64] = &[15, 20, 25, 30, 45, 60, 80, 90, 100, 120];

fn duration_label(minutes: u64) -> String {
    if minutes >= 60 && minutes.is_multiple_of(60) {
        fl!("x-hours", number = (minutes / 60))
    } else {
        fl!("x-minutes", number = minutes)
    }
}

/// Which choice a stored time is. The last one, after `minutes`, is "never".
fn choice(minutes: &[u64], stored: Option<u32>) -> Option<usize> {
    match stored {
        None => Some(minutes.len()),
        Some(ms) => minutes.iter().position(|m| m * 60_000 == u64::from(ms)),
    }
}

#[derive(Clone, Copy)]
enum Idle {
    ScreenOff,
    SuspendOnAc,
    SuspendOnBattery,
}

pub struct Power {
    idle_handler: Option<cosmic_config::Config>,
    idle: CosmicIdleConfig,
    battery: Battery,
    devices: Vec<ConnectedDevice>,
    backend: Option<PowerBackendEnum>,
    profile: Option<PowerProfile>,
    loaded: bool,
    leds: Vec<leds::Led>,
    _refresh: Task<()>,
}

impl Power {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let idle_handler = super::config("com.system76.CosmicIdle");
        let idle = idle_handler
            .as_ref()
            .map(|config| CosmicIdleConfig::get_entry(config).unwrap_or_else(|(_, c)| c))
            .unwrap_or_default();
        // zbus needs tokio, so the reads run there. Battery levels change
        // slowly enough to poll while the page is open.
        let refresh = cx.spawn(async move |this, cx| {
            let backend = runtime.spawn(backend::get_backend()).await.ok().flatten();
            let lights = runtime.spawn(leds::load()).await.unwrap_or_default();
            let shown = this.update(cx, |this, cx| {
                this.leds = lights;
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
            loop {
                let asked = backend.clone();
                let state = runtime.spawn(async move {
                    let profile = match &asked {
                        Some(backend) => Some(backend.get_current_power_profile().await),
                        None => None,
                    };
                    let battery = Battery::update_battery().await;
                    let devices = ConnectedDevice::update_connected_devices().await;
                    (profile, battery, devices)
                });
                let Ok((profile, battery, devices)) = state.await else {
                    return;
                };
                let updated = this.update(cx, |this, cx| {
                    this.backend = backend.clone();
                    this.profile = profile;
                    this.battery = battery;
                    this.devices = devices;
                    this.loaded = true;
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(10))
                    .await;
            }
        });
        Self {
            idle_handler,
            idle,
            battery: Battery::default(),
            devices: Vec::new(),
            backend: None,
            profile: None,
            loaded: false,
            leds: Vec::new(),
            _refresh: refresh,
        }
    }

    fn set_idle(&mut self, which: Idle, minutes: Option<u64>, cx: &mut Context<Self>) {
        let Some(handler) = &self.idle_handler else {
            return;
        };
        let ms = minutes.map(|m| (m * 60_000) as u32);
        let result = match which {
            Idle::ScreenOff => self.idle.set_screen_off_time(handler, ms),
            Idle::SuspendOnAc => self.idle.set_suspend_on_ac_time(handler, ms),
            Idle::SuspendOnBattery => self.idle.set_suspend_on_battery_time(handler, ms),
        };
        if let Err(error) = result {
            tracing::error!(%error, "failed to save the idle time");
        }
        cx.notify();
    }

    fn idle_row(
        &self,
        id: &'static str,
        label: String,
        which: Idle,
        minutes: &'static [u64],
        stored: Option<u32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let labels = minutes
            .iter()
            .map(|m| duration_label(*m))
            .chain([fl!("never")])
            .collect();
        let dropdown = Dropdown::new(
            id,
            labels,
            choice(minutes, stored),
            cx.listener(move |this, index: &usize, _, cx| {
                this.set_idle(which, minutes.get(*index).copied(), cx);
            }),
        );
        ui::row(label, None, dropdown)
    }

    fn set_profile(&mut self, profile: PowerProfile, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.profile = Some(profile);
        cx.spawn(async move |_, _| backend.set_power_profile(profile).await)
            .detach();
        cx.notify();
    }
}

fn battery_line(battery: &Battery) -> String {
    let remaining = battery.remaining_time();
    if remaining.is_empty() {
        format!("{:.0}%", battery.percent)
    } else {
        format!("{:.0}% ({remaining})", battery.percent)
    }
}

impl Render for Power {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(24.0));
        if self.battery.is_present {
            page = page.child(ui::section(
                Some(fl!("battery")),
                [ui::row(battery_line(&self.battery), None, div())],
                cx,
            ));
        }
        if !self.devices.is_empty() {
            let rows: Vec<_> = self
                .devices
                .iter()
                .map(|device| {
                    ui::row(
                        device.model.clone(),
                        None,
                        ui::value(battery_line(&device.battery)),
                    )
                })
                .collect();
            page = page.child(ui::section(Some(fl!("connected-devices")), rows, cx));
        }

        let modes: Vec<AnyElement> = if self.backend.is_some() {
            backend::get_power_profiles()
                .into_iter()
                .enumerate()
                .map(|(index, profile)| {
                    ui::radio(
                        ("power-mode", index),
                        format!("{}: {}", profile.title(), profile.description()),
                        self.profile == Some(profile),
                        cx.listener(move |this, (): &(), _, cx| this.set_profile(profile, cx)),
                        cx,
                    )
                })
                .collect()
        } else {
            let text = if self.loaded {
                fl!("power-mode", "no-backend")
            } else {
                "…".into()
            };
            vec![ui::row(text, None, div())]
        };
        page = page.child(ui::section(Some(fl!("power-mode")), modes, cx));

        let has_battery = self.battery.is_present;
        let mut saving = vec![
            self.idle_row(
                "screen-off",
                fl!("power-saving", "turn-off-screen-after"),
                Idle::ScreenOff,
                SCREEN_OFF_MINUTES,
                self.idle.screen_off_time,
                cx,
            ),
            self.idle_row(
                "suspend-ac",
                if has_battery {
                    fl!("power-saving", "auto-suspend-ac")
                } else {
                    fl!("power-saving", "auto-suspend")
                },
                Idle::SuspendOnAc,
                SUSPEND_MINUTES,
                self.idle.suspend_on_ac_time,
                cx,
            ),
        ];
        if has_battery {
            saving.push(self.idle_row(
                "suspend-battery",
                fl!("power-saving", "auto-suspend-battery"),
                Idle::SuspendOnBattery,
                SUSPEND_MINUTES,
                self.idle.suspend_on_battery_time,
                cx,
            ));
        }
        page = page.child(ui::section(Some(fl!("power-saving")), saving, cx));
        if !self.leds.is_empty() {
            page = page.child(ui::section(
                Some(fl!("power-button-led")),
                self.led_rows(cx),
                cx,
            ));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_times_select_their_choice() {
        assert_eq!(choice(SCREEN_OFF_MINUTES, Some(300_000)), Some(1));
        assert_eq!(choice(SCREEN_OFF_MINUTES, None), Some(5));
        assert_eq!(choice(SCREEN_OFF_MINUTES, Some(1)), None);
    }
}
