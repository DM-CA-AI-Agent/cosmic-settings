//! The panel and the dock, and the applets on them.

use cosmic_config::CosmicConfigEntry;
use cosmic_gpui::{Button, ButtonKind, CosmicTheme, rgba};
use cosmic_panel_config::{
    AutoHide, CosmicPanelBackground, CosmicPanelConfig, CosmicPanelContainerConfig,
    CosmicPanelOuput, PanelAnchor, PanelSize,
};
use cosmic_theme::Density;
use freedesktop_desktop_entry::DesktopEntry;
use gpui::prelude::*;
use gpui::{AnyElement, AppContext, Context, IntoElement, Render, SharedString, Window, div, px};

use crate::ui::{self, Dropdown};

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Which {
    Panel,
    Dock,
}

impl Which {
    fn name(self) -> &'static str {
        match self {
            Self::Panel => "Panel",
            Self::Dock => "Dock",
        }
    }
}

const SIZES: [PanelSize; 5] = [
    PanelSize::XS,
    PanelSize::S,
    PanelSize::M,
    PanelSize::L,
    PanelSize::XL,
];
const ANCHORS: [PanelAnchor; 4] = [
    PanelAnchor::Left,
    PanelAnchor::Right,
    PanelAnchor::Top,
    PanelAnchor::Bottom,
];

/// The applets at the start, center and end of a panel.
type Segments = [Vec<String>; 3];

fn segments(config: &CosmicPanelConfig) -> Segments {
    let (start, end) = config.plugins_wings.clone().unwrap_or_default();
    [
        start,
        config.plugins_center.clone().unwrap_or_default(),
        end,
    ]
}

/// Puts the applet `id` at `index` of `segment`, taking the place of the one
/// there. An index past the end appends.
fn dropped(mut segments: Segments, id: &str, segment: usize, index: usize) -> Segments {
    let from = segments.iter().enumerate().find_map(|(segment, applets)| {
        let index = applets.iter().position(|applet| applet == id)?;
        Some((segment, index))
    });
    if let Some((from, at)) = from {
        let applet = segments[from].remove(at);
        let index = index.min(segments[segment].len());
        segments[segment].insert(index, applet);
    }
    segments
}

/// An applet being dragged, and what it looks like on the way.
#[derive(Clone)]
struct DraggedApplet {
    id: String,
    name: SharedString,
}

impl Render for DraggedApplet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = CosmicTheme::get(cx);
        div()
            .px(px(12.0))
            .py(px(4.0))
            .rounded(px(8.0))
            .bg(rgba(theme.background(false).component.hover))
            .text_color(rgba(theme.background(false).on))
            .child(self.name.clone())
    }
}

/// Where an applet can be taken from where it is.
#[derive(Clone, Copy)]
enum Move {
    Up,
    Down,
    PreviousSegment,
    NextSegment,
    Remove,
}

fn moved(mut segments: Segments, segment: usize, index: usize, to: Move) -> Segments {
    if index >= segments[segment].len() {
        return segments;
    }
    match to {
        Move::Up if index > 0 => segments[segment].swap(index, index - 1),
        Move::Down if index + 1 < segments[segment].len() => {
            segments[segment].swap(index, index + 1)
        }
        Move::PreviousSegment if segment > 0 => {
            let applet = segments[segment].remove(index);
            segments[segment - 1].push(applet);
        }
        Move::NextSegment if segment + 1 < segments.len() => {
            let applet = segments[segment].remove(index);
            segments[segment + 1].insert(0, applet);
        }
        Move::Remove => {
            segments[segment].remove(index);
        }
        _ => {}
    }
    segments
}

struct Applet {
    id: String,
    name: String,
    description: String,
}

/// The installed applets, by name.
fn installed() -> Vec<Applet> {
    let languages = freedesktop_desktop_entry::get_languages_from_env();
    let mut applets: Vec<_> =
        freedesktop_desktop_entry::Iter::new(freedesktop_desktop_entry::default_paths())
            .filter_map(|path| {
                let entry = DesktopEntry::from_path(path, Some(&languages)).ok()?;
                entry.desktop_entry("X-CosmicApplet")?;
                Some(Applet {
                    id: entry.id().to_string(),
                    name: entry.name(&languages).unwrap_or_default().into_owned(),
                    description: entry.comment(&languages).unwrap_or_default().into_owned(),
                })
            })
            .collect();
    // The first directory to have an id wins, as desktop entries do.
    let mut seen = std::collections::HashSet::new();
    applets.retain(|applet| seen.insert(applet.id.clone()));
    applets.sort_by_key(|applet| applet.name.to_lowercase());
    applets
}

/// The stored settings of `name`, if there are any.
fn load(config: &cosmic_config::Config, name: &str) -> Option<CosmicPanelConfig> {
    let entry = match CosmicPanelConfig::get_entry(config) {
        Ok(entry) => entry,
        Err((errors, partial)) => {
            for error in errors.into_iter().filter(cosmic_config::Error::is_err) {
                tracing::error!(%error, name, "failed to read a panel setting");
            }
            partial
        }
    };
    // Without any stored settings the defaults come back, under another name.
    (entry.name == name).then_some(entry)
}

/// What the system ships for `name`, spaced for the current interface density.
fn system_default(name: &str) -> Option<CosmicPanelConfig> {
    let config = cosmic_config::Config::system(
        &format!("{}.{name}", cosmic_panel_config::NAME),
        CosmicPanelConfig::VERSION,
    )
    .ok()?;
    let mut default = load(&config, name)?;
    let toolkit = super::config("com.system76.CosmicTk");
    default.spacing = match super::read(toolkit.as_ref(), "interface_density", Density::Standard) {
        Density::Spacious => 4,
        Density::Compact | Density::Standard => 0,
    };
    Some(default)
}

pub struct Panel {
    which: Which,
    config: Option<cosmic_config::Config>,
    panel: Option<CosmicPanelConfig>,
    enabled: bool,
    applets: Vec<Applet>,
    outputs: Vec<String>,
    adding: bool,
    _outputs: gpui::Task<()>,
}

impl Panel {
    pub fn new(which: Which, runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let config = CosmicPanelConfig::cosmic_config(which.name())
            .inspect_err(|error| tracing::error!(%error, "failed to open the panel settings"))
            .ok();
        let listed = runtime.spawn(async { cosmic_randr_shell::list().await.ok() });
        let outputs = cx.spawn(async move |this, cx| {
            let Ok(Some(list)) = listed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.outputs = list
                    .outputs
                    .values()
                    .map(|output| output.name.clone())
                    .collect();
                this.outputs.sort();
                cx.notify();
            });
        });
        let mut this = Self {
            which,
            config,
            panel: None,
            enabled: false,
            applets: installed(),
            outputs: Vec::new(),
            adding: false,
            _outputs: outputs,
        };
        this.reload();
        this
    }

    fn reload(&mut self) {
        let name = self.which.name();
        self.panel = self.config.as_ref().and_then(|config| load(config, name));
        self.enabled = CosmicPanelContainerConfig::cosmic_config()
            .ok()
            .and_then(|config| {
                use cosmic_config::ConfigGet;
                config.get::<Vec<String>>("entries").ok()
            })
            .is_some_and(|entries| entries.iter().any(|entry| entry == name));
    }

    /// Changes the stored settings, starting from what is stored now.
    fn change(
        &mut self,
        change: impl FnOnce(
            &mut CosmicPanelConfig,
            &cosmic_config::Config,
        ) -> Result<(), cosmic_config::Error>,
        cx: &mut Context<Self>,
    ) {
        self.reload();
        if let (Some(panel), Some(config)) = (self.panel.as_mut(), self.config.as_ref())
            && let Err(error) = change(panel, config)
        {
            tracing::error!(%error, "failed to save a panel setting");
        }
        cx.notify();
    }

    fn set_segments(&mut self, segments: Segments, cx: &mut Context<Self>) {
        let [start, center, end] = segments;
        self.change(
            |panel, config| {
                panel.set_plugins_wings(config, Some((start, end)))?;
                panel.set_plugins_center(config, Some(center))?;
                Ok(())
            },
            cx,
        );
    }

    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        use cosmic_config::{ConfigGet, ConfigSet};
        let name = self.which.name().to_string();
        let result = CosmicPanelContainerConfig::cosmic_config().and_then(|config| {
            let mut entries = config
                .get::<Vec<String>>("entries")
                .unwrap_or_else(|_| vec!["Panel".into(), "Dock".into()]);
            entries.retain(|entry| *entry != name);
            if enabled {
                entries.push(name.clone());
            }
            config.set("entries", entries)
        });
        if let Err(error) = result {
            tracing::error!(%error, "failed to turn the panel on or off");
        }
        self.reload();
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        if let (Some(default), Some(config)) =
            (system_default(self.which.name()), self.config.as_ref())
            && let Err(error) = default.write_entry(config)
        {
            tracing::error!(%error, "failed to reset the panel");
        }
        self.reload();
        cx.notify();
    }

    /// Puts both panels back as the system ships them.
    fn full_reset(&mut self, cx: &mut Context<Self>) {
        let result =
            cosmic_config::Config::system(cosmic_panel_config::NAME, CosmicPanelConfig::VERSION)
                .and_then(|system| {
                    match CosmicPanelContainerConfig::load_from_config(&system, true) {
                        Ok(container) => container,
                        Err((errors, partial)) => {
                            for error in errors.into_iter().filter(cosmic_config::Error::is_err) {
                                tracing::error!(%error, "failed to read the system panels");
                            }
                            partial
                        }
                    }
                    .write_entries()
                });
        if let Err(error) = result {
            tracing::error!(%error, "failed to reset the panels");
        }
        self.reload();
        cx.notify();
    }

    fn behavior(&self, panel: &CosmicPanelConfig, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let autohide = ui::toggle(
            "autohide",
            match self.which {
                Which::Panel => fl!("panel-behavior-and-position", "autohide"),
                Which::Dock => fl!("panel-behavior-and-position", "dock-autohide"),
            },
            None,
            panel.autohide_enabled(),
            cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(
                    |panel, config| {
                        panel.set_exclusive_zone(config, !on)?;
                        panel.set_autohide(
                            config,
                            if on {
                                AutoHide::OnOverlap
                            } else {
                                AutoHide::Never
                            },
                        )?;
                        Ok(())
                    },
                    cx,
                );
            }),
            cx,
        );
        let position = Dropdown::new(
            "position",
            vec![
                fl!("panel-left"),
                fl!("panel-right"),
                fl!("panel-top"),
                fl!("panel-bottom"),
            ],
            ANCHORS.iter().position(|anchor| *anchor == panel.anchor),
            cx.listener(|this, index: &usize, _, cx| {
                let anchor = ANCHORS[*index];
                this.change(
                    |panel, config| panel.set_anchor(config, anchor).map(drop),
                    cx,
                );
            }),
        );
        // A named display that isn't connected stays listed, so it can be seen.
        let mut outputs = self.outputs.clone();
        if let CosmicPanelOuput::Name(name) = &panel.output
            && !outputs.contains(name)
        {
            outputs.push(name.clone());
        }
        let selected = match &panel.output {
            CosmicPanelOuput::All => Some(0),
            CosmicPanelOuput::Active => None,
            CosmicPanelOuput::Name(name) => outputs.iter().position(|o| o == name).map(|i| i + 1),
        };
        let labels = std::iter::once(fl!("all-displays"))
            .chain(outputs.iter().cloned())
            .collect();
        let display = Dropdown::new(
            "display",
            labels,
            selected,
            cx.listener(move |this, index: &usize, _, cx| {
                let output = match index.checked_sub(1) {
                    None => CosmicPanelOuput::All,
                    Some(index) => CosmicPanelOuput::Name(outputs[index].clone()),
                };
                this.change(
                    |panel, config| panel.set_output(config, output).map(drop),
                    cx,
                );
            }),
        );
        vec![
            autohide,
            ui::row(
                fl!("panel-behavior-and-position", "position"),
                None,
                position,
            ),
            ui::row(fl!("panel-behavior-and-position", "display"), None, display),
        ]
    }

    fn style(&self, panel: &CosmicPanelConfig, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let gap = ui::toggle(
            "gap",
            match self.which {
                Which::Panel => fl!("panel-style", "anchor-gap"),
                Which::Dock => fl!("panel-style", "dock-anchor-gap"),
            },
            None,
            panel.anchor_gap,
            cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(
                    |panel, config| {
                        panel.set_anchor_gap(config, on)?;
                        panel.set_margin(config, if on { 4 } else { 0 })?;
                        Ok(())
                    },
                    cx,
                );
            }),
            cx,
        );
        let extend = ui::toggle(
            "extend",
            match self.which {
                Which::Panel => fl!("panel-style", "extend"),
                Which::Dock => fl!("panel-style", "dock-extend"),
            },
            None,
            panel.expand_to_edges,
            cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(
                    |panel, config| panel.set_expand_to_edges(config, on).map(drop),
                    cx,
                );
            }),
            cx,
        );
        let background = Dropdown::new(
            "background",
            vec![
                fl!("panel-appearance", "match"),
                fl!("panel-appearance", "light"),
                fl!("panel-appearance", "dark"),
            ],
            match panel.background {
                CosmicPanelBackground::ThemeDefault => Some(0),
                CosmicPanelBackground::Light => Some(1),
                CosmicPanelBackground::Dark => Some(2),
                CosmicPanelBackground::Color(_) => None,
            },
            cx.listener(|this, index: &usize, _, cx| {
                let background = match index {
                    1 => CosmicPanelBackground::Light,
                    2 => CosmicPanelBackground::Dark,
                    _ => CosmicPanelBackground::ThemeDefault,
                };
                this.change(
                    |panel, config| panel.set_background(config, background).map(drop),
                    cx,
                );
            }),
        );
        let index = SIZES.iter().position(|size| *size == panel.size);
        let size = ui::slider(
            "size",
            fl!("panel-style", "size"),
            index.unwrap_or(2) as f32 / 4.0,
            index.map_or_else(String::new, |i| ["XS", "S", "M", "L", "XL"][i].into()),
            cx.listener(|this, value: &f32, _, cx| {
                let size = SIZES[(value * 4.0).round() as usize].clone();
                if this.panel.as_ref().is_some_and(|panel| panel.size == size) {
                    return;
                }
                this.change(
                    |panel, config| {
                        panel.set_size(config, size)?;
                        panel.set_size_center(config, None)?;
                        panel.set_size_wings(config, None)?;
                        Ok(())
                    },
                    cx,
                );
            }),
        );
        let opacity = ui::slider(
            "opacity",
            fl!("panel-style", "background-opacity"),
            panel.opacity,
            ((panel.opacity * 100.0).round() as u32).to_string(),
            cx.listener(|this, value: &f32, _, cx| {
                let opacity = (value * 100.0).round() / 100.0;
                if this
                    .panel
                    .as_ref()
                    .is_some_and(|panel| panel.opacity == opacity)
                {
                    return;
                }
                this.change(
                    |panel, config| panel.set_opacity(config, opacity).map(drop),
                    cx,
                );
            }),
        );
        vec![
            gap,
            extend,
            ui::row(fl!("panel-style", "appearance"), None, background),
            size,
            opacity,
        ]
    }

    fn drop_applet(&mut self, id: &str, segment: usize, index: usize, cx: &mut Context<Self>) {
        // Read again rather than kept from the frame the drag started in.
        let name = self.which.name();
        let Some(panel) = self.config.as_ref().and_then(|config| load(config, name)) else {
            return;
        };
        let now = segments(&panel);
        let next = dropped(now.clone(), id, segment, index);
        if next != now {
            self.set_segments(next, cx);
        }
    }

    fn applet_name(&self, id: &str) -> String {
        self.applets
            .iter()
            .find(|applet| applet.id == id)
            .map_or_else(|| id.to_string(), |applet| applet.name.clone())
    }

    fn applet_sections(
        &self,
        panel: &CosmicPanelConfig,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let all = segments(panel);
        let titles = [
            fl!("start-segment"),
            fl!("center-segment"),
            fl!("end-segment"),
        ];
        let lit = rgba(CosmicTheme::get(cx).background(false).component.hover);
        titles
            .into_iter()
            .enumerate()
            .map(|(segment, title)| {
                let count = all[segment].len();
                let mut rows: Vec<AnyElement> = all[segment]
                    .iter()
                    .enumerate()
                    .map(|(index, id)| {
                        let button = |label: String, to: Move, number: usize| {
                            let all = all.clone();
                            Button::new(("applet", segment * 10_000 + index * 10 + number), label)
                                .kind(ButtonKind::Text)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_segments(moved(all.clone(), segment, index, to), cx);
                                }))
                        };
                        let controls = div()
                            .flex()
                            .gap(px(4.0))
                            .when(index > 0, |c| c.child(button("↑".into(), Move::Up, 0)))
                            .when(index + 1 < count, |c| {
                                c.child(button("↓".into(), Move::Down, 1))
                            })
                            .when(segment > 0, |c| {
                                c.child(button("←".into(), Move::PreviousSegment, 2))
                            })
                            .when(segment < 2, |c| {
                                c.child(button("→".into(), Move::NextSegment, 3))
                            })
                            .child(button(fl!("remove"), Move::Remove, 4));
                        let name = self.applet_name(id);
                        let dragged = DraggedApplet {
                            id: id.clone(),
                            name: name.clone().into(),
                        };
                        div()
                            .id(("applet-row", segment * 10_000 + index))
                            .cursor_grab()
                            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                            .drag_over::<DraggedApplet>(move |style, _, _, _| style.bg(lit))
                            .on_drop(cx.listener(move |this, dragged: &DraggedApplet, _, cx| {
                                this.drop_applet(&dragged.id, segment, index, cx);
                            }))
                            .child(ui::row(name, None, controls))
                            .into_any_element()
                    })
                    .collect();
                if rows.is_empty() {
                    rows.push(ui::value("—").into_any_element());
                }
                // Dropped beside the rows, an applet goes to the end.
                div()
                    .id(("segment", segment))
                    .on_drop(cx.listener(move |this, dragged: &DraggedApplet, _, cx| {
                        this.drop_applet(&dragged.id, segment, usize::MAX, cx);
                    }))
                    .child(ui::section(Some(title), rows, cx))
                    .into_any_element()
            })
            .collect()
    }

    /// The installed applets that aren't on this panel yet.
    fn picker(&self, panel: &CosmicPanelConfig, cx: &mut Context<Self>) -> AnyElement {
        let all = segments(panel);
        let mut rows: Vec<AnyElement> = self
            .applets
            .iter()
            .enumerate()
            .filter(|(_, applet)| !all.iter().any(|segment| segment.contains(&applet.id)))
            .map(|(index, applet)| {
                let id = applet.id.clone();
                let all = all.clone();
                let add = Button::new(("add-applet", index), fl!("add"))
                    .kind(ButtonKind::Text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut with = all.clone();
                        with[0].push(id.clone());
                        this.set_segments(with, cx);
                    }));
                let description =
                    (!applet.description.is_empty()).then(|| applet.description.clone());
                ui::row(applet.name.clone(), description, add)
            })
            .collect();
        if rows.is_empty() {
            rows.push(ui::value(fl!("no-applets-found")).into_any_element());
        }
        ui::section(Some(fl!("add-applet")), rows, cx)
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(24.0));
        if self.which == Which::Dock {
            let enable = ui::toggle(
                "enable",
                fl!("dock"),
                None,
                self.enabled,
                cx.listener(|this, on: &bool, _, cx| this.set_enabled(*on, cx)),
                cx,
            );
            page = page.child(ui::section(None, [enable], cx));
        }
        let Some(panel) = self.panel.clone() else {
            let reset = Button::new("full-reset", fl!("reset-to-default"))
                .kind(ButtonKind::Standard)
                .on_click(cx.listener(|this, _, _, cx| this.full_reset(cx)));
            return page
                .child(cosmic_gpui::body(fl!("panel-missing", "desc")))
                .child(div().flex().child(reset));
        };
        let behavior = self.behavior(&panel, cx);
        let style = self.style(&panel, cx);
        let add = Button::new("add", fl!("add-applet"))
            .kind(ButtonKind::Standard)
            .selected(self.adding)
            .on_click(cx.listener(|this, _, _, cx| {
                this.adding = !this.adding;
                cx.notify();
            }));
        page = page
            .child(ui::section(
                Some(fl!("panel-behavior-and-position")),
                behavior,
                cx,
            ))
            .child(ui::section(Some(fl!("panel-style")), style, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(cosmic_gpui::title4(fl!("applets")))
                    .child(add),
            );
        if self.adding {
            page = page.child(self.picker(&panel, cx));
        }
        let differs = system_default(self.which.name()).is_some_and(|default| default != panel);
        page.children(self.applet_sections(&panel, cx))
            .when(differs, |page| {
                page.child(
                    div().flex().justify_end().child(
                        Button::new("reset", fl!("reset-to-default"))
                            .kind(ButtonKind::Standard)
                            .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segments() -> Segments {
        [vec!["a".into(), "b".into()], vec!["c".into()], Vec::new()]
    }

    #[test]
    fn applets_move_within_and_between_segments() {
        let ids = |s: Segments| s.map(|segment| segment.join(""));
        assert_eq!(ids(moved(segments(), 0, 0, Move::Down)), ["ba", "c", ""]);
        assert_eq!(
            ids(moved(segments(), 0, 1, Move::NextSegment)),
            ["a", "bc", ""]
        );
        assert_eq!(
            ids(moved(segments(), 1, 0, Move::PreviousSegment)),
            ["abc", "", ""]
        );
        assert_eq!(ids(moved(segments(), 1, 0, Move::Remove)), ["ab", "", ""]);
    }

    #[test]
    fn a_dropped_applet_takes_the_place_it_lands_on() {
        let ids = |s: Segments| s.map(|segment| segment.join(""));
        assert_eq!(ids(dropped(segments(), "a", 0, 1)), ["ba", "c", ""]);
        assert_eq!(ids(dropped(segments(), "b", 0, 0)), ["ba", "c", ""]);
        assert_eq!(ids(dropped(segments(), "c", 0, 1)), ["acb", "", ""]);
        assert_eq!(
            ids(dropped(segments(), "a", 2, usize::MAX)),
            ["b", "c", "a"]
        );
        assert_eq!(dropped(segments(), "gone", 0, 0), segments());
    }

    #[test]
    fn moves_off_the_end_change_nothing() {
        assert_eq!(moved(segments(), 0, 0, Move::Up), segments());
        assert_eq!(moved(segments(), 0, 0, Move::PreviousSegment), segments());
        assert_eq!(moved(segments(), 2, 0, Move::Remove), segments());
    }
}
