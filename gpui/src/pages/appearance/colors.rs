//! Colors the user sets over what the theme would derive on its own.

use cosmic_gpui::{
    Button, ButtonKind, ColorPicker, CosmicTheme, Hsv, TextInput, TextInputEvent, rgba,
};
use cosmic_theme::ThemeBuilder;
use cosmic_theme::palette::{Srgb, Srgba};
use gpui::prelude::*;
use gpui::{AnyElement, AppContext, Context, Entity, div, px};

use super::{Appearance, accents, parse_hex};
use crate::ui;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Field {
    Background,
    Container,
    Text,
    Control,
    WindowHint,
}

/// A color that has a picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    Accent,
    Field(Field),
}

const FIELDS: [Field; 5] = [
    Field::Background,
    Field::Container,
    Field::Text,
    Field::Control,
    Field::WindowHint,
];

fn opaque(color: Srgb) -> Srgba {
    Srgba::new(color.red, color.green, color.blue, 1.0)
}

impl Field {
    /// `None` leaves the color to the theme.
    fn set(self, builder: &mut ThemeBuilder, color: Option<Srgb>) {
        match self {
            Field::Background => builder.bg_color = color.map(opaque),
            Field::Container => builder.primary_container_bg = color.map(opaque),
            Field::Text => builder.text_tint = color,
            Field::Control => builder.neutral_tint = color,
            Field::WindowHint => builder.window_hint = color,
        }
    }

    fn get(self, builder: &ThemeBuilder) -> Option<Srgba> {
        match self {
            Field::Background => builder.bg_color,
            Field::Container => builder.primary_container_bg,
            Field::Text => builder.text_tint.map(opaque),
            Field::Control => builder.neutral_tint.map(opaque),
            Field::WindowHint => builder.window_hint.map(opaque),
        }
    }

    fn label(self) -> String {
        match self {
            Field::Background => fl!("app-background"),
            Field::Container => fl!("container-background"),
            Field::Text => fl!("text-tint"),
            Field::Control => fl!("control-tint"),
            Field::WindowHint => fl!("window-hint-accent"),
        }
    }
}

/// One `#rrggbb` box for each color.
pub(super) fn inputs(cx: &mut Context<Appearance>) -> Vec<Entity<TextInput>> {
    FIELDS
        .into_iter()
        .map(|field| {
            let input = cx.new(|cx| TextInput::new("#rrggbb", cx).keep_text_on_escape());
            cx.subscribe(&input, move |this, input, event, cx| {
                if matches!(event, TextInputEvent::Submitted)
                    && let Some(color) = parse_hex(input.read(cx).text())
                {
                    input.update(cx, |input, cx| input.set_text("", cx));
                    this.change(false, |builder| field.set(builder, Some(color)), cx);
                }
            })
            .detach();
            input
        })
        .collect()
}

impl Appearance {
    /// The color a target has now, or the one on screen when it is left to the
    /// theme.
    fn shown(&self, target: Target, cx: &Context<Self>) -> Srgba {
        match target {
            Target::Accent => self
                .builder
                .accent
                .map_or(accents(&self.builder)[0], opaque),
            Target::Field(field) => field.get(&self.builder).unwrap_or_else(|| {
                let theme = CosmicTheme::get(cx);
                let background = theme.background(false);
                match field {
                    Field::Background => background.base,
                    Field::Container => theme.primary(false).base,
                    Field::Text => background.on,
                    Field::Control => background.component.base,
                    Field::WindowHint => theme.accent_color(),
                }
            }),
        }
    }

    /// The round button that opens and closes a target's picker.
    pub(super) fn picker_swatch(&self, target: Target, cx: &mut Context<Self>) -> AnyElement {
        let theme = CosmicTheme::get(cx);
        let open = self.picker.is_some_and(|(open, _)| open == target);
        let border = rgba(if open {
            theme.accent_color()
        } else {
            theme.background(false).divider
        });
        let color = match (target, self.picker) {
            (_, Some((picked, color))) if picked == target => color.rgba(),
            _ => rgba(self.shown(target, cx)),
        };
        let index = match target {
            Target::Accent => 0,
            Target::Field(field) => 1 + field as usize,
        };
        div()
            .id(("color-swatch", index))
            .size(px(24.0))
            .rounded_full()
            .border_2()
            .border_color(border)
            .bg(color)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picker = if open {
                    None
                } else {
                    let shown = this.shown(target, cx);
                    Some((
                        target,
                        Hsv::from_rgb(shown.color.red, shown.color.green, shown.color.blue),
                    ))
                };
                cx.notify();
            }))
            .into_any_element()
    }

    /// The picker, when it is the one open.
    pub(super) fn picker_for(&self, target: Target, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, color) = self.picker.filter(|(open, _)| *open == target)?;
        let view = cx.entity();
        let release = view.clone();
        // The theme is rebuilt for the whole desktop when it is saved, so it
        // is saved only once the pointer lets go.
        let picker = ColorPicker::new(
            "color-picker",
            color,
            move |color, _, cx| {
                view.update(cx, |this, cx| {
                    this.picker = Some((target, color));
                    cx.notify();
                });
            },
            move |color, _, cx| {
                release.update(cx, |this, cx| {
                    this.picker = Some((target, color));
                    let [r, g, b] = color.to_rgb();
                    let color = Some(Srgb::new(r, g, b));
                    match target {
                        Target::Accent => this.change(false, |builder| builder.accent = color, cx),
                        Target::Field(field) => {
                            this.change(false, |builder| field.set(builder, color), cx);
                        }
                    }
                });
            },
        );
        Some(div().py(px(8.0)).child(picker).into_any_element())
    }

    pub(super) fn color_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        FIELDS
            .into_iter()
            .zip(&self.color_inputs)
            .enumerate()
            .map(|(index, (field, input))| {
                let target = Target::Field(field);
                let reset = field.get(&self.builder).map(|_| {
                    Button::new(("color-auto", index), fl!("auto"))
                        .kind(ButtonKind::Standard)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.picker = None;
                            this.change(false, |builder| field.set(builder, None), cx);
                        }))
                });
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(reset)
                    .child(self.picker_swatch(target, cx))
                    .child(div().w(px(120.0)).child(input.clone()));
                div()
                    .flex()
                    .flex_col()
                    .child(ui::row(field.label(), None, controls))
                    .children(self.picker_for(target, cx))
                    .into_any_element()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_color_is_stored_apart_and_can_be_left_to_the_theme() {
        let red = Srgb::new(1.0, 0.0, 0.0);
        for field in FIELDS {
            let mut builder = ThemeBuilder::dark();
            field.set(&mut builder, Some(red));
            assert_eq!(field.get(&builder), Some(opaque(red)));
            for other in FIELDS.into_iter().filter(|other| *other != field) {
                assert_eq!(other.get(&builder), None, "{field:?} also set {other:?}");
            }
            field.set(&mut builder, None);
            assert_eq!(field.get(&builder), None);
        }
    }
}
