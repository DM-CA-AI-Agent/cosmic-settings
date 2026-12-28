//! How workspaces behave.

use cosmic_comp_config::workspace::{Action, WorkspaceConfig, WorkspaceLayout, WorkspaceMode};
use gpui::prelude::*;
use gpui::{Context, IntoElement, Render, Window, div, px};

use crate::ui::{self, Dropdown};

pub struct Workspaces {
    comp: Option<cosmic_config::Config>,
    config: WorkspaceConfig,
}

impl Workspaces {
    pub fn new() -> Self {
        let comp = super::config("com.system76.CosmicComp");
        let config = super::read(comp.as_ref(), "workspaces", WorkspaceConfig::default());
        Self { comp, config }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        super::write(self.comp.as_ref(), "workspaces", &self.config);
        cx.notify();
    }
}

impl Render for Workspaces {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const ACTIONS: [Action; 3] = [Action::None, Action::OpenLauncher, Action::OpenApplications];
        let selected = ACTIONS.iter().position(|action| {
            std::mem::discriminant(action) == std::mem::discriminant(&self.config.action_on_typing)
        });
        let typing = Dropdown::new(
            "action-on-typing",
            vec![
                fl!("workspaces-overview", "none"),
                fl!("workspaces-overview", "launcher"),
                fl!("workspaces-overview", "applications"),
            ],
            selected,
            cx.listener(|this, index: &usize, _, cx| {
                this.config.action_on_typing = match index {
                    1 => Action::OpenLauncher,
                    2 => Action::OpenApplications,
                    _ => Action::None,
                };
                this.save(cx);
            }),
        );
        let mode = self.config.workspace_mode;
        let layout = self.config.workspace_layout;
        let mode_row = |id, label, value: WorkspaceMode| {
            ui::radio(
                id,
                label,
                mode == value,
                cx.listener(move |this: &mut Self, (): &(), _, cx| {
                    this.config.workspace_mode = value;
                    this.save(cx);
                }),
                cx,
            )
        };
        let layout_row = |id, label, value: WorkspaceLayout| {
            ui::radio(
                id,
                label,
                layout == value,
                cx.listener(move |this: &mut Self, (): &(), _, cx| {
                    this.config.workspace_layout = value;
                    this.save(cx);
                }),
                cx,
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(ui::section(
                Some(fl!("workspaces-overview")),
                [ui::row(
                    fl!("workspaces-overview", "action-on-typing"),
                    None,
                    typing,
                )],
                cx,
            ))
            .child(ui::section(
                Some(fl!("workspaces-multi-behavior")),
                [
                    mode_row(
                        "mode-span",
                        fl!("workspaces-multi-behavior", "span"),
                        WorkspaceMode::Global,
                    ),
                    mode_row(
                        "mode-separate",
                        fl!("workspaces-multi-behavior", "separate"),
                        WorkspaceMode::OutputBound,
                    ),
                ],
                cx,
            ))
            .child(ui::section(
                Some(fl!("workspaces-orientation")),
                [
                    layout_row(
                        "layout-vertical",
                        fl!("workspaces-orientation", "vertical"),
                        WorkspaceLayout::Vertical,
                    ),
                    layout_row(
                        "layout-horizontal",
                        fl!("workspaces-orientation", "horizontal"),
                        WorkspaceLayout::Horizontal,
                    ),
                ],
                cx,
            ))
            .child(ui::section(
                Some(fl!("workspaces-navigation")),
                [ui::toggle(
                    "wraparound",
                    fl!("workspaces-navigation", "wraparound"),
                    None,
                    self.config.workspace_wraparound,
                    cx.listener(|this, on: &bool, _, cx| {
                        this.config.workspace_wraparound = *on;
                        this.save(cx);
                    }),
                    cx,
                )],
                cx,
            ))
    }
}
