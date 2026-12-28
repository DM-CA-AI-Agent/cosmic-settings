//! Screen reader, magnifier, colour filters, pointer, mono sound and the
//! on-screen keyboard.

use cosmic_comp_config::{CosmicCompConfig, ZoomConfig, ZoomMovement};
use cosmic_config::{ConfigGet, CosmicConfigEntry};
use cosmic_gpui::{Button, ButtonKind, CosmicTheme};
use cosmic_osk_config::Config as OskConfig;
use cosmic_settings_config::shortcuts::{self, Action};
use cosmic_settings_daemon_config::CosmicSettingsDaemonConfig;
use cosmic_theme::CosmicPalette;
use futures::StreamExt;
use gpui::prelude::*;
use gpui::{AnyElement, Context, EventEmitter, IntoElement, Render, Task, Window, div, px};
use tokio::sync::mpsc;

use crate::page::PageId;
use crate::pages::appearance;
use crate::ui::{self, Dropdown};

pub use super::Open;

/// The compositor's accessibility protocol, as upstream speaks it.
#[allow(dead_code, clippy::all)]
#[path = "../../../subscriptions/a11y-manager/src/lib.rs"]
mod a11y;

use a11y::{AccessibilityEvent, AccessibilityRequest, ColorFilter};

/// Pointer sizes the slider steps through.
const CURSOR_SIZES: [u32; 5] = [24, 32, 48, 64, 96];
/// Offered in the order of [`ColorFilter`].
const FILTERS: [ColorFilter; 5] = [
    ColorFilter::Greyscale,
    ColorFilter::Deuteranopia,
    ColorFilter::Protanopia,
    ColorFilter::Tritanopia,
    ColorFilter::Unknown,
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Overview,
    Magnifier,
}

/// The stored or default size nearest one of [`CURSOR_SIZES`].
fn notch(size: Option<u32>) -> usize {
    size.and_then(|size| (0..CURSOR_SIZES.len()).min_by_key(|&i| CURSOR_SIZES[i].abs_diff(size)))
        .unwrap_or(0)
}

/// The zoom steps offered, which always include the stored one.
fn increments(stored: u32) -> Vec<u32> {
    let mut steps = vec![25, 50, 100, 150, 200];
    if !steps.contains(&stored) {
        steps.push(stored);
        steps.sort_unstable();
    }
    steps
}

/// Gives each mode's palette its high contrast variant, or takes it away.
fn with_contrast(palette: &CosmicPalette, dark: bool, high: bool) -> CosmicPalette {
    let inner = palette.as_ref().clone();
    match (dark, high) {
        (true, true) => CosmicPalette::HighContrastDark(inner),
        (true, false) => CosmicPalette::Dark(inner),
        (false, true) => CosmicPalette::HighContrastLight(inner),
        (false, false) => CosmicPalette::Light(inner),
    }
}

fn set_high_contrast(high: bool) {
    for dark in [true, false] {
        let mut builder = appearance::load_builder(dark);
        builder.palette = with_contrast(&builder.palette, dark, high);
        if let Err(error) = appearance::save(dark, builder) {
            tracing::error!(error, dark, "failed to save the theme");
        }
    }
}

/// The shortcuts bound to `action`, for showing to the user.
fn bound(action: Action) -> String {
    let Ok(config) = shortcuts::context() else {
        return String::new();
    };
    shortcuts::shortcuts(&config)
        .iter()
        .filter(|(_, bound)| **bound == action)
        .map(|(binding, _)| binding.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

enum Reader {
    /// Whether it is on.
    Is(bool),
}

/// Follows the screen reader switch and applies the user's changes to it.
async fn screen_reader(
    events: mpsc::UnboundedSender<Reader>,
    mut wanted: mpsc::UnboundedReceiver<bool>,
) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    let status = a11y_zbus::StatusProxy::new(&connection).await?;
    let mut changes = status.receive_screen_reader_enabled_changed().await;
    let _ = events.send(Reader::Is(status.screen_reader_enabled().await?));
    loop {
        tokio::select! {
            enabled = wanted.recv() => {
                let Some(enabled) = enabled else { return Ok(()) };
                status.set_is_enabled(enabled).await?;
                status.set_screen_reader_enabled(enabled).await?;
            }
            Some(change) = changes.next() => {
                let _ = events.send(Reader::Is(change.get().await?));
            }
        }
    }
}

pub struct Accessibility {
    view: View,
    comp: Option<cosmic_config::Config>,
    daemon: Option<cosmic_config::Config>,
    osk_config: Option<cosmic_config::Config>,
    osk: OskConfig,
    zoom: ZoomConfig,
    shake_to_find: bool,
    cursor_size: Option<u32>,
    mono: bool,
    zoom_in: String,
    zoom_out: String,
    /// Sends to the compositor while the page is open.
    requests: Option<a11y::Sender>,
    /// The protocol version, once the compositor has offered it.
    version: Option<u32>,
    magnifier: bool,
    inverted: bool,
    filter_on: bool,
    filter: ColorFilter,
    reader: Option<bool>,
    set_reader: mpsc::UnboundedSender<bool>,
    _compositor: Task<()>,
    _reader: Task<()>,
}

impl EventEmitter<Open> for Accessibility {}

impl Accessibility {
    pub fn new(view: View, runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let comp = super::config("com.system76.CosmicComp");
        let stored: CosmicCompConfig = comp
            .as_ref()
            .map(|config| CosmicCompConfig::get_entry(config).unwrap_or_else(|(_, c)| c))
            .unwrap_or_default();
        let zoom = comp
            .as_ref()
            .and_then(|config| config.get("accessibility_zoom").ok())
            .unwrap_or_default();
        let daemon = CosmicSettingsDaemonConfig::config().ok();
        let mono = daemon
            .as_ref()
            .map(|config| {
                CosmicSettingsDaemonConfig::get_entry(config)
                    .unwrap_or_else(|(_, c)| c)
                    .mono_sound
            })
            .unwrap_or_default();
        let osk_config = OskConfig::handler().ok();
        let osk = osk_config
            .as_ref()
            .map(|config| OskConfig::get_entry(config).unwrap_or_else(|(_, c)| c))
            .unwrap_or_default();

        let (requests, compositor) = match a11y::spawn_wayland_connection(1) {
            Ok((requests, mut events)) => {
                let task = cx.spawn(async move |this, cx| {
                    while let Some(event) = events.recv().await {
                        if this.update(cx, |this, cx| this.event(event, cx)).is_err() {
                            break;
                        }
                    }
                });
                (Some(requests), task)
            }
            Err(error) => {
                tracing::warn!(%error, "failed to reach the compositor");
                (None, Task::ready(()))
            }
        };

        let (set_reader, wanted) = mpsc::unbounded_channel();
        let (events, mut reader_events) = mpsc::unbounded_channel();
        runtime.spawn(async move {
            if let Err(error) = screen_reader(events, wanted).await {
                tracing::warn!(%error, "screen reader settings are unavailable");
            }
        });
        let reader = cx.spawn(async move |this, cx| {
            while let Some(Reader::Is(on)) = reader_events.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.reader = Some(on);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            // The connection is gone, so the switch can't be trusted.
            let _ = this.update(cx, |this, cx| {
                this.reader = None;
                cx.notify();
            });
        });

        Self {
            view,
            comp,
            daemon,
            osk_config,
            osk,
            zoom,
            shake_to_find: stored.cursor_shake_to_find,
            cursor_size: stored
                .cursor_size
                .or_else(|| std::env::var("XCURSOR_SIZE").ok()?.parse().ok()),
            mono,
            zoom_in: bound(Action::ZoomIn),
            zoom_out: bound(Action::ZoomOut),
            requests,
            version: None,
            magnifier: false,
            inverted: false,
            filter_on: false,
            filter: ColorFilter::Greyscale,
            reader: None,
            set_reader,
            _compositor: compositor,
            _reader: reader,
        }
    }

    fn event(&mut self, event: AccessibilityEvent, cx: &mut Context<Self>) {
        match event {
            AccessibilityEvent::Bound(version) => self.version = Some(version),
            AccessibilityEvent::Magnifier(on) => self.magnifier = on,
            AccessibilityEvent::ScreenFilter { inverted, filter } => {
                self.inverted = inverted;
                self.filter_on = filter.is_some();
                if let Some(filter) = filter {
                    self.filter = filter;
                }
            }
            AccessibilityEvent::Closed => {
                self.version = None;
                self.filter_on = false;
            }
        }
        cx.notify();
    }

    fn request(&self, request: AccessibilityRequest) {
        if let Some(requests) = &self.requests
            && requests.send(request).is_err()
        {
            tracing::warn!("the compositor connection has closed");
        }
    }

    /// Changes the zoom settings and stores them all.
    fn set_zoom(&mut self, change: impl FnOnce(&mut ZoomConfig), cx: &mut Context<Self>) {
        change(&mut self.zoom);
        super::write(self.comp.as_ref(), "accessibility_zoom", self.zoom);
        cx.notify();
    }

    fn vision(&self, cx: &mut Context<Self>) -> AnyElement {
        let status = match self.version {
            None => fl!("accessibility", "unavailable"),
            Some(_) if self.magnifier => fl!("accessibility", "on"),
            Some(_) => fl!("accessibility", "off"),
        };
        let magnifier = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(ui::value(status))
            .child(
                Button::new("open-magnifier", "›")
                    .kind(ButtonKind::Text)
                    .disabled(self.version.is_none())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Open(PageId::Magnifier)))),
            );

        let reader = match self.reader {
            Some(on) => ui::toggle(
                "screen-reader",
                fl!("accessibility", "screen-reader"),
                None,
                on,
                cx.listener(|this, on: &bool, _, cx| {
                    if this.set_reader.send(*on).is_ok() {
                        this.reader = Some(*on);
                    }
                    cx.notify();
                }),
                cx,
            ),
            None => ui::row(
                fl!("accessibility", "screen-reader"),
                None,
                ui::value(fl!("accessibility", "unavailable")),
            ),
        };

        let mut rows = vec![
            reader,
            ui::row(fl!("magnifier"), None, magnifier),
            ui::toggle(
                "high-contrast",
                fl!("accessibility", "high-contrast"),
                None,
                CosmicTheme::get(cx).is_high_contrast,
                |on, window, _| {
                    set_high_contrast(*on);
                    window.refresh();
                },
                cx,
            ),
        ];

        // Colour changes need version 2 of the protocol.
        if self.version.is_some_and(|version| version >= 2) {
            rows.push(ui::toggle(
                "invert-colors",
                fl!("accessibility", "invert-colors"),
                None,
                self.inverted,
                cx.listener(|this, on: &bool, _, _| {
                    this.request(AccessibilityRequest::ScreenFilter {
                        inverted: *on,
                        filter: Some(ColorFilter::Unknown),
                    });
                }),
                cx,
            ));
            rows.push(ui::toggle(
                "color-filters",
                fl!("accessibility", "color-filters"),
                None,
                self.filter_on,
                cx.listener(|this, on: &bool, _, _| {
                    this.request(AccessibilityRequest::ScreenFilter {
                        inverted: this.inverted,
                        filter: on.then_some(this.filter),
                    });
                }),
                cx,
            ));
        }

        let mut labels = vec![
            fl!("color-filter", "greyscale"),
            fl!("color-filter", "deuteranopia"),
            fl!("color-filter", "protanopia"),
            fl!("color-filter", "tritanopia"),
        ];
        if self.filter == ColorFilter::Unknown {
            labels.push(fl!("color-filter", "unknown"));
        }
        let selected = FILTERS.iter().position(|filter| *filter == self.filter);
        let choose = cx.listener(|this, index: &usize, _, cx| {
            let Some(filter) = FILTERS.get(*index).copied() else {
                return;
            };
            if this.filter_on {
                this.request(AccessibilityRequest::ScreenFilter {
                    inverted: this.inverted,
                    filter: Some(filter),
                });
            } else {
                this.filter = filter;
                cx.notify();
            }
        });
        rows.push(ui::row(
            fl!("color-filter"),
            None,
            Dropdown::new("color-filter", labels, selected, choose),
        ));

        rows.push(ui::toggle(
            "shake-cursor",
            fl!("accessibility", "shake-cursor"),
            Some(fl!("accessibility", "shake-cursor-desc")),
            self.shake_to_find,
            cx.listener(|this, on: &bool, _, cx| {
                this.shake_to_find = *on;
                super::write(this.comp.as_ref(), "cursor_shake_to_find", *on);
                cx.notify();
            }),
            cx,
        ));

        let steps = (CURSOR_SIZES.len() - 1) as f32;
        let at = notch(self.cursor_size);
        let resize = cx.listener(move |this, fraction: &f32, _, cx| {
            let size = CURSOR_SIZES[(fraction.clamp(0.0, 1.0) * steps).round() as usize];
            if this.cursor_size != Some(size) {
                this.cursor_size = Some(size);
                super::write(this.comp.as_ref(), "cursor_size", Some(size));
                cx.notify();
            }
        });
        rows.push(ui::slider(
            "cursor-size",
            fl!("accessibility", "cursor-size"),
            at as f32 / steps,
            CURSOR_SIZES[at].to_string(),
            resize,
        ));

        ui::section(Some(fl!("accessibility", "vision")), rows, cx)
    }

    fn hearing(&self, cx: &mut Context<Self>) -> AnyElement {
        let mono = ui::toggle(
            "mono-sound",
            fl!("hearing", "mono"),
            None,
            self.mono,
            cx.listener(|this, on: &bool, _, cx| {
                this.mono = *on;
                super::write(this.daemon.as_ref(), "mono_sound", *on);
                cx.notify();
            }),
            cx,
        );
        ui::section(Some(fl!("hearing")), [mono], cx)
    }

    fn keyboard(&self, cx: &mut Context<Self>) -> AnyElement {
        let always = ui::toggle(
            "osk-always",
            fl!("on-screen-keyboard", "always-show"),
            None,
            self.osk.always_shown,
            cx.listener(|this, on: &bool, _, cx| {
                this.osk.always_shown = *on;
                super::write(this.osk_config.as_ref(), "always_shown", *on);
                cx.notify();
            }),
            cx,
        );
        let gamepad = ui::toggle(
            "osk-gamepad",
            fl!("on-screen-keyboard", "show-on-gamepad-shortcut"),
            None,
            self.osk.gamepad_shortcut,
            cx.listener(|this, on: &bool, _, cx| {
                this.osk.gamepad_shortcut = *on;
                super::write(this.osk_config.as_ref(), "gamepad_shortcut", *on);
                cx.notify();
            }),
            cx,
        );
        let text = ui::toggle(
            "osk-text",
            fl!("on-screen-keyboard", "show-on-text-input"),
            None,
            self.osk.ime_activation,
            cx.listener(|this, on: &bool, _, cx| {
                this.osk.ime_activation = *on;
                super::write(this.osk_config.as_ref(), "ime_activation", *on);
                cx.notify();
            }),
            cx,
        );
        ui::section(Some(fl!("on-screen-keyboard")), [always, gamepad, text], cx)
    }

    fn magnifier(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let zoom_in = if self.zoom_in.is_empty() {
            "zero".to_string()
        } else {
            self.zoom_in.clone()
        };
        let zoom_out = if self.zoom_out.is_empty() {
            "zero".to_string()
        } else {
            self.zoom_out.clone()
        };
        let controls = fl!(
            "magnifier",
            "controls",
            zoom_in = zoom_in,
            zoom_out = zoom_out
        );

        let switch = match self.version {
            Some(_) => ui::toggle(
                "magnifier",
                fl!("magnifier"),
                Some(controls),
                self.magnifier,
                cx.listener(|this, on: &bool, _, _| {
                    this.request(AccessibilityRequest::Magnifier(*on));
                }),
                cx,
            ),
            None => ui::row(
                fl!("magnifier"),
                Some(controls),
                ui::value(fl!("accessibility", "unavailable")),
            ),
        };

        let steps = increments(self.zoom.increment);
        let labels = steps
            .iter()
            .map(|step| {
                if *step == ZoomConfig::default().increment {
                    format!("{step}% ({})", fl!("default"))
                } else {
                    format!("{step}%")
                }
            })
            .collect();
        let selected = steps.iter().position(|step| *step == self.zoom.increment);
        let choose = cx.listener(move |this, index: &usize, _, cx| {
            if let Some(step) = steps.get(*index).copied() {
                this.set_zoom(|zoom| zoom.increment = step, cx);
            }
        });

        let general = [
            switch,
            ui::toggle(
                "zoom-scroll",
                fl!("magnifier", "scroll_controls"),
                None,
                self.zoom.enable_mouse_zoom_shortcuts,
                cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.set_zoom(|zoom| zoom.enable_mouse_zoom_shortcuts = on, cx);
                }),
                cx,
            ),
            ui::toggle(
                "zoom-overlay",
                fl!("magnifier", "show_overlay"),
                None,
                self.zoom.show_overlay,
                cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.set_zoom(|zoom| zoom.show_overlay = on, cx);
                }),
                cx,
            ),
            ui::row(
                fl!("magnifier", "increment"),
                None,
                Dropdown::new("zoom-increment", labels, selected, choose),
            ),
            ui::toggle(
                "zoom-signin",
                fl!("magnifier", "signin"),
                None,
                self.zoom.start_on_login,
                cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.set_zoom(|zoom| zoom.start_on_login = on, cx);
                }),
                cx,
            ),
        ];

        let movement: Vec<_> = [
            (
                "move-continuous",
                fl!("magnifier", "continuous"),
                ZoomMovement::Continuously,
            ),
            (
                "move-edge",
                fl!("magnifier", "onedge"),
                ZoomMovement::OnEdge,
            ),
            (
                "move-centered",
                fl!("magnifier", "centered"),
                ZoomMovement::Centered,
            ),
        ]
        .into_iter()
        .map(|(id, label, movement)| {
            ui::radio(
                id,
                label,
                self.zoom.view_moves == movement,
                cx.listener(move |this, _: &(), _, cx| {
                    this.set_zoom(|zoom| zoom.view_moves = movement, cx);
                }),
                cx,
            )
        })
        .collect();

        vec![
            ui::section(Some(fl!("magnifier")), general, cx),
            cosmic_gpui::body(fl!("magnifier", "applet")).into_any_element(),
            ui::section(Some(fl!("magnifier", "movement")), movement, cx),
        ]
    }
}

impl Render for Accessibility {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = match self.view {
            View::Overview => vec![self.vision(cx), self.hearing(cx), self.keyboard(cx)],
            View::Magnifier => self.magnifier(cx),
        };
        div().flex().flex_col().gap(px(24.0)).children(sections)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pointer_size_snaps_to_the_nearest_notch() {
        assert_eq!(notch(None), 0);
        assert_eq!(notch(Some(30)), 1);
        assert_eq!(notch(Some(500)), 4);
    }

    #[test]
    fn a_stored_zoom_step_is_always_offered() {
        assert_eq!(increments(50), [25, 50, 100, 150, 200]);
        assert_eq!(increments(75), [25, 50, 75, 100, 150, 200]);
    }

    #[test]
    fn contrast_keeps_the_mode() {
        let light = cosmic_theme::ThemeBuilder::light().palette;
        let high = with_contrast(&light, false, true);
        assert!(matches!(high, CosmicPalette::HighContrastLight(_)));
        assert!(matches!(
            with_contrast(&high, false, false),
            CosmicPalette::Light(_)
        ));
    }
}
