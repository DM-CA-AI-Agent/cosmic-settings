//! Input sources, special character keys, key repeat and Num Lock.

use cosmic_comp_config::{KeyboardConfig, NumlockState, XkbConfig};
use cosmic_gpui::{Button, ButtonKind, TextInput, TextInputEvent};
use gpui::prelude::*;
use gpui::{
    AnyElement, AppContext, Context, Entity, IntoElement, Render, SharedString, Window, div, px,
    uniform_list,
};

use crate::ui::{self, Dropdown};

/// The XKB option for each choice a special key offers. The first choice, not
/// listed, sets no option.
const ALTERNATE: &[(&str, &str)] = &[
    ("alt-left", "lv3:lalt_switch"),
    ("alt-right", "lv3:ralt_switch"),
    ("super-left", "lv3:lwin_switch"),
    ("super-right", "lv3:rwin_switch"),
    ("menu", "lv3:menu_switch"),
    ("caps", "lv3:caps_switch"),
];
const COMPOSE: &[(&str, &str)] = &[
    ("alt-right", "compose:ralt"),
    ("super-left", "compose:lwin"),
    ("super-right", "compose:rwin"),
    ("menu", "compose:menu"),
    ("ctrl-right", "compose:rctrl"),
    ("caps", "compose:caps"),
    ("scroll-lock", "compose:sclk"),
    ("print-screen", "compose:prsc"),
];
const CAPS_LOCK: &[(&str, &str)] = &[
    ("escape", "caps:escape"),
    ("swap-with-escape", "caps:swapescape"),
    ("backspace", "caps:backspace"),
    ("super", "caps:super"),
    ("ctrl", "caps:ctrl_modifier"),
    ("swap-with-ctrl", "ctrl:swapcaps"),
];

const DELAY: std::ops::RangeInclusive<u32> = 200..=1000;
const RATE: std::ops::RangeInclusive<u32> = 5..=45;

fn choice_name(choice: &str) -> String {
    match choice {
        "alt-left" => fl!("keyboard-special-char", "alt-left"),
        "alt-right" => fl!("keyboard-special-char", "alt-right"),
        "ctrl" => fl!("keyboard-special-char", "ctrl"),
        "ctrl-right" => fl!("keyboard-special-char", "ctrl-right"),
        "swap-with-ctrl" => fl!("keyboard-special-char", "swap-with-ctrl"),
        "super" => fl!("keyboard-special-char", "super"),
        "super-left" => fl!("keyboard-special-char", "super-left"),
        "super-right" => fl!("keyboard-special-char", "super-right"),
        "caps" => fl!("keyboard-special-char", "caps"),
        "scroll-lock" => fl!("keyboard-special-char", "scroll-lock"),
        "menu" => fl!("keyboard-special-char", "menu"),
        "backspace" => fl!("keyboard-special-char", "backspace"),
        "escape" => fl!("keyboard-special-char", "escape"),
        "swap-with-escape" => fl!("keyboard-special-char", "swap-with-escape"),
        "print-screen" => fl!("keyboard-special-char", "print-screen"),
        _ => fl!("keyboard-special-char", "none"),
    }
}

/// Replaces whichever option starts with one of `prefixes` with `value`.
fn set_option(options: Option<&str>, prefixes: &[&str], value: Option<&str>) -> Option<String> {
    let joined = options
        .unwrap_or_default()
        .split(',')
        .filter(|option| {
            !option.is_empty() && !prefixes.iter().any(|prefix| option.starts_with(prefix))
        })
        .chain(value)
        .collect::<Vec<_>>()
        .join(",");
    (!joined.is_empty()).then_some(joined)
}

/// The enabled layouts as `(layout, variant)`, from XKB's two parallel lists.
fn sources(xkb: &XkbConfig) -> Vec<(String, String)> {
    let layouts = if xkb.layout.is_empty() {
        "us"
    } else {
        &xkb.layout
    };
    let variants = xkb.variant.split(',').chain(std::iter::repeat(""));
    layouts
        .split(',')
        .zip(variants)
        .filter(|(layout, _)| !layout.is_empty())
        .map(|(layout, variant)| (layout.to_string(), variant.to_string()))
        .collect()
}

/// A layout XKB offers.
struct Layout {
    layout: String,
    variant: String,
    description: SharedString,
    /// Exotic ones, only listed when asked for.
    extra: bool,
}

fn translated(description: &str) -> SharedString {
    gettextrs::dgettext("xkeyboard-config", description).into()
}

/// Every layout on the system: US first, the rest by name, each followed by
/// its variants.
fn available() -> Vec<Layout> {
    let lists = [
        (xkb_data::keyboard_layouts(), false),
        (xkb_data::extra_keyboard_layouts(), true),
        (xkb_data::user_keyboard_layouts(), false),
    ];
    let mut groups = Vec::new();
    for (list, extra) in &lists {
        let list = match list {
            Ok(list) => list,
            Err(error) => {
                tracing::warn!(%error, "failed to list keyboard layouts");
                continue;
            }
        };
        for layout in list.layouts() {
            let mut variants: Vec<_> = layout
                .variants()
                .into_iter()
                .flatten()
                .map(|variant| Layout {
                    layout: layout.name().to_owned(),
                    variant: variant.name().to_owned(),
                    description: translated(variant.description()),
                    extra: *extra,
                })
                .collect();
            variants.sort_by(|a, b| a.description.cmp(&b.description));
            groups.push((
                Layout {
                    layout: layout.name().to_owned(),
                    variant: String::new(),
                    description: translated(layout.description()),
                    extra: *extra,
                },
                variants,
            ));
        }
    }
    groups.sort_by_key(|(base, _)| (base.layout != "us", base.description.clone()));
    groups
        .into_iter()
        .flat_map(|(base, variants)| std::iter::once(base).chain(variants))
        .collect()
}

pub struct Keyboard {
    config: Option<cosmic_config::Config>,
    xkb: XkbConfig,
    keyboard: KeyboardConfig,
    available: Vec<Layout>,
    adding: bool,
    extended: bool,
    search: Entity<TextInput>,
}

impl Keyboard {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let config = super::config("com.system76.CosmicComp");
        let search = cx.new(|cx| TextInput::new("Search", cx));
        cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, TextInputEvent::Changed) {
                cx.notify();
            }
        })
        .detach();
        Self {
            xkb: super::read(config.as_ref(), "xkb_config", XkbConfig::default()),
            keyboard: super::read(
                config.as_ref(),
                "keyboard_config",
                KeyboardConfig::default(),
            ),
            config,
            available: available(),
            adding: false,
            extended: false,
            search,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        super::write(self.config.as_ref(), "xkb_config", &self.xkb);
        cx.notify();
    }

    fn set_sources(&mut self, sources: Vec<(String, String)>, cx: &mut Context<Self>) {
        let (layouts, variants): (Vec<_>, Vec<_>) = sources.into_iter().unzip();
        self.xkb.layout = layouts.join(",");
        self.xkb.variant = variants.join(",");
        self.save(cx);
    }

    fn description(&self, layout: &str, variant: &str) -> SharedString {
        self.available
            .iter()
            .find(|l| l.layout == layout && l.variant == variant)
            .map(|l| l.description.clone())
            .unwrap_or_else(|| format!("{layout} {variant}").into())
    }

    fn source_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sources = sources(&self.xkb);
        let count = sources.len();
        sources
            .iter()
            .enumerate()
            .map(|(index, (layout, variant))| {
                // Moves the source to `to`, or removes it.
                let button = |name: &'static str, label: String, to: Option<usize>| {
                    let sources = sources.clone();
                    Button::new((name, index), label)
                        .kind(ButtonKind::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mut sources = sources.clone();
                            let source = sources.remove(index);
                            if let Some(to) = to {
                                sources.insert(to, source);
                            }
                            this.set_sources(sources, cx);
                        }))
                };
                let up = index.checked_sub(1);
                let down = (index + 1 < count).then_some(index + 1);
                let controls = div()
                    .flex()
                    .gap(px(4.0))
                    .children(up.map(|to| button("up", "↑".into(), Some(to))))
                    .children(down.map(|to| button("down", "↓".into(), Some(to))))
                    // The last source can't go: there'd be no layout to type with.
                    .when(count > 1, |controls| {
                        controls.child(button("remove", fl!("keyboard-sources", "remove"), None))
                    });
                ui::row(self.description(layout, variant), None, controls)
            })
            .collect()
    }

    /// The searchable list of layouts to add.
    fn picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let shown: Vec<usize> = self
            .available
            .iter()
            .enumerate()
            .filter(|(_, layout)| {
                (self.extended || !layout.extra)
                    && layout.description.to_lowercase().contains(&query)
            })
            .map(|(index, _)| index)
            .collect();
        let rows = uniform_list(
            "layouts",
            shown.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let added = sources(&this.xkb);
                shown[range]
                    .iter()
                    .map(|&index| {
                        let layout = &this.available[index];
                        let source = (layout.layout.clone(), layout.variant.clone());
                        let is_added = added.contains(&source);
                        let label = if is_added { fl!("added") } else { fl!("add") };
                        div()
                            .w_full()
                            .h(px(40.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .when(!source.1.is_empty(), |row| row.pl(px(16.0)))
                            .child(cosmic_gpui::body(layout.description.clone()))
                            .child(
                                Button::new(("add-layout", index), label)
                                    .kind(ButtonKind::Text)
                                    .disabled(is_added)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let mut now = sources(&this.xkb);
                                        now.push(source.clone());
                                        this.adding = false;
                                        this.set_sources(now, cx);
                                    })),
                            )
                    })
                    .collect()
            }),
        )
        .h(px(280.0));
        let extended = ui::toggle(
            "extended",
            fl!("show-extended-input-sources"),
            None,
            self.extended,
            cx.listener(|this, on: &bool, _, cx| {
                this.extended = *on;
                cx.notify();
            }),
            cx,
        );
        ui::section(
            Some(fl!("keyboard-sources", "add")),
            [
                self.search.clone().into_any_element(),
                extended,
                rows.into_any_element(),
            ],
            cx,
        )
    }

    fn special(
        &self,
        id: &'static str,
        title: String,
        choices: &'static [(&'static str, &'static str)],
        prefixes: &'static [&'static str],
        unset: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.xkb.options.as_deref().and_then(|options| {
            options
                .split(',')
                .find(|option| prefixes.iter().any(|prefix| option.starts_with(prefix)))
        });
        // An option set elsewhere that isn't offered shows as nothing chosen.
        let selected = match current {
            None => Some(0),
            Some(current) => choices
                .iter()
                .position(|(_, option)| *option == current)
                .map(|index| index + 1),
        };
        let labels = std::iter::once(unset)
            .chain(choices.iter().map(|(choice, _)| choice_name(choice)))
            .collect();
        let dropdown = Dropdown::new(
            id,
            labels,
            selected,
            cx.listener(move |this, index: &usize, _, cx| {
                let value = index.checked_sub(1).map(|i| choices[i].1);
                this.xkb.options = set_option(this.xkb.options.as_deref(), prefixes, value);
                this.save(cx);
            }),
        );
        ui::row(title, None, dropdown)
    }
}

/// Where `value` sits in `range`, from 0 to 1, and back again in steps.
fn fraction(value: u32, range: &std::ops::RangeInclusive<u32>) -> f32 {
    (value.saturating_sub(*range.start())) as f32 / (range.end() - range.start()) as f32
}

fn stepped(fraction: f32, range: &std::ops::RangeInclusive<u32>, step: u32) -> u32 {
    let offset = fraction * (range.end() - range.start()) as f32;
    range.start() + (offset / step as f32).round() as u32 * step
}

impl Render for Keyboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.source_rows(cx);
        let sources = ui::section(Some(fl!("keyboard-sources")), rows, cx);
        let add = Button::new("add-source", fl!("keyboard-sources", "add"))
            .kind(ButtonKind::Standard)
            .selected(self.adding)
            .on_click(cx.listener(|this, _, _, cx| {
                this.adding = !this.adding;
                this.search.update(cx, |search, cx| search.clear(cx));
                cx.notify();
            }));
        let picker = self.adding.then(|| self.picker(cx));

        let special = [
            self.special(
                "alternate",
                fl!("keyboard-special-char", "alternate"),
                ALTERNATE,
                &["lv3:"],
                choice_name("none"),
                cx,
            ),
            self.special(
                "compose",
                fl!("keyboard-special-char", "compose"),
                COMPOSE,
                &["compose:"],
                choice_name("none"),
                cx,
            ),
            self.special(
                "caps",
                fl!("keyboard-special-char", "caps"),
                CAPS_LOCK,
                &["caps:", "ctrl:"],
                choice_name("caps"),
                cx,
            ),
        ];

        let typing = [
            ui::slider(
                "repeat-delay",
                fl!("keyboard-typing-assist", "repeat-delay"),
                fraction(self.xkb.repeat_delay, &DELAY),
                self.xkb.repeat_delay.to_string(),
                cx.listener(|this, value: &f32, _, cx| {
                    let delay = stepped(*value, &DELAY, 50);
                    if delay != this.xkb.repeat_delay {
                        this.xkb.repeat_delay = delay;
                        this.save(cx);
                    }
                }),
            ),
            ui::slider(
                "repeat-rate",
                fl!("keyboard-typing-assist", "repeat-rate"),
                fraction(self.xkb.repeat_rate, &RATE),
                self.xkb.repeat_rate.to_string(),
                cx.listener(|this, value: &f32, _, cx| {
                    let rate = stepped(*value, &RATE, 5);
                    if rate != this.xkb.repeat_rate {
                        this.xkb.repeat_rate = rate;
                        this.save(cx);
                    }
                }),
            ),
        ];

        let numlock: Vec<AnyElement> = [
            (NumlockState::BootOff, fl!("keyboard-numlock-boot", "off")),
            (NumlockState::BootOn, fl!("keyboard-numlock-boot", "on")),
            (
                NumlockState::LastBoot,
                fl!("keyboard-numlock-boot", "last-boot"),
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (state, label))| {
            ui::radio(
                ("numlock", index),
                label,
                self.keyboard.numlock_state == state,
                cx.listener(move |this, (): &(), _, cx| {
                    this.keyboard.numlock_state = state;
                    super::write(this.config.as_ref(), "keyboard_config", &this.keyboard);
                    cx.notify();
                }),
                cx,
            )
        })
        .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(sources)
            .child(div().flex().justify_end().child(add))
            .children(picker)
            .child(ui::section(Some(fl!("keyboard-special-char")), special, cx))
            .child(ui::section(Some(fl!("keyboard-typing-assist")), typing, cx))
            .child(ui::section(Some(fl!("keyboard-numlock-boot")), numlock, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_a_special_key_leaves_other_options_alone() {
        let options = Some("grp:alt_shift_toggle,caps:escape");
        assert_eq!(
            set_option(options, &["caps:", "ctrl:"], Some("ctrl:swapcaps")).as_deref(),
            Some("grp:alt_shift_toggle,ctrl:swapcaps")
        );
        assert_eq!(set_option(Some("caps:escape"), &["caps:"], None), None);
        assert_eq!(set_option(None, &["lv3:"], None), None);
    }

    #[test]
    fn layouts_pair_with_their_variants() {
        let xkb = XkbConfig {
            layout: "us,de,fr".into(),
            variant: ",neo".into(),
            ..XkbConfig::default()
        };
        let pairs = sources(&xkb);
        let pairs: Vec<_> = pairs.iter().map(|(l, v)| (&l[..], &v[..])).collect();
        assert_eq!(pairs, [("us", ""), ("de", "neo"), ("fr", "")]);
        assert_eq!(
            sources(&XkbConfig::default()),
            [("us".to_string(), String::new())]
        );
    }

    #[test]
    fn slider_positions_land_on_steps() {
        assert_eq!(stepped(0.0, &DELAY, 50), 200);
        assert_eq!(stepped(1.0, &DELAY, 50), 1000);
        assert_eq!(stepped(fraction(25, &RATE), &RATE, 5), 25);
    }
}
