//! Icon and cursor themes installed for this user or the system.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cosmic_gpui::{CosmicTheme, rgba};
use gpui::prelude::*;
use gpui::{AnyElement, Context, div, img, px, svg};

use super::Appearance;

/// The icons a theme is previewed with, each with a fallback name.
const PREVIEW: [[&str; 2]; 6] = [
    ["folder", "folder-symbolic"],
    ["user-home", "user-home-symbolic"],
    ["text-x-generic", "text-x-generic-symbolic"],
    ["image-x-generic", "images-x-generic-symbolic"],
    ["audio-x-generic", "audio-x-generic-symbolic"],
    ["video-x-generic", "video-x-generic-symbolic"],
];

pub(super) struct IconTheme {
    /// The folder's name, which is what the configuration stores.
    id: String,
    name: String,
    previews: Vec<PathBuf>,
}

#[derive(Default)]
pub(super) struct Themes {
    icons: Vec<IconTheme>,
    cursors: Vec<(String, String)>,
}

#[derive(Debug, PartialEq)]
struct Index {
    name: String,
    hidden: bool,
    has_icons: bool,
}

fn parse_index(text: &str) -> Option<Index> {
    let mut name = None;
    let mut hidden = false;
    let mut has_icons = false;
    let mut in_header = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_header = line == "[Icon Theme]";
        } else if in_header && let Some((key, value)) = line.split_once('=') {
            match key.trim() {
                "Name" => name = Some(value.trim().to_owned()),
                "Hidden" => hidden = value.trim() == "true",
                "Directories" => has_icons = !value.trim().is_empty(),
                _ => {}
            }
        }
    }
    Some(Index {
        name: name.filter(|name| !name.is_empty())?,
        hidden,
        has_icons,
    })
}

/// Where themes are looked for. The first place a theme is found wins.
fn search_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".local/share")));
    let data_dirs = std::env::var_os("XDG_DATA_DIRS")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.map(|home| home.join(".icons"))
        .into_iter()
        .chain(data_home.map(|dir| dir.join("icons")))
        .chain(std::env::split_paths(&data_dirs).map(|dir| dir.join("icons")))
        .collect()
}

/// Icon themes and cursor themes under `dirs`, by display name.
fn scan(dirs: &[PathBuf], preview: impl Fn(&str) -> Vec<PathBuf>) -> Themes {
    let mut found: BTreeMap<String, (Index, bool)> = BTreeMap::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Ok(id) = entry.file_name().into_string() else {
                continue;
            };
            let path: &Path = &entry.path();
            let cursors = path.join("cursors").is_dir();
            let index = std::fs::read_to_string(path.join("index.theme"))
                .ok()
                .and_then(|text| parse_index(&text))
                // A cursor theme needs no index of its own.
                .or_else(|| {
                    cursors.then(|| Index {
                        name: id.clone(),
                        hidden: false,
                        has_icons: false,
                    })
                });
            let Some(index) = index else {
                continue;
            };
            found
                .entry(id)
                .and_modify(|(_, has)| *has |= cursors)
                .or_insert((index, cursors));
        }
    }
    let mut themes = Themes::default();
    for (id, (index, cursors)) in found {
        if index.hidden {
            continue;
        }
        if cursors {
            themes.cursors.push((id.clone(), index.name.clone()));
        }
        if index.has_icons {
            themes.icons.push(IconTheme {
                previews: preview(&id),
                id,
                name: index.name,
            });
        }
    }
    themes.icons.sort_by_key(|theme| theme.name.to_lowercase());
    themes.cursors.sort_by_key(|(_, name)| name.to_lowercase());
    themes
}

/// Reads the disk, a lot of it.
pub(super) fn load() -> Themes {
    scan(&search_dirs(), |theme| {
        PREVIEW
            .iter()
            .filter_map(|names| {
                names
                    .iter()
                    .find_map(|name| cosmic_gpui::lookup_themed_icon(name, theme))
            })
            .collect()
    })
}

impl Appearance {
    pub(super) fn icon_grid(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = CosmicTheme::get(cx);
        let layer = theme.primary(false);
        let on = rgba(layer.on);
        let accent = rgba(theme.accent_color());
        let mut grid = div().flex().flex_wrap().gap(px(12.0));
        for (index, icons) in self.icon_themes.icons.iter().enumerate() {
            let selected = icons.id == self.builder.icon_theme;
            let id = icons.id.clone();
            let previews = icons.previews.iter().map(|path| {
                let symbolic = path
                    .file_stem()
                    .is_some_and(|stem| stem.to_string_lossy().ends_with("-symbolic"));
                if symbolic && path.extension().is_some_and(|ext| ext == "svg") {
                    svg()
                        .external_path(path.to_string_lossy().into_owned())
                        .size(px(32.0))
                        .text_color(on)
                        .into_any_element()
                } else {
                    img(path.clone()).size(px(32.0)).into_any_element()
                }
            });
            grid = grid.child(
                div()
                    .id(("icon-theme", index))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .w(px(136.0))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_center()
                            .gap(px(6.0))
                            .w(px(128.0))
                            .min_h(px(84.0))
                            .p(px(6.0))
                            .rounded(px(8.0))
                            .border_2()
                            .border_color(if selected {
                                accent
                            } else {
                                rgba(layer.divider)
                            })
                            .children(previews),
                    )
                    .child(cosmic_gpui::caption(icons.name.clone()).text_center())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(false, |builder| builder.icon_theme = id.clone(), cx);
                    })),
            );
        }
        grid.into_any_element()
    }

    pub(super) fn cursor_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let chosen = self.builder.cursor_theme.as_deref();
        std::iter::once((None, fl!("default")))
            .chain(
                self.icon_themes
                    .cursors
                    .iter()
                    .map(|(id, name)| (Some(id.clone()), name.clone())),
            )
            .enumerate()
            .map(|(index, (id, name))| {
                crate::ui::radio(
                    ("cursor-theme", index),
                    name,
                    chosen == id.as_deref(),
                    cx.listener(move |this, (): &(), _, cx| {
                        this.change(false, |builder| builder.cursor_theme = id.clone(), cx);
                    }),
                    cx,
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_index_needs_a_name_and_only_its_header_counts() {
        let index = parse_index(
            "[Icon Theme]\nName=Pop\nDirectories=48x48/places\n[48x48/places]\nName=no\n",
        );
        assert_eq!(
            index,
            Some(Index {
                name: "Pop".into(),
                hidden: false,
                has_icons: true
            })
        );
        assert_eq!(parse_index("[Icon Theme]\nHidden=true\n"), None);
    }

    #[test]
    fn scanning_separates_icons_from_cursors_and_skips_hidden_themes() {
        let dir = tempfile::tempdir().unwrap();
        let theme = |id: &str, index: &str, cursors: bool| {
            let path = dir.path().join(id);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("index.theme"), index).unwrap();
            if cursors {
                std::fs::create_dir(path.join("cursors")).unwrap();
            }
        };
        theme("Icons", "[Icon Theme]\nName=Icons\nDirectories=a", false);
        theme("Pointer", "[Icon Theme]\nName=Pointer", true);
        theme(
            "Secret",
            "[Icon Theme]\nName=Secret\nHidden=true\nDirectories=a",
            true,
        );
        std::fs::create_dir_all(dir.path().join("bare/cursors")).unwrap();

        let themes = scan(&[dir.path().to_path_buf()], |_| Vec::new());
        let icons: Vec<&str> = themes.icons.iter().map(|t| t.id.as_str()).collect();
        let cursors: Vec<&str> = themes.cursors.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(icons, ["Icons"]);
        assert_eq!(cursors, ["bare", "Pointer"]);
    }
}
