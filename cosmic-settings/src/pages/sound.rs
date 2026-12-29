//! Sound: the default output and input, what each application is playing, and
//! sound card profiles. All of it goes through cosmic-settings-daemon.

mod daemon;

use cosmic_gpui::{Slider, body, icon_button};
use cosmic_settings_sound::audio_client::Event;
use cosmic_settings_sound::model::{Model, Nodes, Playback, Text};
use cosmic_settings_sound::{Message, subscribe};
use futures::StreamExt;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, IntoElement, Render, SharedString, Task, Window, div, px,
};

use crate::ui::{self, Dropdown};
use daemon::Command;

const AUDIO_CONFIG: &str = "com.system76.CosmicAudio";
const AMPLIFICATION_SINK: &str = "amplification_sink";
const AMPLIFICATION_SOURCE: &str = "amplification_source";

pub struct Sound {
    model: Model,
    daemon: futures::channel::mpsc::UnboundedSender<Command>,
    /// Whether volumes may be raised past 100%.
    loud_sink: bool,
    loud_source: bool,
    tasks: [tokio::task::AbortHandle; 2],
    _events: Task<()>,
}

impl Drop for Sound {
    fn drop(&mut self) {
        // The subscription reconnects forever, so it has to be stopped.
        for task in &self.tasks {
            task.abort();
        }
    }
}

fn empty_model() -> Model {
    Model {
        text: Text {
            hd_audio: fl!("sound-hd-audio"),
            usb_audio: fl!("sound-usb-audio"),
        },
        ..Model::default()
    }
}

fn labels(nodes: &Nodes) -> Vec<String> {
    nodes
        .sorted_display
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The node behind a row of an output or input dropdown.
fn node_at(nodes: &Nodes, row: usize) -> Option<u32> {
    let position = *nodes.sorted_index.get(row)?;
    nodes.id.get(usize::from(position)).copied()
}

/// The dropdown row showing a node.
fn row_of(nodes: &Nodes, node: u32) -> Option<usize> {
    let position = nodes.id.iter().position(|id| *id == node)?;
    nodes
        .sorted_index
        .iter()
        .position(|index| usize::from(*index) == position)
}

const SPEAKER: [&str; 2] = ["audio-volume-high-symbolic", "audio-volume-muted-symbolic"];
const MICROPHONE: [&str; 2] = [
    "audio-input-microphone-symbolic",
    "microphone-sensitivity-muted-symbolic",
];

/// What one volume control shows.
struct Level {
    label: SharedString,
    description: Option<String>,
    slider: ElementId,
    button: ElementId,
    /// Icon names for audible and muted.
    icons: [&'static str; 2],
    muted: bool,
    volume: u32,
    max: u32,
}

/// A mute button, the volume in figures and its slider.
fn volume_row(
    level: Level,
    on_mute: impl Fn(&mut Window, &mut App) + 'static,
    on_volume: impl Fn(u32, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let Level {
        label,
        description,
        slider,
        button,
        icons: [on_icon, off_icon],
        muted,
        volume,
        max,
    } = level;
    let (name, fallback) = if muted {
        (off_icon, "✕")
    } else {
        (on_icon, "♪")
    };
    let control = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            icon_button(button, name, fallback, cx)
                .on_click(move |_, window, cx| on_mute(window, cx)),
        )
        .child(ui::value(volume.to_string()).w(px(32.0)))
        .child(div().w(px(220.0)).child(
            Slider::new(slider, volume as f32 / max as f32).on_change(
                move |fraction, window, cx| {
                    on_volume((fraction * max as f32).round() as u32, window, cx);
                },
            ),
        ));
    ui::row(label, description, control)
}

/// Left to right, with the middle as even.
fn balance_row(
    id: impl Into<ElementId>,
    balance: f32,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let control = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(body(fl!("sound-output", "left")))
        .child(
            div()
                .w(px(220.0))
                .child(
                    Slider::new(id, balance / 2.0).on_change(move |fraction, window, cx| {
                        on_change((fraction * 200.0).round() / 100.0, window, cx);
                    }),
                ),
        )
        .child(body(fl!("sound-output", "right")));
    ui::row(fl!("sound-output", "balance"), None, control)
}

impl Sound {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let config = crate::pages::config(AUDIO_CONFIG);
        let read = |key, default| crate::pages::read(config.as_ref(), key, default);
        let (loud_sink, loud_source) = (
            read(AMPLIFICATION_SINK, true),
            read(AMPLIFICATION_SOURCE, false),
        );

        let (sender, mut messages) = futures::channel::mpsc::channel(64);
        let events = runtime.spawn(subscribe(sender, |message| message));
        let (daemon, commands) = futures::channel::mpsc::unbounded();
        let commands = runtime.spawn(daemon::run(commands));
        let listen = cx.spawn(async move |this, cx| {
            while let Some(message) = messages.next().await {
                let updated = this.update(cx, |this, cx| {
                    match message {
                        // A new connection sends everything again.
                        Message::Client(_) => this.model = empty_model(),
                        Message::Subscription(event) => this.model.update(event),
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        });

        Self {
            model: empty_model(),
            daemon,
            loud_sink,
            loud_source,
            tasks: [events.abort_handle(), commands.abort_handle()],
            _events: listen,
        }
    }

    fn send(&mut self, command: Command) {
        if self.daemon.unbounded_send(command).is_err() {
            tracing::error!("the sound task has stopped");
        }
    }

    /// Applies what was just asked for without waiting to hear it back.
    fn expect(&mut self, event: Event, cx: &mut Context<Self>) {
        self.model.update(event);
        cx.notify();
    }

    fn save(&self, key: &str, on: bool) {
        crate::pages::write(crate::pages::config(AUDIO_CONFIG).as_ref(), key, on);
    }

    fn output(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let sink = &self.model.active_sink;
        let (mute, volume) = (this.clone(), this.clone());
        let volume_control = volume_row(
            Level {
                label: fl!("sound-output", "volume").into(),
                description: None,
                slider: "sink-volume".into(),
                button: "sink-mute".into(),
                icons: SPEAKER,
                muted: sink.mute,
                volume: sink.volume,
                max: if self.loud_sink { 150 } else { 100 },
            },
            move |_, cx| mute.update(cx, |this, _| this.send(Command::SinkMuteToggle)),
            move |level, _, cx| {
                volume.update(cx, |this, cx| {
                    this.model.active_sink.volume = level;
                    this.send(Command::SinkVolume(level));
                    cx.notify();
                });
            },
            cx,
        );
        let devices = Dropdown::new(
            "sink",
            labels(&self.model.sinks),
            self.model.sinks.active(),
            cx.listener(|this, row: &usize, _, _| {
                if let Some(node) = node_at(&this.model.sinks, *row) {
                    this.send(Command::Default(node));
                }
            }),
        );
        let balanced = this;
        let balance = balance_row(
            "sink-balance",
            sink.balance.unwrap_or(1.0),
            move |balance, _, cx| {
                balanced.update(cx, |this, cx| {
                    this.model.active_sink.balance = Some(balance);
                    if let Some(node) = this.model.default_sink {
                        this.send(Command::Balance(node, balance));
                    }
                    cx.notify();
                });
            },
        );
        let loud = ui::toggle(
            "amplify-sink",
            fl!("amplification"),
            Some(fl!("amplification", "desc")),
            self.loud_sink,
            cx.listener(|this, on: &bool, _, cx| {
                this.loud_sink = *on;
                this.save(AMPLIFICATION_SINK, *on);
                cx.notify();
            }),
            cx,
        );
        ui::section(
            Some(fl!("sound-output")),
            [
                volume_control,
                ui::row(fl!("sound-output", "device"), None, devices),
                balance,
                loud,
            ],
            cx,
        )
    }

    fn input(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let source = &self.model.active_source;
        let (mute, volume) = (this.clone(), this);
        let volume_control = volume_row(
            Level {
                label: fl!("sound-input", "volume").into(),
                description: None,
                slider: "source-volume".into(),
                button: "source-mute".into(),
                icons: MICROPHONE,
                muted: source.mute,
                volume: source.volume,
                max: if self.loud_source { 150 } else { 100 },
            },
            move |_, cx| mute.update(cx, |this, _| this.send(Command::SourceMuteToggle)),
            move |level, _, cx| {
                volume.update(cx, |this, cx| {
                    this.model.active_source.volume = level;
                    this.send(Command::SourceVolume(level));
                    cx.notify();
                });
            },
            cx,
        );
        let devices = Dropdown::new(
            "source",
            labels(&self.model.sources),
            self.model.sources.active(),
            cx.listener(|this, row: &usize, _, _| {
                if let Some(node) = node_at(&this.model.sources, *row) {
                    this.send(Command::Default(node));
                }
            }),
        );
        let loud = ui::toggle(
            "amplify-source",
            fl!("amplification"),
            Some(fl!("amplification", "desc")),
            self.loud_source,
            cx.listener(|this, on: &bool, _, cx| {
                this.loud_source = *on;
                this.save(AMPLIFICATION_SOURCE, *on);
                cx.notify();
            }),
            cx,
        );
        ui::section(
            Some(fl!("sound-input")),
            [
                volume_control,
                ui::row(fl!("sound-input", "device"), None, devices),
                loud,
            ],
            cx,
        )
    }

    fn application(&self, playback: &Playback, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let node = playback.id;
        let muted = playback.mute;
        let (mute, volume, balance) = (this.clone(), this.clone(), this);
        let volume_control = volume_row(
            Level {
                label: playback.name().to_string().into(),
                description: playback.description().map(str::to_string),
                slider: ("volume", node as usize).into(),
                button: ("mute", node as usize).into(),
                icons: SPEAKER,
                muted,
                volume: playback.volume,
                max: if self.loud_sink { 150 } else { 100 },
            },
            move |_, cx| {
                mute.update(cx, |this, cx| {
                    this.expect(Event::NodeMute(node, !muted), cx);
                    this.send(Command::NodeMute(node, !muted));
                });
            },
            move |level, _, cx| {
                volume.update(cx, |this, cx| {
                    if let Some(playback) = this.model.playback.iter_mut().find(|p| p.id == node) {
                        playback.volume = level;
                    }
                    this.send(Command::NodeVolume(node, level));
                    cx.notify();
                });
            },
            cx,
        );
        let selected = playback
            .selected_sink(self.model.default_sink)
            .and_then(|sink| row_of(&self.model.sinks, sink));
        let devices = Dropdown::new(
            format!("playback-sink-{node}"),
            labels(&self.model.sinks),
            selected,
            cx.listener(move |this, row: &usize, _, cx| {
                if let Some(sink) = node_at(&this.model.sinks, *row) {
                    this.expect(Event::PlaybackTarget(node, Some(sink)), cx);
                    this.send(Command::PlaybackSink(node, sink));
                }
            }),
        );
        let balance_control = balance_row(
            ("balance", node as usize),
            playback.balance.unwrap_or(1.0),
            move |value, _, cx| {
                balance.update(cx, |this, cx| {
                    if let Some(playback) = this.model.playback.iter_mut().find(|p| p.id == node) {
                        playback.balance = Some(value);
                    }
                    this.send(Command::Balance(node, value));
                    cx.notify();
                });
            },
        );
        let rows = [
            volume_control,
            ui::row(fl!("sound-output", "device"), None, devices),
            balance_control,
        ];
        ui::section(None, rows, cx)
    }

    fn profiles(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.model
            .device_profile_dropdowns
            .iter()
            .map(|(device, name, active, indexes, descriptions)| {
                let (device, indexes) = (*device, indexes.clone());
                let dropdown = Dropdown::new(
                    format!("profile-{device}"),
                    descriptions.clone(),
                    *active,
                    cx.listener(move |this, row: &usize, _, _| {
                        if let Some(&profile) = indexes.get(*row) {
                            this.send(Command::Profile(device, profile));
                        }
                    }),
                );
                ui::row(name.clone(), None, dropdown)
            })
            .collect()
    }
}

impl Render for Sound {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(24.0)).child(self.output(cx));
        // Without a microphone there is nothing to set.
        if !self.model.sources.id.is_empty() {
            page = page.child(self.input(cx));
        }
        let mut applications = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(cosmic_gpui::heading(fl!("sound-applications")));
        if self.model.playback.is_empty() {
            let none = body(fl!("sound-applications", "none")).into_any_element();
            applications = applications.child(ui::section(None, [none], cx));
        }
        for playback in self.model.playback.clone() {
            applications = applications.child(self.application(&playback, cx));
        }
        page = page.child(applications);
        let profiles = self.profiles(cx);
        if !profiles.is_empty() {
            page = page.child(ui::section(
                Some(fl!("sound-device-profiles")),
                profiles,
                cx,
            ));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_rows_and_nodes_match_after_sorting() {
        let mut nodes = Nodes::default();
        nodes.id = vec![10, 20];
        nodes.display = vec!["Speakers".into(), "Headset".into()];
        nodes.dropdown_sort();
        assert_eq!(labels(&nodes), ["Headset", "Speakers"]);
        assert_eq!(node_at(&nodes, 0), Some(20));
        assert_eq!(row_of(&nodes, 10), Some(1));
        assert_eq!(node_at(&nodes, 2), None);
    }
}
