//! Saved themes: switch between them, save the current look, import and export.

use std::path::{Path, PathBuf};

use cosmic_config::ConfigGet;
use cosmic_gpui::{Button, ButtonKind, TextInput, TextInputEvent};
use cosmic_theme::ThemeBuilder;
use cosmic_theme_bundle_config::{Bundle, Mode, Part, Store};
use gpui::prelude::*;
use gpui::{AnyElement, AppContext, Context, Entity, Focusable, PathPromptOptions, div, px};

use super::Appearance;
use crate::ui;

/// The longest name a theme is saved under.
const MAX_NAME: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    slug: String,
    name: String,
    /// Installed with the system, so it can't be renamed or removed.
    system: bool,
}

#[derive(Default)]
pub(super) struct Saved {
    entries: Vec<Entry>,
    /// The name of the theme on screen.
    active: String,
}

pub(super) struct Themes {
    pub(super) saved: Saved,
    save_name: Entity<TextInput>,
    rename_name: Entity<TextInput>,
    renaming: Option<String>,
    /// The theme whose removal waits for a second click.
    deleting: Option<String>,
    error: Option<String>,
    busy: bool,
}

fn limit(name: &str) -> String {
    name.trim().chars().take(MAX_NAME).collect()
}

/// The user's themes of a mode, then the system's that they don't already have.
fn entries(stored: Vec<Bundle>, system: Vec<Bundle>, mode: Mode) -> Vec<Entry> {
    let installed: Vec<&str> = system.iter().map(|b| b.slug.as_str()).collect();
    let mut entries: Vec<Entry> = stored
        .iter()
        .filter(|bundle| bundle.mode == mode)
        .map(|bundle| Entry {
            slug: bundle.slug.clone(),
            name: bundle.name.clone(),
            system: installed.contains(&bundle.slug.as_str()),
        })
        .collect();
    for bundle in &system {
        let shadowed = stored
            .iter()
            .any(|own| own.slug == bundle.slug || (own.mode == mode && own.name == bundle.name));
        if bundle.mode == mode && !shadowed {
            entries.push(Entry {
                slug: bundle.slug.clone(),
                name: bundle.name.clone(),
                system: true,
            });
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.slug.cmp(&b.slug)));
    entries
}

fn load(store: &Store, mode: Mode) -> Result<Saved, String> {
    let stored = store.bundles().map_err(|e| e.to_string())?;
    let system = store.system_bundles().unwrap_or_else(|error| {
        tracing::warn!(?error, "failed to list system themes");
        Vec::new()
    });
    let active = store
        .live_config(Part::Theme, mode)
        .ok()
        .and_then(|config| config.get::<String>("name").ok())
        .unwrap_or_default();
    Ok(Saved {
        entries: entries(stored, system, mode),
        active,
    })
}

/// Brings themes saved in older layouts up to date, as upstream does.
fn migrate(store: &Store) {
    if let Err(error) = store.migrate_toolkit() {
        tracing::warn!(
            ?error,
            "failed to copy the toolkit settings into the themes"
        );
    }
    if let Err(error) = store.migrate_custom_themes() {
        tracing::warn!(?error, "failed to create copies of legacy themes");
    }
    if let Err(error) = store.normalize_names() {
        tracing::warn!(?error, "failed to make theme names unique");
    }
}

/// Imports a theme archive, or a theme file in the older `.ron` form.
fn import(store: &Store, path: &Path) -> Result<(), String> {
    let ron = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ron"));
    if ron {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let builder: ThemeBuilder = ron::de::from_str(&text).map_err(|e| e.to_string())?;
        let name = path
            .file_stem()
            .map(|name| limit(&name.to_string_lossy()))
            .unwrap_or_default();
        store.import_theme_builder(&builder, &name)
    } else {
        store.import_archive(path, None)
    }
    .map(|_| ())
    .map_err(|e| e.to_string())
}

impl Themes {
    pub(super) fn new(cx: &mut Context<Appearance>) -> Self {
        let save_as = fl!("theme-bundles-save-as-title");
        let save_name = cx.new(|cx| TextInput::new(save_as, cx));
        let rename = fl!("theme-bundles-rename-title");
        let rename_name = cx.new(|cx| TextInput::new(rename, cx));
        cx.subscribe(&save_name, |this, input, event, cx| {
            let name = limit(input.read(cx).text());
            if matches!(event, TextInputEvent::Submitted) && !name.is_empty() {
                input.update(cx, |input, cx| input.set_text("", cx));
                let mode = this.bundle_mode();
                this.run_on_store(
                    move |store| {
                        store
                            .save_live_as(mode, &name)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    },
                    cx,
                );
            }
        })
        .detach();
        cx.subscribe(&rename_name, |this, input, event, cx| {
            if matches!(event, TextInputEvent::Submitted) {
                let name = limit(input.read(cx).text());
                if let Some(slug) = this.themes.renaming.take()
                    && !name.is_empty()
                {
                    this.run_on_store(
                        move |store| {
                            store
                                .rename(&slug, &name)
                                .map(|_| ())
                                .map_err(|e| e.to_string())
                        },
                        cx,
                    );
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            saved: Saved::default(),
            save_name,
            rename_name,
            renaming: None,
            deleting: None,
            error: None,
            busy: false,
        }
    }
}

impl Appearance {
    fn bundle_mode(&self) -> Mode {
        Mode::from_is_dark(self.mode.is_dark)
    }

    pub(super) fn load_themes(&mut self, cx: &mut Context<Self>) {
        self.run_on_store(
            |store| {
                migrate(store);
                Ok(())
            },
            cx,
        );
    }

    /// Does something to the saved themes off the main thread, then rereads
    /// them and the theme on screen, which it may have changed.
    fn run_on_store(
        &mut self,
        work: impl FnOnce(&Store) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        // The store moves directories about, so only one thing at a time.
        if self.themes.busy {
            return;
        }
        self.themes.busy = true;
        self.themes.error = None;
        self.themes.deleting = None;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_spawn(async move {
                    let store = Store::new().map_err(|e| e.to_string())?;
                    work(&store)
                })
                .await;
            this.update(cx, |this, cx| {
                this.themes.busy = false;
                if let Err(error) = done {
                    tracing::warn!(error, "failed to change the saved themes");
                    this.themes.error = Some(error);
                }
                this.reread(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Lists the themes of the mode in use.
    pub(super) fn list_themes(&mut self) {
        let mode = self.bundle_mode();
        match Store::new()
            .map_err(|e| e.to_string())
            .and_then(|store| load(&store, mode))
        {
            Ok(saved) => self.themes.saved = saved,
            Err(error) => {
                tracing::warn!(error, "failed to list the saved themes");
                self.themes.saved = Saved::default();
            }
        }
    }

    fn import_theme(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(fl!("import").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.run_on_store(move |store| import(store, &path), cx);
            })
            .ok();
        })
        .detach();
    }

    fn export_theme(&mut self, cx: &mut Context<Self>) {
        let mode = self.bundle_mode();
        let name = format!("{}.zip", self.themes.saved.active.replace('/', "-"));
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let asked = cx.prompt_for_new_path(&home, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = asked.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.run_on_store(
                    move |store| {
                        store
                            .export_live_archive(mode, &path)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    },
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    fn theme_row(&self, index: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let slug = entry.slug.clone();
        if self.themes.renaming.as_deref() == Some(entry.slug.as_str()) {
            let cancel = Button::new(("theme-rename-cancel", index), fl!("cancel"))
                .kind(ButtonKind::Standard)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.themes.renaming = None;
                    cx.notify();
                }));
            return div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex_1().child(self.themes.rename_name.clone()))
                .child(cancel)
                .into_any_element();
        }
        let active = entry.name == self.themes.saved.active;
        let pick = {
            let slug = slug.clone();
            ui::radio(
                ("theme", index),
                entry.name.clone(),
                active,
                cx.listener(move |this, (): &(), _, cx| {
                    let slug = slug.clone();
                    this.run_on_store(
                        move |store| {
                            // A system theme is copied for the user first.
                            if store.bundle(&slug).is_err() {
                                store.adopt(&slug).map_err(|e| e.to_string())?;
                            }
                            store.activate(&slug).map(|_| ()).map_err(|e| e.to_string())
                        },
                        cx,
                    );
                }),
                cx,
            )
        };
        let mut buttons = div().flex().gap(px(8.0));
        if !entry.system {
            let rename = {
                let slug = slug.clone();
                let name = entry.name.clone();
                Button::new(("theme-rename", index), fl!("rename"))
                    .kind(ButtonKind::Standard)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.themes.renaming = Some(slug.clone());
                        this.themes.deleting = None;
                        let input = this.themes.rename_name.clone();
                        input.update(cx, |input, cx| input.set_text(&name, cx));
                        input.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))
            };
            let confirming = self.themes.deleting.as_deref() == Some(entry.slug.as_str());
            let label = if confirming {
                fl!("theme-bundles-confirm-delete")
            } else {
                fl!("theme-bundles-delete")
            };
            let delete = Button::new(("theme-delete", index), label)
                .kind(if confirming {
                    ButtonKind::Destructive
                } else {
                    ButtonKind::Standard
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.themes.deleting.as_deref() != Some(slug.as_str()) {
                        this.themes.deleting = Some(slug.clone());
                        cx.notify();
                        return;
                    }
                    let slug = slug.clone();
                    this.run_on_store(
                        move |store| store.delete(&slug).map_err(|e| e.to_string()),
                        cx,
                    );
                }));
            buttons = buttons.child(rename).child(delete);
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(pick)
            .child(buttons)
            .into_any_element()
    }

    pub(super) fn theme_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = self
            .themes
            .saved
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| self.theme_row(index, entry, cx))
            .collect();
        if rows.is_empty() {
            rows.push(ui::value(fl!("theme-bundles-empty")).into_any_element());
        }
        rows.push(self.themes.save_name.clone().into_any_element());
        let transfer = div()
            .flex()
            .gap(px(8.0))
            .child(
                Button::new("theme-import", fl!("import"))
                    .kind(ButtonKind::Standard)
                    .on_click(cx.listener(|this, _, _, cx| this.import_theme(cx))),
            )
            .child(
                Button::new("theme-export", fl!("export"))
                    .kind(ButtonKind::Standard)
                    .on_click(cx.listener(|this, _, _, cx| this.export_theme(cx))),
            );
        rows.push(transfer.into_any_element());
        if let Some(error) = &self.themes.error {
            rows.push(ui::value(error.clone()).into_any_element());
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(slug: &str, name: &str, mode: Mode) -> Bundle {
        Bundle {
            slug: slug.into(),
            name: name.into(),
            mode,
            package: None,
        }
    }

    #[test]
    fn a_saved_copy_hides_the_system_theme_and_other_modes_are_left_out() {
        let stored = vec![
            bundle("nord", "Nord", Mode::Dark),
            bundle("day", "Day", Mode::Light),
        ];
        let system = vec![
            bundle("nord", "Nord", Mode::Dark),
            bundle("cosmic-dark", "COSMIC Dark", Mode::Dark),
        ];
        let listed = entries(stored, system, Mode::Dark);
        let seen: Vec<(&str, bool)> = listed
            .iter()
            .map(|entry| (entry.name.as_str(), entry.system))
            .collect();
        assert_eq!(seen, [("COSMIC Dark", true), ("Nord", true)]);
    }

    #[test]
    fn names_are_trimmed_and_kept_short() {
        assert_eq!(limit("  Nord  "), "Nord");
        assert_eq!(limit(&"é".repeat(60)).chars().count(), MAX_NAME);
    }
}
