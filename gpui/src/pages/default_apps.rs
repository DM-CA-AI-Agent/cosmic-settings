//! Which application opens links, folders, mail, media and terminals.

use std::io::SeekFrom;

use cosmic_config::{ConfigGet, ConfigSet};
use cosmic_settings_config::shortcuts::SystemActions;
use cosmic_settings_config::shortcuts::action::System;
use freedesktop_desktop_entry::{DesktopEntry, default_paths, get_languages_from_env};
use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, Render, Window, div};
use mime::Mime;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;

use crate::ui::{self, Dropdown};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Web,
    Files,
    Mail,
    Music,
    Video,
    Photos,
    Calendar,
    Terminal,
    Text,
}

impl Category {
    const ALL: [Self; 9] = [
        Self::Web,
        Self::Files,
        Self::Mail,
        Self::Music,
        Self::Video,
        Self::Photos,
        Self::Calendar,
        Self::Terminal,
        Self::Text,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Files => "files",
            Self::Mail => "mail",
            Self::Music => "music",
            Self::Video => "video",
            Self::Photos => "photos",
            Self::Calendar => "calendar",
            Self::Terminal => "terminal",
            Self::Text => "text",
        }
    }

    fn label(self) -> String {
        match self {
            Self::Web => fl!("default-apps", "web-browser"),
            Self::Files => fl!("default-apps", "file-manager"),
            Self::Mail => fl!("default-apps", "mail-client"),
            Self::Music => fl!("default-apps", "music"),
            Self::Video => fl!("default-apps", "video"),
            Self::Photos => fl!("default-apps", "photos"),
            Self::Calendar => fl!("default-apps", "calendar"),
            Self::Terminal => fl!("default-apps", "terminal"),
            Self::Text => fl!("default-apps", "text-editor"),
        }
    }

    /// The types whose handlers are offered.
    fn offered(self) -> &'static [&'static str] {
        match self {
            Self::Web => &["x-scheme-handler/http"],
            Self::Files => &["inode/directory"],
            Self::Mail => &["x-scheme-handler/mailto"],
            Self::Music => &["audio/mpeg", "application/ogg", "audio/x-flac", "video/mp4"],
            Self::Video => &["video/mp4"],
            Self::Photos => &["image/png"],
            Self::Calendar => &["text/calendar"],
            Self::Terminal => &[
                "x-scheme-handler/terminal",
                "application/x-terminal-emulator",
            ],
            Self::Text => &["text/plain"],
        }
    }

    /// The types a choice is saved for. `known` is every type the system lists.
    fn assigned(self, known: &[String]) -> Vec<String> {
        let matching = |prefix: &str| {
            let found = known.iter().filter(|m| m.starts_with(prefix));
            found.cloned().collect::<Vec<_>>()
        };
        let fixed: &[&str] = match self {
            Self::Web => &[
                "text/html",
                "application/xhtml+xml",
                "x-scheme-handler/chrome",
                "x-scheme-handler/http",
                "x-scheme-handler/https",
            ],
            Self::Files => &["inode/directory"],
            Self::Mail => &["x-scheme-handler/mailto"],
            Self::Music => &[
                "application/ogg",
                "application/x-cue",
                "application/x-ogg",
                "audio/mpeg",
                "audio/mp3",
                "x-content/audio-cdda",
            ],
            Self::Video | Self::Photos => &[],
            Self::Calendar => &["text/calendar"],
            Self::Terminal => self.offered(),
            Self::Text => &["application/x-zerosize", "text/plain"],
        };
        let prefix = match self {
            Self::Music => Some("audio/"),
            Self::Video => Some("video/"),
            Self::Photos => Some("image/"),
            _ => None,
        };
        let mut types: Vec<String> = fixed.iter().map(ToString::to_string).collect();
        if let Some(prefix) = prefix {
            types.extend(matching(prefix));
        }
        types.sort();
        types.dedup();
        types
    }
}

#[derive(Default)]
struct Choices {
    ids: Vec<String>,
    names: Vec<String>,
    selected: Option<usize>,
}

struct Loaded {
    choices: Vec<Choices>,
    known: Vec<String>,
    /// The user's own list, and where to send it to be saved.
    user: Option<(mime_apps::List, watch::Sender<String>)>,
}

/// Saves each new version of the user's list, one write at a time.
async fn write_list(mut file: tokio::fs::File, mut versions: watch::Receiver<String>) {
    while versions.changed().await.is_ok() {
        let text = versions.borrow_and_update().clone();
        let written = async {
            file.seek(SeekFrom::Start(0)).await?;
            file.set_len(text.len() as u64).await?;
            file.write_all(text.as_bytes()).await?;
            file.flush().await
        }
        .await;
        if let Err(error) = written {
            tracing::error!(%error, "failed to save mimeapps.list");
            continue;
        }
        if let Err(error) = tokio::process::Command::new("update-desktop-database")
            .status()
            .await
        {
            tracing::debug!(%error, "update-desktop-database didn't run");
        }
    }
}

fn choices(
    category: Category,
    list: &mime_apps::List,
    assocs: &mime_apps::Associations,
) -> Choices {
    let offered: Vec<Mime> = category
        .offered()
        .iter()
        .filter_map(|m| m.parse().ok())
        .collect();
    let mut apps: Vec<(String, String)> = Vec::new();
    if category == Category::Terminal {
        for app in assocs
            .apps
            .iter()
            .filter(|app| app.is_terminal && app.icon.is_some())
        {
            apps.push((app.appid.to_string(), app.name.to_string()));
        }
    } else {
        for mime in &offered {
            for (id, app) in mime_apps::apps_for_mime(mime, assocs) {
                if app.icon.is_some() && !apps.iter().any(|(known, _)| *known == id.as_ref()) {
                    apps.push((id.to_string(), app.name.to_string()));
                }
            }
        }
    }
    apps.sort_by(|a, b| a.1.cmp(&b.1));

    let default = offered
        .iter()
        .flat_map(|mime| list.default_app_for(mime).into_iter().flatten())
        .find_map(|entry| {
            let id = entry.strip_suffix(".desktop").unwrap_or(entry.as_ref());
            apps.iter().position(|(known, _)| known == id)
        });
    let selected = default.or_else(|| {
        (category == Category::Terminal)
            .then(|| {
                apps.iter()
                    .position(|(id, _)| id == "com.system76.CosmicTerm")
            })
            .flatten()
    });
    let (ids, names) = apps.into_iter().unzip();
    Choices {
        ids,
        names,
        selected,
    }
}

async fn load() -> Loaded {
    let user = match mime_apps::load_user_mimeapps().await {
        Ok((list, file)) => {
            let (versions, receiver) = watch::channel(String::new());
            tokio::spawn(write_list(file, receiver));
            Some((list, versions))
        }
        Err(error) => {
            tracing::error!(%error, "failed to open the user's mimeapps.list");
            None
        }
    };
    let mut list = mime_apps::List::default();
    list.load_from_paths(&mime_apps::list_paths());
    let assocs = mime_apps::associations::load_from_disk(&list);
    Loaded {
        choices: Category::ALL
            .map(|category| choices(category, &list, &assocs))
            .into(),
        known: mime_apps::mime_info::mime_types()
            .iter()
            .map(|m| m.essence_str().to_string())
            .collect(),
        user,
    }
}

/// Points the terminal shortcut at the chosen application's command.
fn assign_terminal(id: &str) {
    let Ok(config) = cosmic_settings_config::shortcuts::context() else {
        return;
    };
    let entry = default_paths()
        .filter_map(|path| path.canonicalize().ok())
        .map(|path| path.join(format!("{id}.desktop")))
        .find(|path| path.is_file())
        .and_then(|path| DesktopEntry::from_path(path, Some(&get_languages_from_env())).ok());
    let Some(command) = entry.and_then(|entry| entry.exec().map(String::from)) else {
        return;
    };
    let mut actions = config
        .get_local::<SystemActions>("system_actions")
        .unwrap_or_default();
    actions.insert(System::Terminal, command);
    if let Err(error) = config.set("system_actions", actions) {
        tracing::error!(%error, "failed to set the terminal shortcut");
    }
}

pub struct DefaultApps {
    loaded: Option<Loaded>,
}

impl DefaultApps {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let loading = runtime.spawn(load());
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
        Self { loaded: None }
    }

    fn choose(&mut self, category: Category, index: usize, cx: &mut Context<Self>) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        let choices = &mut loaded.choices[category as usize];
        let Some(id) = choices.ids.get(index).cloned() else {
            return;
        };
        if choices.selected == Some(index) {
            return;
        }
        choices.selected = Some(index);
        if category == Category::Terminal {
            assign_terminal(&id);
        }
        if let Some((list, versions)) = &mut loaded.user {
            for mime in category.assigned(&loaded.known) {
                if let Ok(mime) = mime.parse() {
                    list.set_default_app(mime, format!("{id}.desktop"));
                }
            }
            let _ = versions.send(format!("{list}\n"));
        }
        cx.notify();
    }

    fn row(&self, category: Category, choices: &Choices, cx: &mut Context<Self>) -> AnyElement {
        if choices.names.is_empty() {
            let missing = ui::value(fl!("default-apps", "not-installed"));
            return ui::row(category.label(), None, missing);
        }
        let choose = cx.listener(move |this, index: &usize, _, cx| {
            this.choose(category, *index, cx);
        });
        let menu = Dropdown::new(
            category.id(),
            choices.names.clone(),
            choices.selected,
            choose,
        );
        ui::row(category.label(), None, menu)
    }
}

impl Render for DefaultApps {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().flex().flex_col();
        let Some(loaded) = self.loaded.take() else {
            return page;
        };
        let rows: Vec<_> = Category::ALL
            .into_iter()
            .zip(&loaded.choices)
            .map(|(category, choices)| self.row(category, choices, cx))
            .collect();
        self.loaded = Some(loaded);
        page.child(ui::section(None, rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_media_choice_covers_every_known_type_of_its_kind_once() {
        let known = ["audio/mpeg", "audio/flac", "video/webm", "image/png"].map(String::from);
        let music = Category::Music.assigned(&known);
        assert!(music.contains(&"audio/flac".to_string()));
        assert_eq!(music.iter().filter(|m| *m == "audio/mpeg").count(), 1);
        assert!(!music.contains(&"video/webm".to_string()));
        assert_eq!(Category::Photos.assigned(&known), ["image/png"]);
    }

    #[test]
    fn categories_index_their_own_choices() {
        for (index, category) in Category::ALL.into_iter().enumerate() {
            assert_eq!(category as usize, index);
        }
    }
}
