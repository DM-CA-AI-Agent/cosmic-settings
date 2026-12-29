//! The window: the list of pages on the left and the open page beside it.

use cosmic_gpui::{
    CosmicTheme, NavItem, TextInput, header_bar, resize_edges, rgba, title4, window_frame,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, AppContext, Context, Entity, IntoElement, Render, ScrollHandle, Window,
    div, px,
};

use crate::page::{self, PageId};
use crate::ui::{self, OpenDropdown};

pub struct Shell {
    runtime: tokio::runtime::Handle,
    page: PageId,
    /// Built when the page is opened and dropped when it is left, which also
    /// cancels whatever the page was still loading.
    view: Option<AnyView>,
    search: Entity<TextInput>,
    scroll: ScrollHandle,
}

impl Shell {
    pub fn new(runtime: tokio::runtime::Handle, page: PageId, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search", cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            runtime,
            page,
            view: None,
            search,
            scroll: ScrollHandle::new(),
        };
        this.open(page, cx);
        this
    }

    pub fn open(&mut self, page: PageId, cx: &mut Context<Self>) {
        self.page = page;
        self.view = page::build(page, &self.runtime, cx);
        self.scroll = ScrollHandle::new();
        cx.set_global(OpenDropdown::default());
        cx.notify();
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.search.read(cx).text().to_string();
        page::listed(self.page, &query)
            .into_iter()
            .map(|(id, depth)| {
                let item = NavItem::new(("page", id as usize), id.title())
                    .active(id == self.page)
                    .on_click(cx.listener(move |this, _, _, cx| this.open(id, cx)));
                div()
                    .pl(px(16.0 * f32::from(depth)))
                    .child(item)
                    .into_any_element()
            })
            .collect()
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(view) = &self.view {
            return view.clone().into_any_element();
        }
        // A page that only groups others lists them; the rest aren't ported.
        let children = page::children(self.page);
        if children.is_empty() {
            return ui::section(
                None,
                [ui::row(
                    "This page hasn't been ported to GPUI yet.",
                    None,
                    div(),
                )],
                cx,
            );
        }
        let mut list = div().flex().flex_col().gap(px(8.0));
        for id in children {
            list = list.child(
                NavItem::new(("child", id as usize), id.title())
                    .on_click(cx.listener(move |this, _, _, cx| this.open(id, cx))),
            );
        }
        list.into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = CosmicTheme::get(cx);
        let background = theme.background(false);
        let (base, on) = (rgba(background.base), rgba(background.on));
        let sidebar = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(240.0))
            .gap(px(2.0))
            .p(px(8.0))
            .overflow_y_scroll()
            .child(div().pb(px(6.0)).child(self.search.clone()))
            .children(self.sidebar(cx));
        let content = div()
            .id("content")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div().flex().justify_center().child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(px(680.0))
                        .p(px(16.0))
                        .gap(px(16.0))
                        .child(title4(self.page.title()))
                        .child(self.content(cx)),
                ),
            );
        window_frame(cx)
            .flex()
            .flex_col()
            .size_full()
            .font_family(CosmicTheme::font_family(cx))
            .text_size(px(14.0))
            .bg(base)
            .text_color(on)
            .child(header_bar(fl!("app"), div(), div(), window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(content),
            )
            .children(resize_edges(window))
    }
}
