//! Keyboard shortcuts: the groups, the keys of each action, and the user's own
//! commands.

mod model;
mod names;

use cosmic_config::{ConfigGet, ConfigSet};
use cosmic_gpui::{Button, ButtonKind, TextInput, TextInputEvent};
use cosmic_settings_config::Binding;
use cosmic_settings_config::shortcuts::{self, Action};
use gpui::prelude::*;
use gpui::{
    AnyElement, AppContext, Context, Entity, IntoElement, Render, SharedString, Subscription,
    Window, div, px,
};

use crate::ui;
use model::Layers;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Category {
    Accessibility,
    ManageWindows,
    MoveWindows,
    Nav,
    System,
    Tiling,
    Custom,
}

const CATEGORIES: [Category; 7] = [
    Category::Accessibility,
    Category::ManageWindows,
    Category::MoveWindows,
    Category::Nav,
    Category::System,
    Category::Tiling,
    Category::Custom,
];

impl Category {
    fn title(self) -> String {
        match self {
            Self::Accessibility => fl!("accessibility"),
            Self::ManageWindows => fl!("manage-windows"),
            Self::MoveWindows => fl!("move-windows"),
            Self::Nav => fl!("nav-shortcuts"),
            Self::System => fl!("system-shortcut"),
            Self::Tiling => fl!("window-tiling"),
            Self::Custom => fl!("custom"),
        }
    }

    /// The built-in actions of the group. The custom group has none.
    fn actions(self) -> &'static [Action] {
        match self {
            Self::Accessibility => names::accessibility(),
            Self::ManageWindows => names::manage_windows(),
            Self::MoveWindows => names::move_window(),
            Self::Nav => names::nav(),
            Self::System => names::system(),
            Self::Tiling => names::tiling(),
            Self::Custom => &[],
        }
    }
}

/// Keys the user asked for that something else already uses.
struct Conflict {
    action: Action,
    binding: Binding,
    holder: String,
}

pub struct Shortcuts {
    config: Option<cosmic_config::Config>,
    layers: Layers,
    open: Option<Category>,
    editing: Option<Action>,
    search: Entity<TextInput>,
    keys: Entity<TextInput>,
    name: Entity<TextInput>,
    command: Entity<TextInput>,
    recording: Option<Recording>,
    conflict: Option<Conflict>,
    error: Option<String>,
}

/// What lasts while a key combination is being recorded.
struct Recording {
    /// Holds key presses back from the rest of the window.
    _keys: Subscription,
    /// Gives the system its shortcuts back if the page is left meanwhile.
    _page: Subscription,
}

fn fill(input: &Entity<TextInput>, text: &str, cx: &mut Context<Shortcuts>) {
    input.update(cx, |input, cx| input.set_text(text, cx));
}

impl Shortcuts {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let config = shortcuts::context()
            .inspect_err(|error| tracing::error!(%error, "failed to open the shortcuts"))
            .ok();
        let keys = cx.new(|cx| TextInput::new("Super+Shift+Q", cx).keep_text_on_escape());
        // A question about replacing is about the keys that were there.
        cx.subscribe(&keys, |this, _, event, cx| {
            if matches!(event, TextInputEvent::Changed) && this.conflict.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        let search = cx.new(|cx| TextInput::new("Search", cx));
        cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, TextInputEvent::Changed) {
                cx.notify();
            }
        })
        .detach();
        let mut this = Self {
            config,
            layers: Layers::default(),
            open: None,
            editing: None,
            search,
            keys,
            name: cx.new(|cx| TextInput::new(fl!("shortcut-name"), cx).keep_text_on_escape()),
            command: cx.new(|cx| TextInput::new(fl!("command"), cx).keep_text_on_escape()),
            recording: None,
            conflict: None,
            error: None,
        };
        this.load();
        this
    }

    fn load(&mut self) {
        let Some(config) = &self.config else {
            return;
        };
        let read = |key: &str| {
            config
                .get::<shortcuts::Shortcuts>(key)
                .inspect_err(|error| {
                    if error.is_err() {
                        tracing::error!(%error, key, "failed to read the shortcuts");
                    }
                })
                .unwrap_or_default()
        };
        self.layers = Layers {
            defaults: read("defaults"),
            custom: read("custom"),
        };
    }

    /// Changes the user's layer and stores it.
    fn change(&mut self, change: impl FnOnce(&mut Layers), cx: &mut Context<Self>) {
        // Another program may have written since the page was opened.
        self.load();
        change(&mut self.layers);
        if let Some(config) = &self.config
            && let Err(error) = config.set("custom", &self.layers.custom)
        {
            tracing::error!(%error, "failed to save the shortcuts");
            self.error = Some(error.to_string());
            self.load();
        }
        cx.notify();
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.recording = None;
        self.conflict = None;
        self.error = None;
        for input in [&self.keys, &self.name, &self.command] {
            input.update(cx, |input, cx| input.clear(cx));
        }
        cx.notify();
    }

    fn record(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            cx.notify();
            return;
        }
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, _, cx| {
            let stroke = event.keystroke.clone();
            cx.stop_propagation();
            this.update(cx, |this, cx| {
                let held = stroke.modifiers;
                if stroke.key != "escape" || held.modified() {
                    let text = model::keys_text(
                        held.platform,
                        held.control,
                        held.alt,
                        held.shift,
                        &stroke.key,
                    );
                    fill(&this.keys, &text, cx);
                }
                this.recording = None;
                cx.notify();
            })
            .ok();
        });
        let page = cx.on_release_in(window, |_, window, _| {
            window.set_inhibit_system_shortcuts(false);
        });
        self.recording = Some(Recording {
            _keys: keys,
            _page: page,
        });
        cx.notify();
    }

    /// Reads the keys field, or says why it can't.
    fn entered(&mut self, cx: &mut Context<Self>) -> Option<Binding> {
        match self.keys.read(cx).text().trim().parse::<Binding>() {
            Ok(binding) => {
                self.error = None;
                Some(binding)
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                None
            }
        }
    }

    /// Gives `action` the keys in the field, asking first if they're in use.
    fn assign(&mut self, action: Action, mut binding: Binding, cx: &mut Context<Self>) {
        if let Action::Spawn(_) = &action {
            let name = self.name.read(cx).text().trim().to_string();
            binding.description = (!name.is_empty()).then_some(name);
        }
        self.load();
        match self.layers.taken_by(&binding) {
            Some(holder) if holder != action => {
                let holder = self
                    .layers
                    .merged()
                    .0
                    .get_key_value(&binding)
                    .map(|(held, _)| names::localize_custom_action(&holder, held))
                    .unwrap_or_default();
                self.conflict = Some(Conflict {
                    action,
                    binding,
                    holder,
                });
                cx.notify();
            }
            _ => self.commit(action, binding, cx),
        }
    }

    fn commit(&mut self, action: Action, binding: Binding, cx: &mut Context<Self>) {
        let command = matches!(action, Action::Spawn(_));
        self.change(|layers| layers.add(action, binding), cx);
        self.conflict = None;
        self.keys.update(cx, |input, cx| input.clear(cx));
        if command {
            self.name.update(cx, |input, cx| input.clear(cx));
            self.command.update(cx, |input, cx| input.clear(cx));
        }
    }

    fn add_keys(&mut self, action: Action, cx: &mut Context<Self>) {
        if let Some(binding) = self.entered(cx) {
            self.assign(action, binding, cx);
        }
    }

    fn add_command(&mut self, cx: &mut Context<Self>) {
        let command = self.command.read(cx).text().trim().to_string();
        if command.is_empty() {
            self.error = Some(fl!("command"));
            cx.notify();
            return;
        }
        self.add_keys(Action::Spawn(command), cx);
    }

    /// The keys field with its buttons, and whatever is wrong with what's in it.
    fn key_entry(&self, add: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(self.keys.clone()))
                    .child(
                        Button::new("record", fl!("type-key-combination"))
                            .kind(ButtonKind::Standard)
                            .selected(self.recording.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.record(window, cx))),
                    )
                    .child(add),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| cosmic_gpui::caption(error).into_any_element()),
            )
            .children(self.conflict.as_ref().map(|conflict| {
                let question = fl!(
                    "replace-shortcut-dialog",
                    "desc",
                    shortcut = conflict.binding.to_string(),
                    name = conflict.holder.clone()
                );
                let buttons = div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("cancel", fl!("cancel"))
                            .kind(ButtonKind::Standard)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conflict = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("replace", fl!("replace"))
                            .kind(ButtonKind::Suggested)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(conflict) = this.conflict.take() {
                                    this.commit(conflict.action, conflict.binding, cx);
                                }
                            })),
                    );
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(cosmic_gpui::body(question))
                    .child(buttons)
                    .into_any_element()
            }))
            .into_any_element()
    }

    /// One action: its name and keys, with the editor under it when open.
    fn action_row(&self, index: usize, action: &Action, cx: &mut Context<Self>) -> AnyElement {
        let bindings = self.layers.bindings(action);
        let keys = if bindings.is_empty() {
            fl!("disabled")
        } else {
            bindings
                .iter()
                .map(Binding::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let open = self.editing.as_ref() == Some(action);
        let toggled = action.clone();
        let control = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(ui::value(keys))
            .child(
                Button::new(("edit", index), if open { "▴" } else { "▾" })
                    .kind(ButtonKind::Text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let was = this.editing.clone();
                        this.close_editor(cx);
                        if was.as_ref() != Some(&toggled) {
                            this.editing = Some(toggled.clone());
                        }
                    })),
            );
        let row = ui::row(names::localize_action(action), None, control);
        if !open {
            return row;
        }

        let mut editor = div().flex().flex_col().gap(px(8.0)).child(row);
        for (number, binding) in bindings.into_iter().enumerate() {
            editor = editor.child(ui::row(
                binding.to_string(),
                None,
                Button::new(("delete", number), fl!("remove"))
                    .kind(ButtonKind::Text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(|layers| layers.remove(&binding), cx);
                    })),
            ));
        }
        let added = action.clone();
        let add = Button::new("add", fl!("add-another-keybinding"))
            .kind(ButtonKind::Suggested)
            .on_click(cx.listener(move |this, _, _, cx| this.add_keys(added.clone(), cx)))
            .into_any_element();
        editor = editor.child(self.key_entry(add, cx));
        if self.layers.changes(action) > 0 {
            let reset = action.clone();
            editor = editor.child(
                div().flex().justify_end().child(
                    Button::new("reset", fl!("reset-to-default"))
                        .kind(ButtonKind::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change(|layers| layers.reset(&reset), cx);
                        })),
                ),
            );
        }
        editor.into_any_element()
    }

    fn command_rows(&self, query: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.layers
            .commands()
            .into_iter()
            .enumerate()
            .filter_map(|(index, (binding, command))| {
                let name = binding
                    .description
                    .clone()
                    .unwrap_or_else(|| command.clone());
                let keys = binding.to_string();
                if !name.to_lowercase().contains(query) && !keys.to_lowercase().contains(query) {
                    return None;
                }
                let control = div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(ui::value(keys))
                    .child(
                        Button::new(("remove-command", index), fl!("remove"))
                            .kind(ButtonKind::Text)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(|layers| layers.remove(&binding), cx);
                            })),
                    );
                Some(ui::row(SharedString::from(name), Some(command), control))
            })
            .collect()
    }

    fn category_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<AnyElement> = CATEGORIES
            .into_iter()
            .enumerate()
            .map(|(index, category)| {
                let changed: usize = if category == Category::Custom {
                    self.layers.commands().len()
                } else {
                    category
                        .actions()
                        .iter()
                        .map(|action| self.layers.changes(action))
                        .sum()
                };
                let control = div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .when(changed > 0, |control| {
                        control.child(ui::value(fl!("modified", count = changed)))
                    })
                    .child(ui::value("›"));
                div()
                    .id(("category", index))
                    .cursor_pointer()
                    .child(ui::row(category.title(), None, control))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_editor(cx);
                        this.open = Some(category);
                    }))
                    .into_any_element()
            })
            .collect();
        ui::section(None, rows, cx)
    }

    fn category_page(&self, category: Category, cx: &mut Context<Self>) -> AnyElement {
        let back = Button::new("back", format!("‹ {}", fl!("keyboard-shortcuts")))
            .kind(ButtonKind::Text)
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_editor(cx);
                this.open = None;
            }));
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(div().flex().child(back));
        if category == Category::Custom {
            let rows = self.command_rows("", cx);
            if !rows.is_empty() {
                page = page.child(ui::section(Some(category.title()), rows, cx));
            }
            let add = Button::new("add-command", fl!("custom-shortcuts", "add"))
                .kind(ButtonKind::Suggested)
                .on_click(cx.listener(|this, _, _, cx| this.add_command(cx)))
                .into_any_element();
            let form = [
                self.name.clone().into_any_element(),
                self.command.clone().into_any_element(),
                self.key_entry(add, cx),
            ];
            page.child(ui::section(Some(fl!("custom-shortcuts", "add")), form, cx))
        } else {
            let rows: Vec<_> = category
                .actions()
                .iter()
                .enumerate()
                .map(|(index, action)| self.action_row(index, action, cx))
                .collect();
            page.child(ui::section(Some(category.title()), rows, cx))
        }
        .into_any_element()
    }

    /// Every action whose name or keys contain `query`.
    fn results(&self, query: &str, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<_> = names::all_system_actions()
            .iter()
            .enumerate()
            .filter(|(_, action)| {
                // Fluent wraps substituted values in isolation marks.
                let name = names::localize_action(action)
                    .replace(['\u{2068}', '\u{2069}'], "")
                    .to_lowercase();
                name.contains(query)
                    || self
                        .layers
                        .bindings(action)
                        .iter()
                        .any(|binding| binding.to_string().to_lowercase().contains(query))
            })
            .map(|(index, action)| self.action_row(index, action, cx))
            .collect();
        rows.extend(self.command_rows(query, cx));
        ui::section(None, rows, cx)
    }
}

impl Render for Shortcuts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // While recording, combinations the compositor would act on come here.
        window.set_inhibit_system_shortcuts(self.recording.is_some());
        let query = self.search.read(cx).text().trim().to_lowercase();
        let content = if !query.is_empty() {
            self.results(&query, cx)
        } else if let Some(category) = self.open {
            self.category_page(category, cx)
        } else {
            self.category_list(cx)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(self.search.clone())
            .child(content)
    }
}
