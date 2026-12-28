//! Colors the user sets over what the theme would derive on its own.

use cosmic_gpui::{Button, ButtonKind, CosmicTheme, TextInput, TextInputEvent, rgba};
use cosmic_theme::ThemeBuilder;
use cosmic_theme::palette::{Srgb, Srgba};
use gpui::prelude::*;
use gpui::{AnyElement, AppContext, Context, Entity, div, px};

use super::{Appearance, parse_hex};
use crate::ui;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Field {
    Background,
    Container,
    Text,
    Control,
    WindowHint,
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
    pub(super) fn color_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let divider = rgba(CosmicTheme::get(cx).background(false).divider);
        FIELDS
            .into_iter()
            .zip(&self.color_inputs)
            .enumerate()
            .map(|(index, (field, input))| {
                let chosen = field.get(&self.builder);
                let swatch = div()
                    .size(px(24.0))
                    .rounded_full()
                    .border_2()
                    .border_color(divider)
                    .when_some(chosen, |swatch, color| swatch.bg(rgba(color)));
                let reset = chosen.map(|_| {
                    Button::new(("color-auto", index), fl!("auto"))
                        .kind(ButtonKind::Standard)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change(false, |builder| field.set(builder, None), cx);
                        }))
                });
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(reset)
                    .child(swatch)
                    .child(div().w(px(120.0)).child(input.clone()));
                ui::row(field.label(), None, controls)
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
