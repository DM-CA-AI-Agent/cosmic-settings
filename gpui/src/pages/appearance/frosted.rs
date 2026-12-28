//! Frosted glass: how strong the blur is, how much shows through, and where.

use cosmic_theme::{AlphaMap, BlurStrength, ThemeBuilder};
use gpui::{AnyElement, Context};

use super::Appearance;
use crate::ui;

/// The strongest blur the slider offers.
const MAX_BLUR: u8 = 13;
const GLASS_STEPS: f32 = 20.0;
/// Blur strength and glass opacity of the two named looks.
const FROSTY: (u8, f32) = (6, 0.5);
const GLASSY: (u8, f32) = (5, 3.0 / 14.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Look {
    Frosty,
    Glassy,
    Custom,
}

fn look_of(blur: u8, glass: f32) -> Look {
    let is = |(b, g): (u8, f32)| blur == b && (glass - g).abs() < 0.1;
    if is(FROSTY) {
        Look::Frosty
    } else if is(GLASSY) {
        Look::Glassy
    } else {
        Look::Custom
    }
}

/// The alpha values for a glass opacity of `0.0..=1.0`; the middle is the default.
fn alpha_map(glass: f32) -> AlphaMap {
    let map = AlphaMap::default();
    let room = if glass < 0.5 {
        map.extremely_high_2
    } else {
        1.0 - map.extremely_low
    };
    map.offset((glass.clamp(0.0, 1.0) - 0.5) / 0.5 * room)
}

fn set(builder: &mut ThemeBuilder, blur: u8, glass: f32) {
    if let Ok(strength) = BlurStrength::try_from(blur) {
        builder.frosted = strength;
    }
    builder.alpha_map = alpha_map(glass);
}

impl Appearance {
    pub(super) fn frosted_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let blur = self.builder.frosted as u8;
        let glass = self.builder.alpha_map.guess_offset();
        let look = if self.custom_glass {
            Look::Custom
        } else {
            look_of(blur, glass)
        };
        let mut rows: Vec<AnyElement> = [
            (Look::Frosty, fl!("style", "frosty"), Some(FROSTY)),
            (Look::Glassy, fl!("style", "glassy"), Some(GLASSY)),
            (Look::Custom, fl!("style", "custom"), None),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (value, label, preset))| {
            ui::radio(
                ("frosted", index),
                label,
                look == value,
                cx.listener(move |this, (): &(), _, cx| {
                    this.custom_glass = preset.is_none();
                    match preset {
                        Some((blur, glass)) => {
                            this.change(true, |builder| set(builder, blur, glass), cx);
                        }
                        None => cx.notify(),
                    }
                }),
                cx,
            )
        })
        .collect();

        if look == Look::Custom {
            rows.push(ui::slider(
                "frost-thickness",
                fl!("style", "frosted-thickness"),
                f32::from(blur) / f32::from(MAX_BLUR),
                blur.to_string(),
                cx.listener(move |this, fraction: &f32, _, cx| {
                    let next = (fraction * f32::from(MAX_BLUR)).round() as u8;
                    if next != this.builder.frosted as u8
                        && let Ok(strength) = BlurStrength::try_from(next)
                    {
                        this.change(true, |builder| builder.frosted = strength, cx);
                    }
                }),
            ));
            rows.push(ui::slider(
                "glass-opacity",
                fl!("style", "glass-opacity"),
                glass,
                format!("{:.0}%", glass * 100.0),
                cx.listener(move |this, fraction: &f32, _, cx| {
                    let next = (fraction * GLASS_STEPS).round() / GLASS_STEPS;
                    if (next - this.builder.alpha_map.guess_offset()).abs() > 0.01 {
                        let map = alpha_map(next);
                        this.change(true, |builder| builder.alpha_map = map, cx);
                    }
                }),
            ));
        }

        type Flag = fn(&mut ThemeBuilder) -> &mut bool;
        let places: [(&str, String, String, bool, Flag); 4] = [
            (
                "frosted-panels",
                fl!("style", "frosted-panels"),
                fl!("style", "frosted-panels-desc"),
                self.builder.frosted_panel,
                |builder| &mut builder.frosted_panel,
            ),
            (
                "frosted-applets",
                fl!("style", "frosted-applets"),
                fl!("style", "frosted-applets-desc"),
                self.builder.frosted_applets,
                |builder| &mut builder.frosted_applets,
            ),
            (
                "frosted-system",
                fl!("style", "frosted-system-interface"),
                fl!("style", "frosted-system-interface-desc"),
                self.builder.frosted_system_interface,
                |builder| &mut builder.frosted_system_interface,
            ),
            (
                "frosted-windows",
                fl!("style", "frosted-windows"),
                fl!("style", "frosted-windows-desc"),
                self.builder.frosted_windows,
                |builder| &mut builder.frosted_windows,
            ),
        ];
        for (id, label, description, on, flag) in places {
            rows.push(ui::toggle(
                id,
                label,
                Some(description),
                on,
                cx.listener(move |this, on: &bool, _, cx| {
                    let on = *on;
                    this.change(true, |builder| *flag(builder) = on, cx);
                }),
                cx,
            ));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_named_looks_are_recognised_after_being_stored() {
        for (preset, look) in [(FROSTY, Look::Frosty), (GLASSY, Look::Glassy)] {
            let mut builder = ThemeBuilder::dark();
            set(&mut builder, preset.0, preset.1);
            assert_eq!(
                look_of(builder.frosted as u8, builder.alpha_map.guess_offset()),
                look
            );
        }
        assert_eq!(look_of(2, 0.5), Look::Custom);
    }

    #[test]
    fn the_glass_slider_reads_back_what_it_wrote() {
        for step in 0..=GLASS_STEPS as u8 {
            let glass = f32::from(step) / GLASS_STEPS;
            let read = alpha_map(glass).guess_offset();
            assert!((read - glass).abs() < 0.03, "{glass} read as {read}");
        }
    }
}
