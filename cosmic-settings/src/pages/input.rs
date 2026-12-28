//! Mouse and touchpad.

use cosmic_comp_config::input::{
    AccelConfig, AccelProfile, ClickMethod, InputConfig, ScrollConfig, ScrollMethod, TapButtonMap,
    TapConfig,
};
use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, Render, Window, div, px};

use crate::ui::{self, Dropdown};

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Device {
    Mouse,
    Touchpad,
}

impl Device {
    fn key(self) -> &'static str {
        match self {
            Self::Mouse => "input_default",
            Self::Touchpad => "input_touchpad",
        }
    }
}

// The sliders' positions, matching what COSMIC has always shown: speeds from
// -0.81 to about 0.6 and scroll factors doubling every 10 steps around 1.
fn speed_to_slider(speed: f64) -> f64 {
    (speed + 0.81) * 70.71
}

fn slider_to_speed(value: f64) -> f64 {
    value / 70.71 - 0.81
}

fn factor_to_slider(factor: f64) -> f64 {
    factor.log2() * 10.0 + 50.0
}

fn slider_to_factor(value: f64) -> f64 {
    2f64.powf((value - 50.0) / 10.0)
}

pub struct Input {
    device: Device,
    config: Option<cosmic_config::Config>,
    input: InputConfig,
}

impl Input {
    pub fn new(device: Device) -> Self {
        let config = super::config("com.system76.CosmicComp");
        let input = super::read(config.as_ref(), device.key(), InputConfig::default());
        Self {
            device,
            config,
            input,
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut InputConfig), cx: &mut Context<Self>) {
        change(&mut self.input);
        super::write(self.config.as_ref(), self.device.key(), &self.input);
        cx.notify();
    }

    fn change_tap(&mut self, change: impl FnOnce(&mut TapConfig), cx: &mut Context<Self>) {
        self.change(
            |input| {
                change(input.tap_config.get_or_insert(TapConfig {
                    enabled: true,
                    button_map: Some(TapButtonMap::LeftRightMiddle),
                    drag: true,
                    drag_lock: false,
                }));
            },
            cx,
        );
    }

    fn general(&self, cx: &mut Context<Self>) -> AnyElement {
        let touchpad = self.device == Device::Touchpad;
        let primary = Dropdown::new(
            "primary-button",
            vec![
                fl!("primary-button", "left"),
                fl!("primary-button", "right"),
            ],
            Some(usize::from(self.input.left_handed.unwrap_or(false))),
            cx.listener(|this, index: &usize, _, cx| {
                let left_handed = *index == 1;
                this.change(|input| input.left_handed = Some(left_handed), cx);
            }),
        );
        let speed = speed_to_slider(self.input.acceleration.as_ref().map_or(0.0, |a| a.speed));
        let accelerate = self
            .input
            .acceleration
            .as_ref()
            .is_none_or(|a| a.profile == Some(AccelProfile::Adaptive));
        let mut rows = vec![
            ui::row(fl!("primary-button"), None, primary),
            ui::slider(
                "speed",
                if touchpad {
                    fl!("touchpad", "speed")
                } else {
                    fl!("mouse", "speed")
                },
                (speed / 100.0) as f32,
                format!("{speed:.0}"),
                cx.listener(|this, fraction: &f32, _, cx| {
                    let speed = slider_to_speed(f64::from(*fraction) * 100.0);
                    this.change(
                        |input| {
                            input
                                .acceleration
                                .get_or_insert(AccelConfig::default())
                                .speed = speed;
                        },
                        cx,
                    );
                }),
            ),
            ui::toggle(
                "acceleration",
                if touchpad {
                    fl!("touchpad", "acceleration")
                } else {
                    fl!("mouse", "acceleration")
                },
                Some(fl!("acceleration-desc")),
                accelerate,
                cx.listener(|this, on: &bool, _, cx| {
                    let profile = if *on {
                        AccelProfile::Adaptive
                    } else {
                        AccelProfile::Flat
                    };
                    this.change(
                        |input| {
                            input
                                .acceleration
                                .get_or_insert(AccelConfig::default())
                                .profile = Some(profile);
                        },
                        cx,
                    );
                }),
                cx,
            ),
        ];
        if touchpad {
            rows.push(ui::toggle(
                "disable-while-typing",
                fl!("disable-while-typing"),
                None,
                self.input.disable_while_typing.unwrap_or(true),
                cx.listener(|this, on: &bool, _, cx| {
                    this.change(|input| input.disable_while_typing = Some(*on), cx);
                }),
                cx,
            ));
        }
        ui::section(None, rows, cx)
    }

    fn click_behavior(&self, cx: &mut Context<Self>) -> AnyElement {
        let method = |id, label, value: ClickMethod, cx: &mut Context<Self>| {
            let selected = self
                .input
                .click_method
                .as_ref()
                .is_some_and(|m| std::mem::discriminant(m) == std::mem::discriminant(&value));
            ui::radio(
                id,
                label,
                selected,
                cx.listener(move |this, (): &(), _, cx| {
                    this.change(|input| input.click_method = Some(value), cx);
                }),
                cx,
            )
        };
        let tap = self.input.tap_config.as_ref();
        let tap_on = tap.is_some_and(|t| t.enabled);
        let mut rows = vec![
            method(
                "click-finger",
                fl!("click-behavior", "click-finger"),
                ClickMethod::Clickfinger,
                cx,
            ),
            method(
                "button-areas",
                fl!("click-behavior", "button-areas"),
                ClickMethod::ButtonAreas,
                cx,
            ),
            ui::toggle(
                "tap-to-click",
                fl!("tap-to-click"),
                None,
                tap_on,
                cx.listener(|this, on: &bool, _, cx| {
                    this.change_tap(|tap| tap.enabled = *on, cx);
                }),
                cx,
            ),
        ];
        if tap_on {
            rows.push(ui::toggle(
                "tap-and-drag",
                fl!("tap-and-drag"),
                None,
                tap.is_some_and(|t| t.drag),
                cx.listener(|this, on: &bool, _, cx| {
                    this.change_tap(|tap| tap.drag = *on, cx);
                }),
                cx,
            ));
            rows.push(ui::toggle(
                "drag-lock",
                fl!("drag-lock"),
                None,
                tap.is_some_and(|t| t.drag_lock),
                cx.listener(|this, on: &bool, _, cx| {
                    this.change_tap(|tap| tap.drag_lock = *on, cx);
                }),
                cx,
            ));
        }
        ui::section(Some(fl!("click-behavior")), rows, cx)
    }

    fn scrolling(&self, cx: &mut Context<Self>) -> AnyElement {
        let touchpad = self.device == Device::Touchpad;
        let scroll = self.input.scroll_config.as_ref();
        let mut rows = Vec::new();
        if touchpad {
            for (id, label, value) in [
                (
                    "two-finger",
                    fl!("scrolling", "two-finger"),
                    ScrollMethod::TwoFinger,
                ),
                ("edge", fl!("scrolling", "edge"), ScrollMethod::Edge),
            ] {
                let selected = scroll
                    .and_then(|s| s.method)
                    .is_some_and(|m| std::mem::discriminant(&m) == std::mem::discriminant(&value));
                rows.push(ui::radio(
                    id,
                    label,
                    selected,
                    cx.listener(move |this, (): &(), _, cx| {
                        this.change(
                            |input| {
                                input
                                    .scroll_config
                                    .get_or_insert(ScrollConfig::default())
                                    .method = Some(value);
                            },
                            cx,
                        );
                    }),
                    cx,
                ));
            }
        }
        let position = factor_to_slider(scroll.and_then(|s| s.scroll_factor).unwrap_or(1.0));
        rows.push(ui::slider(
            "scroll-speed",
            fl!("scrolling", "speed"),
            (position / 100.0) as f32,
            format!("{position:.0}"),
            cx.listener(|this, fraction: &f32, _, cx| {
                let factor = slider_to_factor((f64::from(*fraction) * 100.0).max(1.0));
                this.change(
                    |input| {
                        input
                            .scroll_config
                            .get_or_insert(ScrollConfig::default())
                            .scroll_factor = Some(factor);
                    },
                    cx,
                );
            }),
        ));
        rows.push(ui::toggle(
            "natural-scroll",
            fl!("scrolling", "natural"),
            Some(fl!("scrolling", "natural-desc")),
            scroll.and_then(|s| s.natural_scroll).unwrap_or(false),
            cx.listener(|this, on: &bool, _, cx| {
                this.change(
                    |input| {
                        input
                            .scroll_config
                            .get_or_insert(ScrollConfig::default())
                            .natural_scroll = Some(*on);
                    },
                    cx,
                );
            }),
            cx,
        ));
        ui::section(Some(fl!("scrolling")), rows, cx)
    }
}

impl Render for Input {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let touchpad = self.device == Device::Touchpad;
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(self.general(cx))
            .when(touchpad, |page| page.child(self.click_behavior(cx)))
            .child(self.scrolling(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_positions_round_trip() {
        for value in [1.0, 33.0, 50.0, 100.0] {
            assert!((speed_to_slider(slider_to_speed(value)) - value).abs() < 1e-9);
            assert!((factor_to_slider(slider_to_factor(value)) - value).abs() < 1e-9);
        }
        assert!((slider_to_factor(50.0) - 1.0).abs() < 1e-9);
    }
}
