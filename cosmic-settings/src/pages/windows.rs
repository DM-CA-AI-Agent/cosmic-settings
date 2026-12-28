//! Window management: the Super key, window buttons and focus.

use cosmic_comp_config::DecorationPreference;
use cosmic_config::ConfigGet;
use cosmic_gpui::{TextInput, TextInputEvent};
use cosmic_settings_config::shortcuts::{self, Action, Binding, Modifiers, Shortcuts};
use gpui::prelude::*;
use gpui::{AppContext, Context, Entity, IntoElement, Render, Window, div, px};

use crate::ui::{self, Dropdown};

const SUPER_ACTIONS: [Option<shortcuts::action::System>; 4] = [
    Some(shortcuts::action::System::Launcher),
    Some(shortcuts::action::System::WorkspaceOverview),
    Some(shortcuts::action::System::AppLibrary),
    None,
];

pub struct Windows {
    comp: Option<cosmic_config::Config>,
    toolkit: Option<cosmic_config::Config>,
    super_key: Option<usize>,
    edge_snap: u32,
    decorations: DecorationPreference,
    active_hint: bool,
    maximize: bool,
    minimize: bool,
    focus_follows_cursor: bool,
    cursor_follows_focus: bool,
    delay: Entity<TextInput>,
}

fn super_key_action() -> Option<usize> {
    let context = shortcuts::context().ok()?;
    let super_key = Binding::new(Modifiers::new().logo(), None);
    let bound = shortcuts::shortcuts(&context)
        .iter()
        .find(|(binding, _)| **binding == super_key)
        .map(|(_, action)| action.clone())?;
    let Action::System(bound) = bound else {
        return None;
    };
    SUPER_ACTIONS.iter().position(|action| {
        action
            .as_ref()
            .is_some_and(|a| std::mem::discriminant(a) == std::mem::discriminant(&bound))
    })
}

fn set_super_key(action: Option<shortcuts::action::System>) {
    let Ok(context) = shortcuts::context() else {
        return;
    };
    let mut custom = context.get::<Shortcuts>("custom").unwrap_or_default();
    custom.0.insert(
        Binding::new(Modifiers::new().logo(), None),
        action.map_or(Action::Disable, Action::System),
    );
    super::write(Some(&context), "custom", &custom);
}

impl Windows {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let comp = super::config("com.system76.CosmicComp");
        let toolkit = super::config("com.system76.CosmicTk");
        let flag = |key, default: bool| super::read(comp.as_ref(), key, default);
        let delay_ms: u64 = super::read(comp.as_ref(), "focus_follows_cursor_delay", 250);
        let delay = cx.new(|cx| {
            let mut input = TextInput::new("250", cx).keep_text_on_escape();
            input.set_text(&delay_ms.to_string(), cx);
            input
        });
        cx.subscribe(&delay, |this, delay, event, cx| {
            if matches!(event, TextInputEvent::Changed | TextInputEvent::Submitted)
                && let Ok(value) = delay.read(cx).text().trim().parse::<u64>()
            {
                super::write(this.comp.as_ref(), "focus_follows_cursor_delay", value);
            }
        })
        .detach();
        Self {
            super_key: super_key_action(),
            edge_snap: super::read(comp.as_ref(), "edge_snap_threshold", 0),
            decorations: super::read(
                comp.as_ref(),
                "decoration_preference",
                DecorationPreference::ServerSide,
            ),
            active_hint: flag("active_hint", true),
            focus_follows_cursor: flag("focus_follows_cursor", false),
            cursor_follows_focus: flag("cursor_follows_focus", false),
            maximize: super::read(toolkit.as_ref(), "show_maximize", true),
            minimize: super::read(toolkit.as_ref(), "show_minimize", true),
            comp,
            toolkit,
            delay,
        }
    }
}

impl Render for Windows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let super_key = Dropdown::new(
            "super-key",
            vec![
                fl!("super-key", "launcher"),
                fl!("super-key", "workspaces"),
                fl!("super-key", "applications"),
                fl!("super-key", "none"),
            ],
            self.super_key,
            cx.listener(|this, index: &usize, _, cx| {
                if let Some(action) = SUPER_ACTIONS.get(*index) {
                    this.super_key = Some(*index);
                    set_super_key(action.clone());
                    cx.notify();
                }
            }),
        );
        let management = [
            ui::row(fl!("super-key"), None, super_key),
            ui::toggle(
                "edge-gravity",
                fl!("edge-gravity"),
                None,
                self.edge_snap != 0,
                cx.listener(|this, on: &bool, _, cx| {
                    this.edge_snap = if *on { 10 } else { 0 };
                    super::write(this.comp.as_ref(), "edge_snap_threshold", this.edge_snap);
                    cx.notify();
                }),
                cx,
            ),
            ui::toggle(
                "decorations",
                fl!("decoration-preference"),
                Some(fl!("decoration-preference", "desc")),
                matches!(self.decorations, DecorationPreference::ServerSide),
                cx.listener(|this, on: &bool, _, cx| {
                    this.decorations = if *on {
                        DecorationPreference::ServerSide
                    } else {
                        DecorationPreference::ClientSide
                    };
                    super::write(
                        this.comp.as_ref(),
                        "decoration_preference",
                        this.decorations,
                    );
                    cx.notify();
                }),
                cx,
            ),
        ];
        let controls = [
            ui::toggle(
                "active-hint",
                fl!("window-controls", "active-window-hint"),
                None,
                self.active_hint,
                cx.listener(|this, on: &bool, _, cx| {
                    this.active_hint = *on;
                    super::write(this.comp.as_ref(), "active_hint", *on);
                    cx.notify();
                }),
                cx,
            ),
            ui::toggle(
                "maximize",
                fl!("window-controls", "maximize"),
                None,
                self.maximize,
                cx.listener(|this, on: &bool, _, cx| {
                    this.maximize = *on;
                    super::write(this.toolkit.as_ref(), "show_maximize", *on);
                    cx.notify();
                }),
                cx,
            ),
            ui::toggle(
                "minimize",
                fl!("window-controls", "minimize"),
                None,
                self.minimize,
                cx.listener(|this, on: &bool, _, cx| {
                    this.minimize = *on;
                    super::write(this.toolkit.as_ref(), "show_minimize", *on);
                    cx.notify();
                }),
                cx,
            ),
        ];
        let focus = [
            ui::toggle(
                "focus-follows-cursor",
                fl!("focus-navigation", "focus-follows-cursor"),
                None,
                self.focus_follows_cursor,
                cx.listener(|this, on: &bool, _, cx| {
                    this.focus_follows_cursor = *on;
                    super::write(this.comp.as_ref(), "focus_follows_cursor", *on);
                    cx.notify();
                }),
                cx,
            ),
            ui::row(
                fl!("focus-navigation", "focus-follows-cursor-delay"),
                None,
                div().w(px(100.0)).child(self.delay.clone()),
            ),
            ui::toggle(
                "cursor-follows-focus",
                fl!("focus-navigation", "cursor-follows-focus"),
                None,
                self.cursor_follows_focus,
                cx.listener(|this, on: &bool, _, cx| {
                    this.cursor_follows_focus = *on;
                    super::write(this.comp.as_ref(), "cursor_follows_focus", *on);
                    cx.notify();
                }),
                cx,
            ),
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(ui::section(None, management, cx))
            .child(ui::section(Some(fl!("window-controls")), controls, cx))
            .child(ui::section(Some(fl!("focus-navigation")), focus, cx))
    }
}
