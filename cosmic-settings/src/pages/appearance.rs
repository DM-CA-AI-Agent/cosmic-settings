//! Light or dark, accent color, corner style, density, window frames, frosted
//! glass, fonts, icons, custom colors and saved themes.

use std::path::Path;

use cosmic_config::{ConfigSet, CosmicConfigEntry};
use cosmic_gpui::{Button, ButtonKind, CosmicTheme, Hsv, TextInput, TextInputEvent, rgba};
use cosmic_panel_config::CosmicPanelConfig;
use cosmic_theme::palette::{Srgb, Srgba};
use cosmic_theme::{CornerRadii, Density, Roundness, Spacing, Theme, ThemeBuilder, ThemeMode};
use cosmic_theme_bundle_config::{Mode, Store};
use gpui::prelude::*;
use gpui::{AnyElement, AppContext, Context, Entity, IntoElement, Render, Window, div, px};

use crate::ui;

mod colors;
mod fonts;
mod frosted;
mod icons;
mod previews;
mod themes;

const DENSITIES: [Density; 3] = [Density::Compact, Density::Standard, Density::Spacious];
const ROUNDNESS: [Roundness; 3] = [
    Roundness::Round,
    Roundness::SlightlyRound,
    Roundness::Square,
];
/// The widest window gap and active window outline offered.
const MAX_GAP: u32 = 32;
const MAX_HINT: u32 = 8;

fn builder_config(dark: bool) -> Result<cosmic_config::Config, cosmic_config::Error> {
    if dark {
        ThemeBuilder::dark_config()
    } else {
        ThemeBuilder::light_config()
    }
}

/// What the user has chosen for a mode, over that mode's own defaults.
pub(crate) fn load_builder(dark: bool) -> ThemeBuilder {
    let defaults = || {
        if dark {
            ThemeBuilder::dark()
        } else {
            ThemeBuilder::light()
        }
    };
    let Ok(config) = builder_config(dark) else {
        return defaults();
    };
    // Until a palette has been stored, the entry's own default is the dark one.
    let stored = ThemeBuilder::get_entry(&config);
    let mut builder = match stored {
        Ok(builder) => builder,
        Err((_, partial)) => partial,
    };
    use cosmic_config::ConfigGet;
    if config
        .get::<cosmic_theme::CosmicPalette>("palette")
        .is_err()
    {
        builder.palette = defaults().palette;
    }
    builder
}

/// Stores a mode's choices and the theme they make.
pub(crate) fn save(dark: bool, builder: ThemeBuilder) -> Result<(), String> {
    let chosen = builder_config(dark).map_err(|e| e.to_string())?;
    builder.write_entry(&chosen).map_err(|e| e.to_string())?;
    let built = if dark {
        Theme::dark_config()
    } else {
        Theme::light_config()
    }
    .map_err(|e| e.to_string())?;
    builder
        .build()
        .write_entry(&built)
        .map_err(|e| e.to_string())?;
    // Keeps a saved theme that is in use up to date.
    if let Ok(store) = Store::new()
        && let Err(error) = store.sync_active(Mode::from_is_dark(dark))
    {
        tracing::warn!(?error, "failed to sync the active theme");
    }
    Ok(())
}

/// The gap can't be narrower than the outline drawn in it.
fn gaps(gaps: (u32, u32), active_hint: u32) -> (u32, u32) {
    (gaps.0, gaps.1.max(active_hint))
}

/// `#rrggbb`, with or without the `#`.
fn parse_hex(text: &str) -> Option<Srgb> {
    let hex = text.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some(Srgb::new(part(0)?, part(2)?, part(4)?).into_format())
}

fn accents(builder: &ThemeBuilder) -> [Srgba; 9] {
    let palette = builder.palette.as_ref();
    [
        palette.accent_blue,
        palette.accent_indigo,
        palette.accent_purple,
        palette.accent_pink,
        palette.accent_red,
        palette.accent_orange,
        palette.accent_yellow,
        palette.accent_green,
        palette.accent_warm_grey,
    ]
}

/// Makes the theme in `path` the one in use, for the mode its palette is for.
pub(crate) fn import_file(path: &Path) -> Result<(), String> {
    ron_path(path)?;
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let builder: ThemeBuilder = ron::de::from_str(&text)
        .map_err(|error| format!("{} isn't a theme: {error}", path.display()))?;
    let dark = builder.palette.is_dark();
    let config = ThemeMode::config().map_err(|error| error.to_string())?;
    let mut mode = ThemeMode::get_entry(&config).unwrap_or_else(|(_, mode)| mode);
    if mode.is_dark != dark {
        mode.set_is_dark(&config, dark)
            .map_err(|error| error.to_string())?;
    }
    save(dark, builder)
}

/// Writes the theme of the mode in use to `path`.
pub(crate) fn export_file(path: &Path) -> Result<(), String> {
    ron_path(path)?;
    let config = ThemeMode::config().map_err(|error| error.to_string())?;
    let mode = ThemeMode::get_entry(&config).unwrap_or_else(|(_, mode)| mode);
    let text = ron::ser::to_string_pretty(&load_builder(mode.is_dark), Default::default())
        .map_err(|error| error.to_string())?;
    std::fs::write(path, text)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))
}

fn ron_path(path: &Path) -> Result<(), String> {
    if path.extension().is_some_and(|extension| extension == "ron") {
        Ok(())
    } else {
        Err(format!("a theme file ends in .ron: {}", path.display()))
    }
}

pub struct Appearance {
    mode_config: Option<cosmic_config::Config>,
    mode: ThemeMode,
    builder: ThemeBuilder,
    toolkit: Option<cosmic_config::Config>,
    density: Density,
    /// Whether GTK apps are given the theme too; the settings daemon does that.
    export_to_gnome: bool,
    hex: Entity<TextInput>,
    failed: bool,
    /// The blur and glass sliders are shown even for a named look's values.
    custom_glass: bool,
    fonts: fonts::Families,
    font_list: Option<fonts::Which>,
    font_search: Entity<TextInput>,
    icon_themes: icons::Themes,
    color_inputs: Vec<Entity<TextInput>>,
    /// The color whose picker is open, and where the picker stands.
    picker: Option<(colors::Target, Hsv)>,
    themes: themes::Themes,
    previews: [previews::Preview; 2],
}

impl Appearance {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mode_config = ThemeMode::config().ok();
        let mode = mode_config
            .as_ref()
            .map(|config| ThemeMode::get_entry(config).unwrap_or_else(|(_, mode)| mode))
            .unwrap_or_default();
        let toolkit = super::config("com.system76.CosmicTk");
        let density = super::read(toolkit.as_ref(), "interface_density", Density::Standard);
        let export_to_gnome = super::read(toolkit.as_ref(), "apply_theme_global", false);
        let hex = cx.new(|cx| TextInput::new("#rrggbb", cx).keep_text_on_escape());
        cx.subscribe(&hex, |this, hex, event, cx| {
            if matches!(event, TextInputEvent::Submitted)
                && let Some(color) = parse_hex(hex.read(cx).text())
            {
                this.change(false, |builder| builder.accent = Some(color), cx);
            }
        })
        .detach();
        let search = fl!("type-to-search");
        let font_search = cx.new(|cx| TextInput::new(search, cx));
        cx.subscribe(&font_search, |_, _, _, cx| cx.notify())
            .detach();
        cx.spawn(async move |this, cx| {
            let fonts = cx.background_spawn(async { fonts::load() }).await;
            this.update(cx, |this, cx| {
                this.fonts = fonts;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let themes = cx.background_spawn(async { icons::load() }).await;
            this.update(cx, |this, cx| {
                this.icon_themes = themes;
                cx.notify();
            })
            .ok();
        })
        .detach();
        let color_inputs = colors::inputs(cx);
        let saved = themes::Themes::new(cx);
        let mut page = Self {
            color_inputs,
            picker: None,
            themes: saved,
            previews: previews::load(),
            custom_glass: false,
            fonts: fonts::Families::default(),
            font_list: None,
            font_search,
            icon_themes: icons::Themes::default(),
            builder: load_builder(mode.is_dark),
            mode_config,
            mode,
            toolkit,
            density,
            export_to_gnome,
            hex,
            failed: false,
        };
        page.load_themes(cx);
        page
    }

    /// Takes up the theme on screen again after something else replaced it.
    fn reread(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        self.builder = load_builder(self.mode.is_dark);
        self.density = super::read(self.toolkit.as_ref(), "interface_density", self.density);
        self.previews = previews::load();
        self.list_themes();
        cx.notify();
    }

    /// Changes the theme of the mode in use, or of both modes.
    fn change(&mut self, both: bool, change: impl Fn(&mut ThemeBuilder), cx: &mut Context<Self>) {
        let mut failed = false;
        for dark in [self.mode.is_dark, !self.mode.is_dark]
            .into_iter()
            .take(if both { 2 } else { 1 })
        {
            let mut builder = load_builder(dark);
            change(&mut builder);
            if let Err(error) = save(dark, builder) {
                tracing::error!(error, "failed to save the theme");
                failed = true;
            }
        }
        self.failed = failed;
        self.builder = load_builder(self.mode.is_dark);
        self.previews = previews::load();
        cx.notify();
    }

    fn set_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        if let Some(config) = &self.mode_config
            && let Err(error) = self.mode.set_is_dark(config, dark)
        {
            tracing::error!(%error, "failed to switch the theme mode");
            return;
        }
        self.mode.is_dark = dark;
        self.picker = None;
        self.builder = load_builder(dark);
        self.list_themes();
        // Stores the built theme too, in case this mode never had one.
        self.change(false, |_| {}, cx);
    }

    fn set_density(&mut self, density: Density, cx: &mut Context<Self>) {
        self.density = density;
        let spacing = Spacing::from(density);
        self.change(true, |builder| builder.spacing = spacing, cx);
        super::write(self.toolkit.as_ref(), "interface_density", density);
        super::write(self.toolkit.as_ref(), "header_size", density);
        for name in ["Panel", "Dock"] {
            let Ok(handler) = CosmicPanelConfig::cosmic_config(name) else {
                continue;
            };
            match CosmicPanelConfig::get_entry(&handler) {
                Ok(panel) if panel.name == name => {
                    if let Err(error) = handler.set("spacing", u32::from(spacing.space_none)) {
                        tracing::error!(%error, name, "failed to space the panel");
                    }
                }
                _ => {}
            }
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        let dark = self.mode.is_dark;
        self.custom_glass = false;
        self.font_list = None;
        let defaults = if dark {
            ThemeBuilder::dark()
        } else {
            ThemeBuilder::light()
        };
        self.change(false, |builder| *builder = defaults.clone(), cx);
        self.set_density(Density::Standard, cx);
    }

    fn accent_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = rgba(CosmicTheme::get(cx).background(false).on);
        let chosen = self.builder.accent;
        let same = |a: Srgb, b: Srgba| {
            (a.red - b.red).abs() < 0.002
                && (a.green - b.green).abs() < 0.002
                && (a.blue - b.blue).abs() < 0.002
        };
        let mut swatches = div().flex().flex_wrap().gap(px(8.0));
        for (index, color) in accents(&self.builder).into_iter().enumerate() {
            let value = Srgb::new(color.red, color.green, color.blue);
            // No stored accent means the first one, blue.
            let selected = chosen.map_or(index == 0, |a| same(a, color));
            swatches = swatches.child(
                div()
                    .id(("accent", index))
                    .size(px(32.0))
                    .p(px(3.0))
                    .rounded_full()
                    .border_2()
                    .border_color(if selected {
                        text
                    } else {
                        gpui::transparent_black().into()
                    })
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(rgba(color)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(false, |builder| builder.accent = Some(value), cx);
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(cosmic_gpui::body(fl!("accent-color")))
            .child(swatches)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.picker_swatch(colors::Target::Accent, cx))
                    .child(div().w(px(140.0)).child(self.hex.clone())),
            )
            .children(self.picker_for(colors::Target::Accent, cx))
            .into_any_element()
    }
}

impl Render for Appearance {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = [
            self.mode_cards(cx),
            ui::toggle(
                "auto-switch",
                fl!("auto-switch"),
                None,
                self.mode.auto_switch,
                cx.listener(|this, on: &bool, _, cx| {
                    this.mode.auto_switch = *on;
                    super::write(this.mode_config.as_ref(), "auto_switch", *on);
                    cx.notify();
                }),
                cx,
            ),
            ui::toggle(
                "apply-theme-global",
                fl!("enable-export"),
                Some(fl!("enable-export", "desc")),
                self.export_to_gnome,
                cx.listener(|this, on: &bool, _, cx| {
                    this.export_to_gnome = *on;
                    super::write(this.toolkit.as_ref(), "apply_theme_global", *on);
                    cx.notify();
                }),
                cx,
            ),
        ];
        let colors = [self.accent_row(cx)];

        let radii = self.builder.corner_radii;
        let style: Vec<AnyElement> = ROUNDNESS
            .into_iter()
            .zip([
                fl!("style", "round"),
                fl!("style", "slightly-round"),
                fl!("style", "square"),
            ])
            .enumerate()
            .map(|(index, (roundness, label))| {
                ui::radio(
                    ("style", index),
                    label,
                    radii == CornerRadii::from(roundness),
                    cx.listener(move |this, (): &(), _, cx| {
                        this.change(
                            true,
                            |builder| builder.corner_radii = CornerRadii::from(roundness),
                            cx,
                        );
                    }),
                    cx,
                )
            })
            .collect();

        let density: Vec<AnyElement> = DENSITIES
            .into_iter()
            .zip([
                fl!("interface-density", "compact"),
                fl!("interface-density", "comfortable"),
                fl!("interface-density", "spacious"),
            ])
            .enumerate()
            .map(|(index, (value, label))| {
                ui::radio(
                    ("density", index),
                    label,
                    self.density == value,
                    cx.listener(move |this, (): &(), _, cx| this.set_density(value, cx)),
                    cx,
                )
            })
            .collect();

        let hint = self.builder.active_hint;
        let gap = self.builder.gaps.1;
        let windows = [
            ui::slider(
                "active-hint",
                fl!("window-management-appearance", "active-hint"),
                hint as f32 / MAX_HINT as f32,
                hint.to_string(),
                cx.listener(|this, fraction: &f32, _, cx| {
                    let hint = (fraction * MAX_HINT as f32).round() as u32;
                    if hint != this.builder.active_hint {
                        this.change(
                            true,
                            |builder| {
                                builder.active_hint = hint;
                                builder.gaps = gaps(builder.gaps, hint);
                            },
                            cx,
                        );
                    }
                }),
            ),
            ui::slider(
                "gaps",
                fl!("window-management-appearance", "gaps"),
                gap as f32 / MAX_GAP as f32,
                gap.to_string(),
                cx.listener(|this, fraction: &f32, _, cx| {
                    let gap = (fraction * MAX_GAP as f32).round() as u32;
                    if gap != this.builder.gaps.1 {
                        this.change(
                            true,
                            |builder| {
                                builder.gaps = gaps((builder.gaps.0, gap), builder.active_hint);
                            },
                            cx,
                        );
                    }
                }),
            ),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .when(self.failed, |page| {
                page.child(cosmic_gpui::body("The theme couldn't be saved."))
            })
            .child(ui::section(Some(fl!("mode")), mode, cx))
            .child(ui::section(
                Some(fl!("theme-bundles")),
                self.theme_rows(cx),
                cx,
            ))
            .child(ui::section(Some(fl!("colors")), colors, cx))
            .child(ui::section(Some(fl!("custom")), self.color_rows(cx), cx))
            .child(ui::section(Some(fl!("style")), style, cx))
            .child(ui::section(Some(fl!("interface-density")), density, cx))
            .child(ui::section(
                Some(fl!("window-management-appearance")),
                windows,
                cx,
            ))
            .child(ui::section(
                Some(fl!("style", "frosted-glass")),
                self.frosted_rows(cx),
                cx,
            ))
            .child(ui::section(
                Some(fl!("font-and-icons")),
                self.font_rows(cx),
                cx,
            ))
            .child(ui::section(
                Some(fl!("icon-theme")),
                [self.icon_grid(cx)],
                cx,
            ))
            .child(ui::section(
                Some(fl!("cursor-theme")),
                self.cursor_rows(cx),
                cx,
            ))
            .child(
                div().flex().justify_end().child(
                    Button::new("reset", fl!("reset-to-default"))
                        .kind(ButtonKind::Standard)
                        .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_parse_with_or_without_the_hash() {
        assert_eq!(parse_hex("#ff0000"), Some(Srgb::new(1.0, 0.0, 0.0)));
        assert_eq!(parse_hex(" 0000FF "), Some(Srgb::new(0.0, 0.0, 1.0)));
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(parse_hex("#gg0000"), None);
        assert_eq!(parse_hex("#ééé"), None);
    }

    #[test]
    fn the_gap_holds_the_outline() {
        assert_eq!(gaps((0, 8), 3), (0, 8));
        assert_eq!(gaps((0, 2), 5), (0, 5));
    }
}
