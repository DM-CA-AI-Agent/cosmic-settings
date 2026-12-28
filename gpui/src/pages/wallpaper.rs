//! The desktop background: images, colors and slideshows, per display.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cosmic_bg_config::{Color, Config as Backgrounds, Entry, ScalingMode, Source};
use cosmic_gpui::{Button, CosmicTheme, rgba, rgba_image};
use cosmic_settings_wallpaper as wallpaper;
use cosmic_theme_bundle_config::Store;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, IntoElement, ObjectFit, PathPromptOptions, Render, RenderImage,
    StyledImage, Task, Window, div, img, linear_color_stop, linear_gradient, px,
};

use crate::ui::{self, Dropdown};

#[allow(dead_code)]
#[path = "../../../cosmic-settings/src/pages/desktop/wallpaper/config.rs"]
mod prefs;

/// Seconds between slideshow pictures, as offered in the dropdown.
const ROTATIONS: [u64; 6] = [300, 600, 900, 1800, 3600, 7200];

/// Which choice a stored frequency shows as: the first one long enough.
fn rotation_choice(seconds: u64) -> usize {
    ROTATIONS
        .iter()
        .position(|r| seconds <= *r)
        .unwrap_or(ROTATIONS.len() - 1)
}

/// The settings for the live background of the light or dark mode in use.
fn context() -> Option<cosmic_bg_config::Context> {
    let themed = Store::new()
        .ok()
        .and_then(|store| store.display_background(store.current_mode()).ok());
    themed.or_else(|| cosmic_bg_config::context().ok())
}

fn entry_for<'a>(backgrounds: &'a Backgrounds, output: &str) -> &'a Entry {
    if backgrounds.same_on_all {
        &backgrounds.default_background
    } else {
        backgrounds
            .entry(output)
            .unwrap_or(&backgrounds.default_background)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Category {
    Images,
    Colors,
}

struct Picture {
    path: PathBuf,
    image: Arc<RenderImage>,
}

pub struct Wallpaper {
    runtime: tokio::runtime::Handle,
    prefs: prefs::Config,
    backgrounds: Backgrounds,
    /// Connector names of the connected displays.
    outputs: Vec<String>,
    output: usize,
    category: Category,
    pictures: Vec<Picture>,
    failed: bool,
    _displays: Task<()>,
    _pictures: Task<()>,
}

impl Wallpaper {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let listed = runtime.spawn(async {
            let context = context()?;
            Some(wallpaper::config_for(context).await)
        });
        let displays = cx.spawn(async move |this, cx| {
            let Ok(Some((backgrounds, displays))) = listed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let mut outputs: Vec<String> = displays.into_keys().collect();
                // The built-in screen first, then by name.
                outputs.sort_by_key(|name| (!name.starts_with("eDP"), name.clone()));
                this.outputs = outputs;
                if matches!(
                    entry_for(&backgrounds, this.output_name()).source,
                    Source::Color(_)
                ) {
                    this.category = Category::Colors;
                }
                this.backgrounds = backgrounds;
                cx.notify();
            });
        });
        cx.on_release(|this, cx| this.drop_pictures(cx)).detach();
        let mut this = Self {
            runtime,
            prefs: prefs::Config::new(),
            backgrounds: context()
                .and_then(|context| Backgrounds::load(&context).ok())
                .unwrap_or_default(),
            outputs: Vec::new(),
            output: 0,
            category: Category::Images,
            pictures: Vec::new(),
            failed: false,
            _displays: displays,
            _pictures: Task::ready(()),
        };
        this.load_pictures(cx);
        this
    }

    fn drop_pictures(&mut self, cx: &mut App) {
        for picture in self.pictures.drain(..) {
            cx.drop_image(picture.image, None);
        }
    }

    /// Reads the current folder's pictures, then the ones added one by one.
    fn load_pictures(&mut self, cx: &mut Context<Self>) {
        self.drop_pictures(cx);
        let folder = self.prefs.current_folder();
        let added = self.prefs.custom_images().to_vec();
        let (sender, mut receiver) = mpsc::unbounded();
        self.runtime.spawn(async move {
            let mut found = wallpaper::load_each_from_path(folder).await;
            while let Some((path, image, _)) = found.next().await {
                if sender.unbounded_send((path, image)).is_err() {
                    return;
                }
            }
            for path in added {
                let loading =
                    tokio::task::spawn_blocking(move || wallpaper::load_image_with_thumbnail(path));
                if let Ok(Some((path, image, _))) = loading.await
                    && sender.unbounded_send((path, image)).is_err()
                {
                    return;
                }
            }
        });
        self._pictures = cx.spawn(async move |this, cx| {
            while let Some((path, image)) = receiver.next().await {
                let Some(image) = rgba_image(image.width(), image.height(), &image) else {
                    continue;
                };
                let added = this.update(cx, |this, cx| {
                    if !this.pictures.iter().any(|p| p.path == path) {
                        this.pictures.push(Picture { path, image });
                        this.pictures.sort_by(|a, b| a.path.cmp(&b.path));
                        cx.notify();
                    }
                });
                if added.is_err() {
                    return;
                }
            }
        });
    }

    fn output_name(&self) -> &str {
        if self.backgrounds.same_on_all {
            return "all";
        }
        self.outputs.get(self.output).map_or("all", String::as_str)
    }

    fn entry(&self) -> &Entry {
        entry_for(&self.backgrounds, self.output_name())
    }

    fn fits(&self) -> bool {
        matches!(self.entry().scaling_mode, ScalingMode::Fit(_))
    }

    /// Makes `source` the background of the chosen display.
    fn apply(&mut self, source: Source, fit: bool, cx: &mut Context<Self>) {
        let Some(context) = context() else {
            self.failed = true;
            cx.notify();
            return;
        };
        let output = self.output_name().to_string();
        let old = self.entry().clone();
        let scaling = if fit {
            ScalingMode::Fit([0.0, 0.0, 0.0])
        } else {
            ScalingMode::Zoom
        };
        let mut entry = Entry::new(output.clone(), source);
        entry.scaling_mode = scaling;
        entry.rotation_frequency = self.prefs.rotation_frequency;
        entry.sampling_method = old.sampling_method;
        entry.filter_method = old.filter_method;

        if let Err(error) = context.set_same_on_all(self.backgrounds.same_on_all) {
            tracing::warn!(?error, "failed to save the same-on-all setting");
        }
        if self.backgrounds.same_on_all {
            self.backgrounds.backgrounds.clear();
            self.backgrounds.outputs.clear();
        } else {
            self.backgrounds.backgrounds.retain(|e| e.output != output);
        }
        wallpaper::set(&mut self.backgrounds, &context, entry);
        // Shows what was stored, which also tells when nothing was.
        match Backgrounds::load(&context) {
            Ok(stored) => {
                self.backgrounds = stored;
                self.failed = false;
            }
            Err(error) => {
                tracing::error!(?error, "failed to read the background back");
                self.failed = true;
            }
        }
        cx.notify();
    }

    fn slideshow(&self) -> bool {
        matches!(&self.entry().source, Source::Path(path) if path.is_dir())
    }

    fn set_slideshow(&mut self, on: bool, cx: &mut Context<Self>) {
        let source = if on {
            Some(self.prefs.current_folder())
        } else {
            self.pictures.first().map(|p| p.path.clone())
        };
        if let Some(path) = source {
            self.apply(Source::Path(path), self.fits(), cx);
        }
    }

    fn open_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if let Err(error) = self.prefs.add_recent_folder(folder.clone()) {
            tracing::error!(?error, "failed to remember the folder");
        }
        if let Err(error) = self.prefs.set_current_folder(Some(folder)) {
            tracing::error!(?error, "failed to remember the folder");
        }
        self.category = Category::Images;
        self.load_pictures(cx);
        cx.notify();
    }

    /// Asks for a folder to show, or an image to add to the list.
    fn browse(&mut self, folder: bool, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: !folder,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if folder {
                    if let Some(path) = paths.into_iter().next() {
                        this.open_folder(path, cx);
                    }
                    return;
                }
                for path in paths {
                    if let Err(error) = this.prefs.add_custom_image(path) {
                        tracing::error!(?error, "failed to remember the image");
                    }
                }
                this.load_pictures(cx);
            });
        })
        .detach();
    }

    fn preview(&self, cx: &App) -> AnyElement {
        let theme = CosmicTheme::get(cx);
        let frame = div()
            .w(px(300.0))
            .h(px(169.0))
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(rgba(theme.background(false).component.base));
        match &self.entry().source {
            Source::Color(color) => swatch(frame, color),
            Source::Path(path) => {
                // A slideshow previews its first picture.
                let picture = self
                    .pictures
                    .iter()
                    .find(|p| p.path == *path || p.path.starts_with(path));
                let fit = if self.fits() {
                    ObjectFit::Contain
                } else {
                    ObjectFit::Cover
                };
                frame.children(picture.map(|p| {
                    img(p.image.clone())
                        .size_full()
                        .rounded(px(8.0))
                        .object_fit(fit)
                }))
            }
        }
        .into_any_element()
    }

    fn gallery(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent = rgba(CosmicTheme::get(cx).accent_color());
        let selected = match &self.entry().source {
            Source::Path(path) => Some(path.clone()),
            Source::Color(_) => None,
        };
        let color = match &self.entry().source {
            Source::Color(color) => Some(color.clone()),
            Source::Path(_) => None,
        };
        let tile = |index: usize, selected: bool| {
            div()
                .id(("tile", index))
                .w(px(158.0))
                .h(px(105.0))
                .p(px(2.0))
                .rounded(px(10.0))
                .border_2()
                .border_color(if selected {
                    accent
                } else {
                    gpui::transparent_black().into()
                })
                .cursor_pointer()
        };
        let grid = div().flex().flex_wrap().gap(px(8.0));
        match self.category {
            Category::Images => {
                grid.children(self.pictures.iter().enumerate().map(|(index, picture)| {
                    let path = picture.path.clone();
                    let chosen = selected.as_deref() == Some(Path::new(&path));
                    tile(index, chosen)
                        .child(
                            img(picture.image.clone())
                                .size_full()
                                .rounded(px(8.0))
                                .object_fit(ObjectFit::Cover),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply(Source::Path(path.clone()), this.fits(), cx);
                        }))
                }))
            }
            Category::Colors => {
                let colors = wallpaper::DEFAULT_COLORS
                    .iter()
                    .chain(self.prefs.custom_colors())
                    .cloned();
                grid.children(colors.enumerate().map(|(index, value)| {
                    let chosen = color.as_ref() == Some(&value);
                    tile(index, chosen)
                        .child(swatch(div().size_full().rounded(px(8.0)), &value))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply(Source::Color(value.clone()), this.fits(), cx);
                        }))
                }))
            }
        }
        .into_any_element()
    }
}

fn channel(value: [f32; 3]) -> gpui::Rgba {
    gpui::Rgba {
        r: value[0],
        g: value[1],
        b: value[2],
        a: 1.0,
    }
}

fn swatch(base: gpui::Div, color: &Color) -> gpui::Div {
    match color {
        Color::Single(value) => base.bg(channel(*value)),
        Color::Gradient(gradient) => match (gradient.colors.first(), gradient.colors.last()) {
            (Some(from), Some(to)) => base.bg(linear_gradient(
                gradient.radius,
                linear_color_stop(channel(*from), 0.0),
                linear_color_stop(channel(*to), 1.0),
            )),
            _ => base,
        },
    }
}

impl Render for Wallpaper {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut options = vec![ui::toggle(
            "same-on-all",
            fl!("wallpaper", "same"),
            None,
            self.backgrounds.same_on_all,
            cx.listener(|this, on: &bool, _, cx| {
                let entry = this.entry().clone();
                let fit = this.fits();
                this.backgrounds.same_on_all = *on;
                this.apply(entry.source, fit, cx);
            }),
            cx,
        )];
        if !self.backgrounds.same_on_all && self.outputs.len() > 1 {
            let displays = Dropdown::new(
                "output",
                self.outputs.clone(),
                Some(self.output),
                cx.listener(|this, index: &usize, _, cx| {
                    this.output = *index;
                    cx.notify();
                }),
            );
            options.push(ui::row(fl!("display"), None, displays));
        }
        options.push(ui::row(
            fl!("wallpaper", "fit"),
            None,
            Dropdown::new(
                "fit",
                vec![fl!("fill"), fl!("fit-to-screen")],
                Some(usize::from(self.fits())),
                cx.listener(|this, index: &usize, _, cx| {
                    let source = this.entry().source.clone();
                    this.apply(source, *index == 1, cx);
                }),
            ),
        ));
        options.push(ui::toggle(
            "slideshow",
            fl!("wallpaper", "slide"),
            None,
            self.slideshow(),
            cx.listener(|this, on: &bool, _, cx| this.set_slideshow(*on, cx)),
            cx,
        ));
        if self.slideshow() {
            let labels = ROTATIONS
                .iter()
                .map(|seconds| {
                    if *seconds >= 3600 {
                        fl!("x-hours", number = (seconds / 3600))
                    } else {
                        fl!("x-minutes", number = (seconds / 60))
                    }
                })
                .collect();
            let rotation = Dropdown::new(
                "rotation",
                labels,
                Some(rotation_choice(self.prefs.rotation_frequency)),
                cx.listener(|this, index: &usize, _, cx| {
                    let Some(seconds) = ROTATIONS.get(*index) else {
                        return;
                    };
                    if let Err(error) = this.prefs.change_rotation_frequency(*seconds) {
                        tracing::warn!(?error, "failed to save the rotation frequency");
                    }
                    let source = this.entry().source.clone();
                    this.apply(source, this.fits(), cx);
                }),
            );
            options.push(ui::row(fl!("wallpaper", "change"), None, rotation));
        }

        // The wallpapers, the colors, recently used folders, and opening one.
        let recent: Vec<PathBuf> = self.prefs.recent_folders().iter().cloned().collect();
        let default = prefs::Config::default_folder();
        let mut labels = vec![fl!("wallpaper", "plural"), fl!("colors")];
        labels.extend(recent.iter().map(|folder| {
            folder
                .file_name()
                .unwrap_or(folder.as_os_str())
                .to_string_lossy()
                .into_owned()
        }));
        labels.push(fl!("open-new-folder"));
        let folder = self.prefs.current_folder();
        let chosen = match self.category {
            Category::Colors => Some(1),
            Category::Images if folder == default => Some(0),
            Category::Images => recent.iter().position(|f| *f == folder).map(|i| i + 2),
        };
        let last = labels.len() - 1;
        let category = Dropdown::new(
            "category",
            labels,
            chosen,
            cx.listener(move |this, index: &usize, _, cx| match *index {
                0 => this.open_folder(default.clone(), cx),
                1 => {
                    this.category = Category::Colors;
                    cx.notify();
                }
                index if index == last => this.browse(true, cx),
                index => {
                    if let Some(folder) = recent.get(index - 2) {
                        this.open_folder(folder.clone(), cx);
                    }
                }
            }),
        );
        let add = (self.category == Category::Images).then(|| {
            Button::new("add-image", fl!("wallpaper", "image-dialog"))
                .on_click(cx.listener(|this, _, _, cx| this.browse(false, cx)))
        });

        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(div().flex().justify_center().child(self.preview(cx)))
            .when(self.failed, |page| {
                page.child(cosmic_gpui::body("The background couldn't be saved."))
            })
            .child(ui::section(None, options, cx))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .child(category)
                    .children(add),
            )
            .child(self.gallery(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_frequencies_show_the_next_choice_up() {
        assert_eq!(rotation_choice(0), 0);
        assert_eq!(rotation_choice(600), 1);
        assert_eq!(rotation_choice(601), 2);
        assert_eq!(rotation_choice(100_000), 5);
    }
}
