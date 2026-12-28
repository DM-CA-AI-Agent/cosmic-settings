//! The two cards that show what light and dark look like, and switch between
//! them.

use cosmic_gpui::{CosmicTheme, radius, rgba};
use cosmic_theme::palette::Srgba;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, div, px};

use super::{Appearance, load_builder};

/// The colors of one mode's theme.
#[derive(Clone, Copy)]
pub(super) struct Preview {
    background: Srgba,
    container: Srgba,
    text: Srgba,
    accent: Srgba,
}

/// Light first, then dark, as the cards are laid out.
pub(super) fn load() -> [Preview; 2] {
    [false, true].map(|dark| {
        let theme = load_builder(dark).build();
        Preview {
            background: theme.background(false).base,
            container: theme.primary(false).base,
            text: theme.background(false).on,
            accent: theme.accent.base,
        }
    })
}

/// A small window in the colors of `preview`.
fn window(preview: Preview) -> Div {
    let line =
        |width: f32, color: Srgba| div().w(px(width)).h(px(6.0)).rounded_full().bg(rgba(color));
    let sidebar = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(8.0))
        .child(line(36.0, preview.accent))
        .child(line(28.0, preview.text))
        .child(line(32.0, preview.text));
    let content = div()
        .flex_1()
        .flex()
        .flex_col()
        .justify_between()
        .m(px(8.0))
        .p(px(8.0))
        .rounded(px(6.0))
        .bg(rgba(preview.container))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(line(72.0, preview.text))
                .child(line(96.0, preview.text))
                .child(line(56.0, preview.text)),
        )
        .child(div().flex().justify_end().child(line(40.0, preview.accent)));
    div()
        .w_full()
        .h(px(104.0))
        .rounded(px(6.0))
        .flex()
        .bg(rgba(preview.background))
        .child(sidebar)
        .child(content)
}

impl Appearance {
    pub(super) fn mode_cards(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = CosmicTheme::get(cx);
        let accent = rgba(theme.accent_color());
        let divider = rgba(theme.background(false).divider);
        let corner = radius(theme.corner_radii.radius_s);
        let cards = [(false, fl!("light")), (true, fl!("dark"))]
            .into_iter()
            .zip(self.previews)
            .map(|((dark, label), preview)| {
                let selected = self.mode.is_dark == dark;
                div()
                    .id(("mode", usize::from(dark)))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .child(
                        div()
                            .w_full()
                            .p(px(2.0))
                            .rounded(corner)
                            .border_2()
                            .border_color(if selected { accent } else { divider })
                            .child(window(preview)),
                    )
                    .child(cosmic_gpui::body(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_dark(dark, cx)))
            });
        div()
            .flex()
            .gap(px(16.0))
            .py(px(8.0))
            .children(cards)
            .into_any_element()
    }
}
