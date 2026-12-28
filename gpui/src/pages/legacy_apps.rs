//! X11 applications: which keys they may watch, whether they may type and
//! click for the user, and how they are scaled.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use cosmic_comp_config::{
    EavesdroppingKeyboardMode, XwaylandDescaling, XwaylandEavesdropping, XwaylandEiDecision,
};
use cosmic_gpui::{Button, ButtonKind, caption};
use futures::StreamExt;
use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, Render, Task, Window, div, px};

use crate::ui::{self, Dropdown};

const DECISIONS: [XwaylandEiDecision; 2] = [XwaylandEiDecision::Allow, XwaylandEiDecision::Deny];

#[zbus::proxy(
    interface = "com.system76.CosmicComp.Ei",
    default_service = "com.system76.CosmicComp",
    default_path = "/com/system76/CosmicComp/Ei"
)]
trait CompEi {
    #[zbus(property)]
    fn xwayland_session_apps(&self) -> zbus::Result<HashMap<String, bool>>;

    fn forget_xwayland_app(&self, name: &str) -> zbus::Result<()>;
}

/// The answers the compositor keeps until logout, `true` being allowed.
async fn watch_session(
    found: tokio::sync::mpsc::Sender<HashMap<String, bool>>,
) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    let proxy = CompEiProxy::new(&connection).await?;
    // The first item is the value as it is now.
    let mut changes = proxy.receive_xwayland_session_apps_changed().await;
    while let Some(change) = changes.next().await {
        if found.send(change.get().await?).await.is_err() {
            break;
        }
    }
    Ok(())
}

async fn forget(name: String) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    CompEiProxy::new(&connection)
        .await?
        .forget_xwayland_app(&name)
        .await
}

/// The displays X11 applications can be told are the main one, and which is.
fn primary_choices(outputs: impl Iterator<Item = (String, Option<bool>)>) -> (Vec<String>, usize) {
    let mut names: Vec<(String, bool)> = outputs
        .filter_map(|(name, primary)| primary.map(|primary| (name, primary)))
        .collect();
    names.sort();
    // Zero is "none", so the displays count from one.
    let selected = names
        .iter()
        .position(|(_, primary)| *primary)
        .map_or(0, |index| index + 1);
    (names.into_iter().map(|(name, _)| name).collect(), selected)
}

/// An answer given for this session only, as a decision to keep.
fn kept(allowed: bool) -> XwaylandEiDecision {
    if allowed {
        XwaylandEiDecision::Allow
    } else {
        XwaylandEiDecision::Deny
    }
}

pub struct LegacyApps {
    runtime: tokio::runtime::Handle,
    comp: Option<cosmic_config::Config>,
    descaling: XwaylandDescaling,
    eavesdropping: XwaylandEavesdropping,
    allow_all: bool,
    apps: BTreeMap<String, XwaylandEiDecision>,
    session: BTreeMap<String, bool>,
    displays: Vec<String>,
    primary: usize,
    _refresh: Task<()>,
    _session: Task<()>,
}

impl LegacyApps {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let comp = super::config("com.system76.CosmicComp");
        // The compositor adds applications as the user answers its prompts,
        // and displays come and go, so both are reread while the page is open.
        let randr = runtime.clone();
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                let listed = randr.spawn(cosmic_randr_shell::list()).await;
                let updated = this.update(cx, |this, cx| {
                    match listed {
                        Ok(Ok(list)) => {
                            let outputs = list
                                .outputs
                                .values()
                                .map(|o| (o.name.clone(), o.xwayland_primary));
                            (this.displays, this.primary) = primary_choices(outputs);
                        }
                        Ok(Err(error)) => tracing::debug!(%error, "failed to list displays"),
                        Err(error) => tracing::error!(%error, "failed to list displays"),
                    }
                    this.reload();
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        });
        let (found, mut answers) = tokio::sync::mpsc::channel(1);
        let watcher = runtime.spawn(async move {
            if let Err(error) = watch_session(found).await {
                tracing::warn!(%error, "failed to watch this session's answers");
            }
        });
        let session = cx.spawn(async move |this, cx| {
            while let Some(apps) = answers.recv().await {
                let updated = this.update(cx, |this, cx| {
                    this.session = apps.into_iter().collect();
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
            watcher.abort();
        });
        let mut page = Self {
            runtime,
            comp,
            descaling: XwaylandDescaling::Disabled,
            eavesdropping: XwaylandEavesdropping::default(),
            allow_all: false,
            apps: BTreeMap::new(),
            session: BTreeMap::new(),
            displays: Vec::new(),
            primary: 0,
            _refresh: refresh,
            _session: session,
        };
        page.reload();
        page
    }

    fn reload(&mut self) {
        let comp = self.comp.as_ref();
        self.descaling = super::read(comp, "descale_xwayland", XwaylandDescaling::Disabled);
        self.eavesdropping = super::read(comp, "xwayland_eavesdropping", Default::default());
        self.allow_all = super::read(comp, "xwayland_ei_no_prompt", false);
        let apps: HashMap<String, XwaylandEiDecision> =
            super::read(comp, "xwayland_ei_apps", HashMap::new());
        self.apps = apps.into_iter().collect();
    }

    /// Changes the stored permissions, on top of what the compositor has now.
    fn change_apps(
        &mut self,
        change: impl FnOnce(&mut BTreeMap<String, XwaylandEiDecision>),
        cx: &mut Context<Self>,
    ) {
        self.reload();
        change(&mut self.apps);
        let apps: HashMap<_, _> = self.apps.clone().into_iter().collect();
        super::write(self.comp.as_ref(), "xwayland_ei_apps", apps);
        cx.notify();
    }

    fn set_primary(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut command = tokio::process::Command::new("cosmic-randr");
        command.arg("xwayland");
        match index.checked_sub(1) {
            None => command.arg("--no-primary"),
            Some(display) => match self.displays.get(display) {
                Some(name) => command.arg("--primary").arg(name),
                None => return,
            },
        };
        self.primary = index;
        self.runtime.spawn(async move {
            if let Err(error) = command.status().await {
                tracing::error!(%error, "failed to run cosmic-randr");
            }
        });
        cx.notify();
    }

    fn shortcut_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = [
            (
                EavesdroppingKeyboardMode::None,
                fl!("legacy-app-global-shortcuts", "none"),
            ),
            (
                EavesdroppingKeyboardMode::Modifiers,
                fl!("legacy-app-global-shortcuts", "modifiers"),
            ),
            (
                EavesdroppingKeyboardMode::Combinations,
                fl!("legacy-app-global-shortcuts", "combination"),
            ),
            (
                EavesdroppingKeyboardMode::All,
                fl!("legacy-app-global-shortcuts", "all"),
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (mode, label))| {
            ui::radio(
                ("eavesdropping", index),
                label,
                self.eavesdropping.keyboard == mode,
                cx.listener(move |this, (): &(), _, cx| {
                    this.eavesdropping.keyboard = mode;
                    let value = this.eavesdropping;
                    super::write(this.comp.as_ref(), "xwayland_eavesdropping", value);
                    cx.notify();
                }),
                cx,
            )
        })
        .collect();
        rows.push(ui::toggle(
            "eavesdrop-mouse",
            fl!("legacy-app-global-shortcuts", "mouse"),
            None,
            self.eavesdropping.pointer,
            cx.listener(|this, on: &bool, _, cx| {
                this.eavesdropping.pointer = *on;
                let value = this.eavesdropping;
                super::write(this.comp.as_ref(), "xwayland_eavesdropping", value);
                cx.notify();
            }),
            cx,
        ));
        rows
    }

    fn permission_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![ui::toggle(
            "allow-all",
            fl!("legacy-app-input-emulation", "allow-all"),
            Some(fl!("legacy-app-input-emulation", "allow-all-desc")),
            self.allow_all,
            cx.listener(|this, on: &bool, _, cx| {
                this.allow_all = *on;
                super::write(this.comp.as_ref(), "xwayland_ei_no_prompt", *on);
                cx.notify();
            }),
            cx,
        )];
        if self.apps.is_empty() {
            rows.push(ui::value(fl!("legacy-app-input-emulation", "empty")).into_any_element());
        }
        for (index, (name, decision)) in self.apps.iter().enumerate() {
            let chosen = DECISIONS.iter().position(|d| d == decision);
            let app = name.clone();
            let choice = Dropdown::new(
                format!("ei-decision-{index}"),
                vec![
                    fl!("legacy-app-input-emulation", "allow"),
                    fl!("legacy-app-input-emulation", "deny"),
                ],
                chosen,
                cx.listener(move |this, picked: &usize, _, cx| {
                    if let Some(decision) = DECISIONS.get(*picked) {
                        let app = app.clone();
                        this.change_apps(
                            |apps| {
                                apps.insert(app, *decision);
                            },
                            cx,
                        );
                    }
                }),
            );
            let app = name.clone();
            let remove = Button::new(
                ("ei-remove", index),
                fl!("legacy-app-input-emulation", "remove"),
            )
            .kind(ButtonKind::Standard)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change_apps(
                    |apps| {
                        apps.remove(&app);
                    },
                    cx,
                );
            }));
            let controls = div().flex().gap(px(8.0)).child(choice).child(remove);
            rows.push(ui::row(name.clone(), None, controls));
        }
        rows
    }

    fn session_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.session
            .iter()
            .enumerate()
            .map(|(index, (name, &allowed))| {
                let answer = if allowed {
                    fl!("legacy-app-input-emulation", "allow")
                } else {
                    fl!("legacy-app-input-emulation", "deny")
                };
                let app = name.clone();
                let remember = Button::new(
                    ("ei-remember", index),
                    fl!("legacy-app-input-emulation", "remember"),
                )
                .kind(ButtonKind::Standard)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let app = app.clone();
                    this.change_apps(
                        |apps| {
                            apps.insert(app, kept(allowed));
                        },
                        cx,
                    );
                }));
                let app = name.clone();
                let remove = Button::new(
                    ("ei-forget", index),
                    fl!("legacy-app-input-emulation", "remove"),
                )
                .kind(ButtonKind::Standard)
                .on_click(cx.listener(move |this, _, _, _| {
                    let app = app.clone();
                    this.runtime.spawn(async move {
                        if let Err(error) = forget(app).await {
                            tracing::error!(%error, "failed to forget this session's answer");
                        }
                    });
                }));
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(ui::value(answer))
                    .child(remember)
                    .child(remove);
                ui::row(name.clone(), None, controls)
            })
            .collect()
    }

    fn scaling_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = [
            (
                XwaylandDescaling::Fractional,
                fl!("legacy-app-scaling", "scaled-gaming"),
                fl!("legacy-app-scaling", "gaming-description"),
            ),
            (
                XwaylandDescaling::Enabled,
                fl!("legacy-app-scaling", "scaled-applications"),
                fl!("legacy-app-scaling", "applications-description"),
            ),
            (
                XwaylandDescaling::Disabled,
                fl!("legacy-app-scaling", "scaled-compatibility"),
                fl!("legacy-app-scaling", "compatibility-description"),
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (mode, label, description))| {
            let choice = ui::radio(
                ("descaling", index),
                label,
                self.descaling == mode,
                cx.listener(move |this, (): &(), _, cx| {
                    this.descaling = mode;
                    super::write(this.comp.as_ref(), "descale_xwayland", mode);
                    cx.notify();
                }),
                cx,
            );
            div()
                .flex()
                .flex_col()
                .child(choice)
                .child(caption(description).pl(px(28.0)).opacity(0.7))
                .into_any_element()
        })
        .collect();
        let displays = std::iter::once(fl!("legacy-app-scaling", "no-display"))
            .chain(self.displays.iter().cloned())
            .collect();
        let dropdown = Dropdown::new(
            "primary-display",
            displays,
            Some(self.primary),
            cx.listener(|this, index: &usize, _, cx| this.set_primary(*index, cx)),
        );
        rows.push(ui::row(
            fl!("legacy-app-scaling", "preferred-display"),
            None,
            dropdown,
        ));
        rows
    }
}

/// A titled group with an explanation above its card.
fn explained(title: String, description: String, card: AnyElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(cosmic_gpui::heading(title))
        .child(caption(description).opacity(0.7))
        .child(card)
}

impl Render for LegacyApps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shortcuts = ui::section(None, self.shortcut_rows(cx), cx);
        let permissions = ui::section(None, self.permission_rows(cx), cx);
        let session = self.session_rows(cx);
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(explained(
                fl!("legacy-app-global-shortcuts"),
                fl!("legacy-app-global-shortcuts", "desc"),
                shortcuts,
            ))
            .child(explained(
                fl!("legacy-app-input-emulation"),
                fl!("legacy-app-input-emulation", "desc"),
                permissions,
            ));
        if !session.is_empty() {
            page = page.child(explained(
                fl!("legacy-app-input-emulation", "session"),
                fl!("legacy-app-input-emulation", "session-desc"),
                ui::section(None, session, cx),
            ));
        }
        page.child(ui::section(
            Some(fl!("legacy-app-scaling")),
            self.scaling_rows(cx),
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_x11_capable_displays_are_offered_as_primary() {
        let outputs = [
            ("HDMI-1".to_string(), Some(true)),
            ("DP-1".to_string(), Some(false)),
            ("off".to_string(), None),
        ];
        let (names, selected) = primary_choices(outputs.into_iter());
        assert_eq!(names, ["DP-1", "HDMI-1"]);
        assert_eq!(selected, 2);
        assert_eq!(primary_choices(std::iter::empty()).1, 0);
    }

    #[test]
    fn a_session_answer_is_kept_as_it_was_given() {
        assert_eq!(kept(true), XwaylandEiDecision::Allow);
        assert_eq!(kept(false), XwaylandEiDecision::Deny);
    }
}
