//! The rows and controls settings pages are built from.

use cosmic_gpui::{Button, ButtonKind, CosmicTheme, Slider, body, caption, card, heading, rgba};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ElementId, Global, IntoElement, RenderOnce, SharedString, Window, anchored,
    deferred, div, px,
};

/// A titled card with a divider between its rows.
pub fn section(
    title: Option<String>,
    rows: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> AnyElement {
    let mut list = card(cx).flex().flex_col().gap(px(10.0));
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            list = list.child(cosmic_gpui::divider(cx));
        }
        list = list.child(row);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(title.map(heading))
        .child(list)
        .into_any_element()
}

/// A label, optionally with an explanation, and a control on the right.
pub fn row(
    label: impl Into<SharedString>,
    description: Option<String>,
    control: impl IntoElement,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .min_h(px(32.0))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(body(label))
                .children(description.map(|text| caption(text).opacity(0.7))),
        )
        .child(div().flex().flex_none().items_center().child(control))
        .into_any_element()
}

pub fn value(text: impl Into<SharedString>) -> gpui::Div {
    body(text).opacity(0.8)
}

pub fn toggle(
    id: &'static str,
    label: String,
    description: Option<String>,
    on: bool,
    handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let switch =
        cosmic_gpui::switch(id, on, cx).on_click(move |_, window, cx| handler(&!on, window, cx));
    row(label, description, switch)
}

/// One choice of several, shown as its own row.
pub fn radio(
    id: impl Into<ElementId>,
    label: String,
    selected: bool,
    handler: impl Fn(&(), &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = CosmicTheme::get(cx);
    let accent = rgba(theme.accent_color());
    let ring = rgba(theme.background(false).divider);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .min_h(px(32.0))
        .cursor_pointer()
        .on_click(move |_, window, cx| handler(&(), window, cx))
        .child(
            div()
                .size(px(18.0))
                .rounded_full()
                .border_2()
                .border_color(if selected { accent } else { ring })
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |dot| {
                    dot.child(div().size(px(8.0)).rounded_full().bg(accent))
                }),
        )
        .child(body(label))
        .into_any_element()
}

/// A slider over `0.0..=1.0` with its value written beside it.
pub fn slider(
    id: &'static str,
    label: String,
    fraction: f32,
    shown: String,
    handler: impl Fn(&f32, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let control = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(value(shown).w(px(36.0)))
        .child(
            div().w(px(220.0)).child(
                Slider::new(id, fraction)
                    .on_change(move |value, window, cx| handler(&value, window, cx)),
            ),
        );
    row(label, None, control)
}

/// The dropdown that is open, if any. One at a time across the window.
#[derive(Default)]
pub struct OpenDropdown(pub Option<SharedString>);

impl Global for OpenDropdown {}

type Select = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Dropdown {
    id: SharedString,
    labels: Vec<String>,
    selected: Option<usize>,
    on_select: Select,
}

impl Dropdown {
    pub fn new(
        id: impl Into<SharedString>,
        labels: Vec<String>,
        selected: Option<usize>,
        on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            labels,
            selected,
            on_select: std::rc::Rc::new(move |index, window, cx| on_select(&index, window, cx)),
        }
    }
}

fn open_dropdown(id: Option<SharedString>, window: &mut Window, cx: &mut App) {
    cx.set_global(OpenDropdown(id));
    window.refresh();
}

impl RenderOnce for Dropdown {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = cx
            .try_global::<OpenDropdown>()
            .is_some_and(|open| open.0.as_ref() == Some(&self.id));
        let shown = self
            .selected
            .and_then(|index| self.labels.get(index).cloned())
            .unwrap_or_else(|| "—".to_string());
        let id = self.id.clone();
        let button = Button::new(self.id.clone(), format!("{shown}  ▾"))
            .kind(ButtonKind::Standard)
            .on_click(move |_, window, cx| {
                open_dropdown((!open).then(|| id.clone()), window, cx);
            });
        let menu = open.then(|| {
            let mut list = card(cx)
                .id("dropdown-menu")
                .occlude()
                .flex()
                .flex_col()
                .shadow_lg()
                .max_h(px(320.0))
                .overflow_y_scroll()
                .on_mouse_down_out(|_, window, cx| open_dropdown(None, window, cx));
            for (index, label) in self.labels.into_iter().enumerate() {
                let on_select = self.on_select.clone();
                list = list.child(
                    Button::new(("dropdown-item", index), label)
                        .kind(ButtonKind::Text)
                        .selected(self.selected == Some(index))
                        .on_click(move |_, window, cx| {
                            open_dropdown(None, window, cx);
                            on_select(index, window, cx);
                        }),
                );
            }
            deferred(anchored().snap_to_window_with_margin(px(8.0)).child(list)).with_priority(1)
        });
        div()
            .flex()
            .flex_col()
            .items_end()
            .child(button)
            .children(menu)
    }
}
