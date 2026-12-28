//! The interface and monospace font families.

use std::ops::Range;

use cosmic_gpui::{Button, ButtonKind, CosmicTheme, rgba};
use cosmic_theme::{FontConfig, ThemeBuilder};
use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, div, px, uniform_list};

use super::Appearance;
use crate::ui;

#[derive(Default)]
pub(super) struct Families {
    interface: Vec<SharedString>,
    mono: Vec<SharedString>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Which {
    Interface,
    Mono,
}

impl Which {
    fn set(self, builder: &mut ThemeBuilder, family: &str) {
        let font = FontConfig::new(family);
        match self {
            Which::Interface => builder.font = font,
            Which::Mono => builder.mono_font = font,
        }
    }

    fn current(self, builder: &ThemeBuilder) -> &str {
        match self {
            Which::Interface => &builder.font.family,
            Which::Mono => &builder.mono_font.family,
        }
    }
}

/// Every installed family with an upright face, split by spacing. Reads the disk.
pub(super) fn load() -> Families {
    let mut database = fontdb::Database::new();
    database.load_system_fonts();
    let mut families = Families::default();
    for face in database.faces() {
        if face.stretch != fontdb::Stretch::Normal || face.style != fontdb::Style::Normal {
            continue;
        }
        let Some((name, _)) = face.families.first() else {
            continue;
        };
        if face.monospaced {
            families.mono.push(name.clone().into());
        } else {
            families.interface.push(name.clone().into());
        }
    }
    for list in [&mut families.interface, &mut families.mono] {
        list.sort_unstable();
        list.dedup();
    }
    families
}

fn matching(families: &[SharedString], search: &str) -> Vec<SharedString> {
    let search = search.to_lowercase();
    families
        .iter()
        .filter(|family| family.to_lowercase().contains(&search))
        .cloned()
        .collect()
}

impl Appearance {
    fn open_font_list(&mut self, which: Which, cx: &mut Context<Self>) {
        self.font_list = (self.font_list != Some(which)).then_some(which);
        self.font_search
            .update(cx, |search, cx| search.set_text("", cx));
        cx.notify();
    }

    fn font_row(&self, which: Which, label: String, cx: &mut Context<Self>) -> AnyElement {
        let open = self.font_list == Some(which);
        let id = match which {
            Which::Interface => "interface-font",
            Which::Mono => "monospace-font",
        };
        let button = Button::new(id, which.current(&self.builder).to_owned())
            .kind(ButtonKind::Standard)
            .on_click(cx.listener(move |this, _, _, cx| this.open_font_list(which, cx)));
        let row = ui::row(label, None, button);
        if !open {
            return row;
        }
        let all = match which {
            Which::Interface => &self.fonts.interface,
            Which::Mono => &self.fonts.mono,
        };
        let shown = matching(all, self.font_search.read(cx).text());
        let current: SharedString = which.current(&self.builder).to_owned().into();
        let accent = rgba(CosmicTheme::get(cx).accent_color());
        let count = shown.len();
        let list = uniform_list(
            id,
            count,
            cx.processor(move |_, range: Range<usize>, _, cx| {
                shown[range]
                    .iter()
                    .map(|family| {
                        let chosen = family.clone();
                        div()
                            .id(chosen.clone())
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .px(px(8.0))
                            .cursor_pointer()
                            .font_family(family.clone())
                            .when(*family == current, |row| row.text_color(accent))
                            .child(cosmic_gpui::body(family.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.font_list = None;
                                this.change(false, |builder| which.set(builder, &chosen), cx);
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .h(px(32.0 * count.clamp(1, 8) as f32));
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(row)
            .child(self.font_search.clone())
            .child(list)
            .into_any_element()
    }

    pub(super) fn font_rows(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        [
            self.font_row(Which::Interface, fl!("interface-font"), cx),
            self.font_row(Which::Mono, fl!("monospace-font"), cx),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searching_ignores_case() {
        let families: Vec<SharedString> = vec!["Open Sans".into(), "Noto Sans Mono".into()];
        assert_eq!(matching(&families, "MONO"), vec!["Noto Sans Mono"]);
        assert_eq!(matching(&families, "").len(), 2);
    }

    #[test]
    fn each_font_is_stored_in_its_own_field() {
        let mut builder = ThemeBuilder::dark();
        Which::Mono.set(&mut builder, "Fira Mono");
        assert_eq!(builder.mono_font.family, "Fira Mono");
        assert_ne!(builder.font.family, "Fira Mono");
        assert_eq!(Which::Mono.current(&builder), "Fira Mono");
    }
}
