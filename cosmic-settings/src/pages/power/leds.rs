//! The power button light on Thelio desktops, through system76-power.

use cosmic_gpui::Slider;
use gpui::prelude::*;
use gpui::{AnyElement, Context, div, px};
use tokio::sync::watch;

use super::{Power, backend};
use crate::ui::{self, Dropdown};

/// The daemon doesn't report it; upstream assumes the same.
const MAX_BRIGHTNESS: u8 = 31;
/// The states that have a light setting, by the daemon's name for them.
const STATES: [&str; 3] = ["on", "off", "suspend"];
const ON: usize = 0;
const SUSPEND: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Value {
    brightness: u8,
    mode: u8,
    /// Kept in the firmware, not only shown.
    save: bool,
}

pub(super) struct Led {
    state: usize,
    value: Value,
    send: watch::Sender<Value>,
}

/// Only the light that is lit now can be previewed while it is being changed.
fn worth_sending(state: usize, save: bool) -> bool {
    save || state == ON
}

fn brightness_at(fraction: f32) -> u8 {
    (fraction.clamp(0.0, 1.0) * f32::from(MAX_BRIGHTNESS)).round() as u8
}

/// Reads the lights and leaves a task behind to write each one, in order.
/// Machines without the daemon or without the light give none.
pub(super) async fn load() -> Vec<Led> {
    let Ok(daemon) = backend::get_s76power_daemon_proxy().await else {
        return Vec::new();
    };
    let mut leds = Vec::new();
    for (state, name) in STATES.into_iter().enumerate() {
        let Ok((brightness, mode)) = daemon.get_thelio_led(name).await else {
            continue;
        };
        let value = Value {
            brightness,
            mode,
            save: false,
        };
        let (send, mut receive) = watch::channel(value);
        let daemon = daemon.clone();
        tokio::spawn(async move {
            while receive.changed().await.is_ok() {
                let value = *receive.borrow_and_update();
                let sent = if value.save {
                    daemon
                        .set_thelio_led(name, value.brightness, value.mode)
                        .await
                } else {
                    daemon
                        .set_thelio_led_no_save(name, value.brightness, value.mode)
                        .await
                };
                if let Err(error) = sent {
                    tracing::error!(%error, name, "failed to set the power button light");
                }
            }
        });
        leds.push(Led { state, value, send });
    }
    leds
}

impl Power {
    fn set_led(
        &mut self,
        state: usize,
        brightness: Option<u8>,
        mode: Option<u8>,
        save: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(led) = self.leds.iter_mut().find(|led| led.state == state) else {
            return;
        };
        led.value = Value {
            brightness: brightness.unwrap_or(led.value.brightness),
            mode: mode.unwrap_or(led.value.mode),
            save,
        };
        if worth_sending(state, save) {
            led.send.send(led.value).ok();
        }
        cx.notify();
    }

    pub(super) fn led_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for led in &self.leds {
            let state = led.state;
            let label = match state {
                ON => fl!("power-button-led", "active-brightness"),
                SUSPEND => fl!("power-button-led", "suspend-brightness"),
                _ => fl!("power-button-led", "off-brightness"),
            };
            let changed = cx.listener(move |this, fraction: &f32, _, cx| {
                this.set_led(state, Some(brightness_at(*fraction)), None, false, cx);
            });
            let released = cx.listener(move |this, (): &(), _, cx| {
                this.set_led(state, None, None, true, cx);
            });
            let fraction = f32::from(led.value.brightness) / f32::from(MAX_BRIGHTNESS);
            let slider = Slider::new(("power-led", state), fraction)
                .on_change(move |value, window, cx| changed(&value, window, cx))
                .on_release(move |window, cx| released(&(), window, cx));
            rows.push(ui::row(label, None, div().w(px(220.0)).child(slider)));
            if state == SUSPEND {
                let modes = Dropdown::new(
                    "power-led-mode",
                    vec![
                        fl!("power-button-led", "continuous"),
                        fl!("power-button-led", "pulse"),
                    ],
                    Some(usize::from(led.value.mode)),
                    cx.listener(move |this, index: &usize, _, cx| {
                        this.set_led(state, None, Some(*index as u8), true, cx);
                    }),
                );
                rows.push(ui::row(
                    fl!("power-button-led", "suspend-mode"),
                    None,
                    modes,
                ));
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_lit_state_is_previewed() {
        assert!(worth_sending(ON, false));
        assert!(!worth_sending(SUSPEND, false));
        assert!(worth_sending(SUSPEND, true));
    }

    #[test]
    fn the_slider_ends_are_off_and_full() {
        assert_eq!(brightness_at(-1.0), 0);
        assert_eq!(brightness_at(1.0), MAX_BRIGHTNESS);
    }
}
