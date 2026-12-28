//! The applications started at login: the entries in `~/.config/autostart`.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use cosmic_gpui::{
    Button, ButtonKind, TextInput, TextInputEvent, body, card, heading, icon_button,
};
use freedesktop_desktop_entry::{DesktopEntry, Iter, default_paths, get_languages_from_env};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, Render, Subscription, Window, div, px,
};

use crate::ui;

/// Matches shown while adding; typing narrows the list.
const SHOWN: usize = 12;

#[derive(Clone)]
struct App {
    id: String,
    name: String,
    path: PathBuf,
}

fn app(entry: &DesktopEntry, locales: &[String]) -> App {
    App {
        id: entry.appid.to_string(),
        name: entry
            .name(locales)
            .map_or_else(|| entry.appid.to_string(), |name| name.to_string()),
        path: entry.path.clone(),
    }
}

fn by_name(apps: &mut [App]) {
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
}

fn autostart_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".config")))
        .map(|config| config.join("autostart"))
}

fn started(dir: &Path, locales: &[String]) -> Vec<App> {
    let mut apps: Vec<App> = Iter::new(std::iter::once(dir.to_path_buf()))
        .entries(Some(locales))
        .map(|entry| app(&entry, locales))
        .collect();
    by_name(&mut apps);
    apps
}

/// Everything installed that could be started in COSMIC.
fn installed(locales: &[String]) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for entry in Iter::new(default_paths()).entries(Some(locales)) {
        let id = entry.flatpak().unwrap_or_else(|| entry.appid.as_ref());
        let hidden = entry.exec().is_none()
            || entry.desktop_entry("X-CosmicApplet").is_some()
            || entry
                .only_show_in()
                .is_some_and(|in_| !in_.contains(&"COSMIC"))
            || entry
                .not_show_in()
                .is_some_and(|in_| in_.contains(&"COSMIC"));
        if !hidden && seen.insert(id.to_owned()) {
            apps.push(app(&entry, locales));
        }
    }
    by_name(&mut apps);
    apps
}

/// Links the application's own desktop file into `dir`, so that updates and
/// removal carry over. An entry that already works is left alone.
fn add(dir: &Path, app: &App) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let link = dir.join(format!("{}.desktop", app.id));
    match std::fs::symlink_metadata(&link) {
        Ok(metadata) => {
            if !metadata.file_type().is_symlink() || link.exists() {
                return Ok(());
            }
            std::fs::remove_file(&link)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::os::unix::fs::symlink(&app.path, link)
}

struct Loaded {
    started: Vec<App>,
    installed: Vec<App>,
}

pub struct StartupApps {
    directory: Option<PathBuf>,
    locales: Vec<String>,
    loaded: Option<Loaded>,
    adding: bool,
    removing: Option<App>,
    search: Entity<TextInput>,
    _search: Subscription,
}

impl StartupApps {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let directory = autostart_dir();
        let locales = get_languages_from_env();
        let loading = runtime.spawn_blocking({
            let directory = directory.clone();
            let locales = locales.clone();
            move || Loaded {
                started: directory
                    .map(|dir| started(&dir, &locales))
                    .unwrap_or_default(),
                installed: installed(&locales),
            }
        });
        cx.spawn(async move |this, cx| {
            let Ok(loaded) = loading.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.loaded = Some(loaded);
                cx.notify();
            });
        })
        .detach();
        let search = cx.new(|cx| TextInput::new(fl!("type-to-search"), cx));
        let searched = cx.subscribe(&search, |_, _, _: &TextInputEvent, cx| cx.notify());
        Self {
            directory,
            locales,
            loaded: None,
            adding: false,
            removing: None,
            search,
            _search: searched,
        }
    }

    fn reload(&mut self) {
        if let (Some(loaded), Some(dir)) = (&mut self.loaded, &self.directory) {
            loaded.started = started(dir, &self.locales);
        }
    }

    fn add(&mut self, chosen: &App, cx: &mut Context<Self>) {
        if let Some(dir) = &self.directory
            && let Err(error) = add(dir, chosen)
        {
            tracing::error!(%error, "failed to add a startup application");
        }
        self.adding = false;
        self.search.update(cx, |search, cx| search.clear(cx));
        self.reload();
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if let Some(app) = self.removing.take()
            && let Err(error) = std::fs::remove_file(&app.path)
        {
            tracing::error!(%error, "failed to remove a startup application");
        }
        self.reload();
        cx.notify();
    }

    fn confirm(&self, app: &App, cx: &mut Context<Self>) -> AnyElement {
        let cancel = Button::new("keep", fl!("cancel")).on_click(cx.listener(|this, _, _, cx| {
            this.removing = None;
            cx.notify();
        }));
        let remove = Button::new("remove", fl!("remove"))
            .kind(ButtonKind::Destructive)
            .on_click(cx.listener(|this, _, _, cx| this.remove(cx)));
        card(cx)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(heading(fl!(
                "startup-apps",
                "remove-dialog-title",
                name = app.name.as_str()
            )))
            .child(body(fl!("startup-apps", "remove-dialog-description")))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(cancel)
                    .child(remove),
            )
            .into_any_element()
    }

    fn matches(&self, loaded: &Loaded, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        loaded
            .installed
            .iter()
            .filter(|app| app.name.to_lowercase().contains(&query))
            .filter(|app| !loaded.started.iter().any(|other| other.id == app.id))
            .take(SHOWN)
            .enumerate()
            .map(|(index, app)| {
                let chosen = app.clone();
                let button = Button::new(("add-app", index), fl!("startup-apps", "add"))
                    .kind(ButtonKind::Text)
                    .on_click(cx.listener(move |this, _, _, cx| this.add(&chosen, cx)));
                ui::row(app.name.clone(), None, button)
            })
            .collect()
    }
}

impl Render for StartupApps {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().flex().flex_col().gap(px(16.0));
        let Some(loaded) = self.loaded.take() else {
            return page;
        };
        let mut rows = Vec::new();
        for (index, app) in loaded.started.iter().enumerate() {
            let chosen = app.clone();
            let button = icon_button(("delete", index), "edit-delete-symbolic", "✕", cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.removing = Some(chosen.clone());
                    cx.notify();
                }),
            );
            rows.push(ui::row(app.name.clone(), None, button));
        }
        if rows.is_empty() {
            rows.push(body(fl!("startup-apps", "none")).into_any_element());
        }
        let confirm = self.removing.clone().map(|app| self.confirm(&app, cx));
        let title = Some(fl!("startup-apps", "user"));
        let mut page = page.children(confirm).child(ui::section(title, rows, cx));

        if self.adding {
            let found = self.matches(&loaded, cx);
            let done =
                Button::new("done", fl!("cancel")).on_click(cx.listener(|this, _, _, cx| {
                    this.adding = false;
                    cx.notify();
                }));
            page = page
                .child(self.search.clone())
                .child(ui::section(
                    Some(fl!("startup-apps", "add-startup-app")),
                    found,
                    cx,
                ))
                .child(div().flex().justify_end().child(done));
        } else {
            let open = Button::new("open-add", fl!("startup-apps", "add")).on_click(cx.listener(
                |this, _, window, cx| {
                    this.adding = true;
                    this.search.focus_handle(cx).focus(window, cx);
                    cx.notify();
                },
            ));
            page = page.child(div().flex().justify_end().child(open));
        }
        self.loaded = Some(loaded);
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_links_once_and_replaces_only_a_broken_link() {
        let root = std::env::temp_dir().join(format!("startup-apps-{}", std::process::id()));
        let dir = root.join("autostart");
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("app.desktop");
        std::fs::write(&target, "[Desktop Entry]\nName=App\n").unwrap();
        let chosen = App {
            id: "app".into(),
            name: "App".into(),
            path: target.clone(),
        };

        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(root.join("gone"), dir.join("app.desktop")).unwrap();
        add(&dir, &chosen).unwrap();
        assert_eq!(std::fs::read_link(dir.join("app.desktop")).unwrap(), target);

        std::fs::remove_file(dir.join("app.desktop")).unwrap();
        std::fs::write(dir.join("app.desktop"), "mine").unwrap();
        add(&dir, &chosen).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("app.desktop")).unwrap(),
            "mine"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
