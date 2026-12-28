//! Bluetooth: the switch, paired and nearby devices, and pairing. The computer
//! is discoverable only while this page is open.

mod model;
mod service;

use std::sync::Arc;
use std::time::Duration;

use cosmic_bluez_zbus::agent1::Message as Request;
use cosmic_gpui::{
    Button, ButtonKind, TextInput, TextInputEvent, body, heading, icon_button, lookup_icon,
};
use cosmic_settings_bluetooth_subscription::{
    self as bluez, Active, Device, Event, agent, subscription,
};
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt, SinkExt, StreamExt};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, Render, Subscription, Task, Window, div,
    px,
};
use zbus::OwnedObjectPath;

use crate::ui;
use model::Model;

/// BlueZ allows names up to 248 bytes.
const ALIAS_BYTES: usize = 248;

/// A question or notice from a pairing in progress.
enum Dialog {
    /// Both sides show a number; does it match?
    Confirm {
        device: String,
        passkey: u32,
        response: oneshot::Sender<bool>,
    },
    /// A device wants to pair with no number to compare.
    Authorize {
        device: String,
        response: oneshot::Sender<bool>,
    },
    /// A number to type on the device.
    Passkey {
        device: String,
        passkey: u32,
        entered: u16,
    },
    Pin {
        device: String,
        pin: String,
    },
}

struct Rename {
    path: OwnedObjectPath,
    name: Entity<TextInput>,
    _submit: Subscription,
}

pub struct Bluetooth {
    runtime: tokio::runtime::Handle,
    connection: Option<zbus::Connection>,
    model: Model,
    /// Set when bluetoothd can't be reached.
    service: Option<service::State>,
    dialog: Option<Dialog>,
    rename: Option<Rename>,
    /// The device whose menu is open.
    menu: Option<OwnedObjectPath>,
    watchers: Option<tokio::task::AbortHandle>,
    _events: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// Stops scanning and being visible, and gives up being the pairing agent.
async fn leave(connection: zbus::Connection, adapters: Vec<OwnedObjectPath>) {
    for path in adapters {
        bluez::stop_discovery(connection.clone(), path.clone()).await;
        bluez::set_visible(connection.clone(), path, false).await;
    }
    if let Err(why) = agent::unregister(connection).await {
        tracing::debug!("failed to unregister the agent: {why}");
    }
}

impl Bluetooth {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let released = cx.on_release(|this, _| {
            if let Some(cleanup) = this.cleanup() {
                drop(cleanup);
            }
        });
        let quit = cx.on_app_quit(|this, _| {
            let cleanup = this.cleanup();
            async move {
                if let Some(cleanup) = cleanup {
                    let _ = cleanup.await;
                }
            }
        });
        let mut this = Self {
            runtime,
            connection: None,
            model: Model::default(),
            service: None,
            dialog: None,
            rename: None,
            menu: None,
            watchers: None,
            _events: Task::ready(()),
            _subscriptions: [released, quit],
        };
        this.connect(cx);
        this
    }

    /// Stops watching and tidies up bluetoothd, once.
    fn cleanup(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        if let Some(watchers) = self.watchers.take() {
            watchers.abort();
        }
        let connection = self.connection.take()?;
        let adapters = self.model.adapters.keys().cloned().collect();
        Some(self.runtime.spawn(leave(connection, adapters)))
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let (mut sender, mut events) = mpsc::channel(16);
        let (connected, connection) = oneshot::channel();
        let watchers = self.runtime.spawn(async move {
            let connection = match zbus::Connection::system().await {
                Ok(connection) => connection,
                Err(why) => {
                    let _ = sender.send(Event::DBusError(why)).await;
                    return;
                }
            };
            let _ = connected.send(connection.clone());
            let watch = subscription::watch(connection.clone(), sender.clone());
            let agent = agent::watch(connection, sender);
            // The agent fails when bluetoothd is away; keep watching for it.
            futures::future::join(
                watch,
                agent.map(|result| {
                    if let Err(why) = result {
                        tracing::warn!("the pairing agent stopped: {why}");
                    }
                }),
            )
            .await;
        });
        self.watchers = Some(watchers.abort_handle());
        self._events = cx.spawn(async move |this, cx| {
            let connection = connection.await.ok();
            if this
                .update(cx, |this, _| this.connection = connection)
                .is_err()
            {
                return;
            }
            while let Some(event) = events.next().await {
                if this.update(cx, |this, cx| this.event(event, cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn name_of(&self, path: &OwnedObjectPath) -> String {
        self.model
            .devices
            .get(path)
            .map_or_else(|| path.to_string(), |d| d.alias_or_addr().to_string())
    }

    fn event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Agent(request) => {
                if let Some(request) = Arc::into_inner(request) {
                    self.request(request, cx);
                }
            }
            Event::DBusServiceUnknown | Event::NameHasNoOwner => self.find_service(cx),
            Event::DBusError(why) => tracing::error!("bluetooth: {why}"),
            Event::UpdatedDevice(path, updates) => {
                // BlueZ doesn't always cancel a passkey once pairing is done.
                if model::paired(&updates)
                    && matches!(
                        self.dialog,
                        Some(Dialog::Passkey { .. } | Dialog::Pin { .. })
                    )
                {
                    self.dialog = None;
                }
                self.model.apply(Event::UpdatedDevice(path, updates));
            }
            event => {
                if matches!(event, Event::SetAdapters(_) | Event::AddedAdapter(..)) {
                    self.service = None;
                }
                self.model.apply(event);
                self.scan(cx);
            }
        }
        cx.notify();
    }

    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::RequestConfirmation {
                device,
                passkey,
                response,
            } => {
                self.dialog = Some(Dialog::Confirm {
                    device: self.name_of(&device),
                    passkey,
                    response,
                });
            }
            // Accepting without asking would let anything nearby pair.
            Request::RequestAuthorization { device, response } => {
                self.dialog = Some(Dialog::Authorize {
                    device: self.name_of(&device),
                    response,
                });
            }
            Request::DisplayPasskey {
                device,
                passkey,
                entered,
            } => {
                self.dialog = Some(Dialog::Passkey {
                    device: self.name_of(&device),
                    passkey,
                    entered,
                });
            }
            Request::DisplayPinCode { device, pincode } => {
                self.dialog = Some(Dialog::Pin {
                    device: self.name_of(&device),
                    pin: pincode,
                });
            }
            Request::RequestPasskey { response, .. } => {
                let _ = response.send(None);
            }
            Request::RequestPinCode { response, .. } => {
                let _ = response.send(None);
            }
            Request::Cancel => self.dialog = None,
            // Only devices already paired may use a service.
            Request::AuthorizeService {
                device, response, ..
            } => {
                if let Some(connection) = self.connection.clone() {
                    self.runtime.spawn(async move {
                        let _ = response.send(bluez::is_paired(connection, device).await);
                    });
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn find_service(&mut self, cx: &mut Context<Self>) {
        let state = self.runtime.spawn(service::state());
        cx.spawn(async move |this, cx| {
            if let Ok(state) = state.await {
                let _ = this.update(cx, |this, cx| {
                    this.service = Some(state);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_service(&mut self, enable: bool, cx: &mut Context<Self>) {
        let started = self.runtime.spawn(async move {
            service::start(enable).await;
            tokio::time::sleep(Duration::from_secs(3)).await;
        });
        cx.spawn(async move |this, cx| {
            let _ = started.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(watchers) = this.watchers.take() {
                    watchers.abort();
                }
                this.service = None;
                this.connect(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs a BlueZ call and takes in what it reports.
    fn call<F>(&mut self, call: impl FnOnce(zbus::Connection) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Event> + Send + 'static,
    {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        let task = self.runtime.spawn(call(connection));
        cx.spawn(async move |this, cx| {
            if let Ok(event) = task.await {
                let _ = this.update(cx, |this, cx| this.event(event, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// Looks for devices, and lets them find us, on the chosen adapter.
    fn scan(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.model.selected.clone() else {
            return;
        };
        let Some(adapter) = self.model.adapters.get_mut(&path) else {
            return;
        };
        if adapter.enabled != Active::Enabled || adapter.scanning != Active::Disabled {
            return;
        }
        adapter.scanning = Active::Enabling;
        self.call(
            |connection| async move {
                let discovery = bluez::start_discovery(connection.clone(), path.clone()).await;
                let visibility = bluez::set_visible(connection, path, true).await;
                if matches!(discovery, Event::Ok) {
                    visibility
                } else {
                    discovery
                }
            },
            cx,
        );
    }

    fn set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        let paths: Vec<_> = match &self.model.selected {
            Some(path) => vec![path.clone()],
            None => self.model.adapters.keys().cloned().collect(),
        };
        for path in paths {
            if let Some(adapter) = self.model.adapters.get_mut(&path) {
                adapter.enabled = if on {
                    Active::Enabling
                } else {
                    Active::Disabling
                };
            }
            self.call(
                |connection| bluez::change_adapter_status(connection, path, on),
                cx,
            );
        }
    }

    fn set_device(&mut self, path: OwnedObjectPath, state: Active) {
        self.menu = None;
        if let Some(device) = self.model.devices.get_mut(&path) {
            device.enabled = state;
        }
    }

    fn start_rename(&mut self, path: OwnedObjectPath, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let current = self.name_of(&path);
        let name = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(&current, cx);
            input
        });
        let submit = cx.subscribe(&name, |this, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Submitted) {
                this.finish_rename(cx);
            } else {
                cx.notify();
            }
        });
        window.focus(&name.focus_handle(cx), cx);
        self.rename = Some(Rename {
            path,
            name,
            _submit: submit,
        });
        cx.notify();
    }

    fn finish_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = &self.rename else {
            return;
        };
        let name = rename.name.read(cx).text().trim().to_string();
        if name.is_empty() || name.len() > ALIAS_BYTES {
            return;
        }
        let path = rename.path.clone();
        self.rename = None;
        self.call(
            |connection| bluez::rename_device(connection, path, name),
            cx,
        );
    }

    fn answer(&mut self, accept: bool, cx: &mut Context<Self>) {
        if let Some(Dialog::Confirm { response, .. } | Dialog::Authorize { response, .. }) =
            self.dialog.take()
        {
            let _ = response.send(accept);
        }
        cx.notify();
    }

    fn dialog(&self, dialog: &Dialog, cx: &mut Context<Self>) -> AnyElement {
        let (title, description, number, question) = match dialog {
            Dialog::Confirm {
                device, passkey, ..
            } => (
                fl!("bluetooth-confirm-pin"),
                fl!(
                    "bluetooth-confirm-pin",
                    "description",
                    device = device.as_str()
                ),
                Some(format!("{passkey:06}")),
                true,
            ),
            Dialog::Authorize { device, .. } => (
                fl!("bluetooth-authorize"),
                fl!(
                    "bluetooth-authorize",
                    "description",
                    device = device.as_str()
                ),
                None,
                true,
            ),
            Dialog::Passkey {
                device,
                passkey,
                entered,
            } => {
                let mut number = format!("{passkey:06}");
                // Few keyboards report what has been typed so far.
                if *entered > 0 {
                    number = format!("{number}  ({entered}/6)");
                }
                (
                    fl!("bluetooth-display-passkey"),
                    fl!(
                        "bluetooth-display-passkey",
                        "description",
                        device = device.as_str()
                    ),
                    Some(number),
                    false,
                )
            }
            Dialog::Pin { device, pin } => (
                fl!("bluetooth-display-pin"),
                fl!(
                    "bluetooth-display-pin",
                    "description",
                    device = device.as_str()
                ),
                Some(pin.clone()),
                false,
            ),
        };
        let mut buttons = div().flex().justify_end().gap(px(8.0)).child(
            Button::new("pair-cancel", fl!("cancel"))
                .on_click(cx.listener(|this, _, _, cx| this.answer(false, cx))),
        );
        if question {
            buttons = buttons.child(
                Button::new("pair-confirm", fl!("confirm"))
                    .kind(ButtonKind::Suggested)
                    .on_click(cx.listener(|this, _, _, cx| this.answer(true, cx))),
            );
        }
        let mut rows = vec![body(description).into_any_element()];
        rows.extend(number.map(|number| {
            div()
                .flex()
                .justify_center()
                .child(heading(number))
                .into_any_element()
        }));
        rows.push(buttons.into_any_element());
        ui::section(Some(title), rows, cx)
    }

    fn rename_card(&self, rename: &Rename, cx: &mut Context<Self>) -> AnyElement {
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(
                Button::new("rename-cancel", fl!("cancel")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.rename = None;
                        cx.notify();
                    },
                )),
            )
            .child(
                Button::new("rename-confirm", fl!("rename"))
                    .kind(ButtonKind::Suggested)
                    .on_click(cx.listener(|this, _, _, cx| this.finish_rename(cx))),
            );
        ui::section(
            Some(fl!("bluetooth-rename-device")),
            [
                rename.name.clone().into_any_element(),
                buttons.into_any_element(),
            ],
            cx,
        )
    }

    /// The status, connect button and menu at the right of a device's row.
    fn controls(
        &self,
        index: usize,
        path: &OwnedObjectPath,
        device: &Device,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut controls = div().flex().items_center().gap(px(8.0));
        controls = match device.enabled {
            Active::Enabled if device.paired => {
                controls.child(ui::value(fl!("bluetooth", "connected")))
            }
            Active::Enabled | Active::Enabling => {
                controls.child(ui::value(fl!("bluetooth", "connecting")))
            }
            Active::Disabling => controls.child(ui::value(fl!("bluetooth", "disconnecting"))),
            Active::Disabled => {
                let path = path.clone();
                controls.child(
                    Button::new(("connect", index), fl!("bluetooth", "connect"))
                        .kind(ButtonKind::Text)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_device(path.clone(), Active::Enabling);
                            let path = path.clone();
                            this.call(|connection| bluez::connect_device(connection, path), cx);
                        })),
                )
            }
        };
        if !(device.paired || device.is_connected()) {
            return controls;
        }
        let path = path.clone();
        controls.child(
            icon_button(("menu", index), "view-more-symbolic", "⋮", cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    let open = this.menu.as_ref() == Some(&path);
                    this.menu = (!open).then(|| path.clone());
                    cx.notify();
                },
            )),
        )
    }

    /// Disconnect, rename and forget, shown under the device while open.
    fn actions(
        &self,
        path: &OwnedObjectPath,
        device: &Device,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut actions = div().flex().justify_end().gap(px(8.0));
        if device.is_connected() {
            let path = path.clone();
            actions = actions.child(
                Button::new("disconnect", fl!("bluetooth", "disconnect")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.set_device(path.clone(), Active::Disabling);
                        let path = path.clone();
                        this.call(|connection| bluez::disconnect_device(connection, path), cx);
                    },
                )),
            );
        }
        let renamed = path.clone();
        actions = actions.child(Button::new("rename", fl!("rename")).on_click(
            cx.listener(move |this, _, window, cx| this.start_rename(renamed.clone(), window, cx)),
        ));
        if device.paired {
            let path = path.clone();
            actions = actions.child(
                Button::new("forget", fl!("bluetooth", "forget"))
                    .kind(ButtonKind::Destructive)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_device(path.clone(), Active::Disabling);
                        let path = path.clone();
                        this.call(|connection| bluez::forget_device(connection, path), cx);
                    })),
            );
        }
        actions.into_any_element()
    }

    fn devices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let [known, nearby] = self.model.listed();
        let known = owned(known);
        let nearby = owned(nearby);
        let mut index = 0;
        let mut sections = Vec::new();
        for (title, devices) in [
            (fl!("bluetooth-paired"), known),
            (fl!("bluetooth-available"), nearby),
        ] {
            if devices.is_empty() {
                continue;
            }
            let mut rows = Vec::new();
            for (path, device) in devices {
                index += 1;
                let icon = lookup_icon(device.icon).map(|file| {
                    let color =
                        cosmic_gpui::rgba(cosmic_gpui::CosmicTheme::get(cx).background(false).on);
                    cosmic_gpui::icon(file, px(16.0), color)
                });
                let battery = device
                    .battery
                    .as_deref()
                    .map(|charge| fl!("bluetooth-paired", "battery", percentage = charge));
                let controls = self.controls(index, &path, &device, cx);
                let row = ui::row(device.alias_or_addr().to_string(), battery, controls);
                let mut entry = div().flex().flex_col().gap(px(8.0)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .children(icon)
                        .child(div().flex_1().child(row)),
                );
                if self.menu.as_ref() == Some(&path) {
                    entry = entry.child(self.actions(&path, &device, cx));
                }
                rows.push(entry.into_any_element());
            }
            sections.push(ui::section(Some(title), rows, cx));
        }
        sections
    }

    fn adapters(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut adapters: Vec<_> = self.model.adapters.iter().collect();
        adapters.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        let rows: Vec<_> = adapters
            .into_iter()
            .enumerate()
            .map(|(index, (path, adapter))| {
                let chosen = path.clone();
                let connected = self
                    .model
                    .has_connection(path)
                    .then(|| fl!("bluetooth", "connected"));
                let open = Button::new(("adapter", index), "›")
                    .kind(ButtonKind::Text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.selected = Some(chosen.clone());
                        this.scan(cx);
                        cx.notify();
                    }));
                ui::row(adapter.alias.clone(), connected, open)
            })
            .collect();
        ui::section(Some(fl!("bluetooth-adapters")), rows, cx)
    }

    fn unavailable(&self, state: service::State, cx: &mut Context<Self>) -> AnyElement {
        let row = match state {
            service::State::Missing => body(fl!("bluetooth", "unknown")).into_any_element(),
            service::State::Disabled => ui::row(
                fl!("bluetooth", "disabled"),
                None,
                Button::new("enable-service", fl!("enable"))
                    .kind(ButtonKind::Suggested)
                    .on_click(cx.listener(|this, _, _, cx| this.start_service(true, cx))),
            ),
            service::State::Inactive => ui::row(
                fl!("bluetooth", "inactive"),
                None,
                Button::new("start-service", fl!("activate"))
                    .kind(ButtonKind::Suggested)
                    .on_click(cx.listener(|this, _, _, cx| this.start_service(false, cx))),
            ),
        };
        ui::section(None, [row], cx)
    }
}

fn owned(devices: Vec<(&OwnedObjectPath, &Device)>) -> Vec<(OwnedObjectPath, Device)> {
    devices
        .into_iter()
        .map(|(path, device)| (path.clone(), device.clone()))
        .collect()
}

impl Render for Bluetooth {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(24.0));
        if let Some(state) = self.service {
            return page.child(self.unavailable(state, cx));
        }
        if let Some(dialog) = &self.dialog {
            page = page.child(self.dialog(dialog, cx));
        }
        if let Some(rename) = &self.rename {
            page = page.child(self.rename_card(rename, cx));
        }
        let choosing = self.model.adapters.len() > 1 && self.model.selected.is_none();
        let enabled = self.model.enabled();
        let visible_as: Vec<_> = match self.model.adapter() {
            Some(adapter) => vec![format!("“{}”", adapter.alias)],
            None => self
                .model
                .adapters
                .values()
                .map(|a| format!("“{}”", a.alias))
                .collect(),
        };
        let status = enabled.then(|| fl!("bluetooth", "status", aliases = visible_as.join(", ")));
        let toggle = ui::toggle(
            "bluetooth",
            fl!("bluetooth"),
            status,
            enabled,
            cx.listener(|this, on: &bool, _, cx| this.set_enabled(*on, cx)),
            cx,
        );
        if self.model.adapters.len() > 1 && !choosing {
            page = page.child(
                div().flex().child(
                    Button::new("all-adapters", format!("‹ {}", fl!("bluetooth-adapters")))
                        .kind(ButtonKind::Text)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.selected = None;
                            this.menu = None;
                            cx.notify();
                        })),
                ),
            );
        }
        page = page.child(ui::section(None, [toggle], cx));
        if choosing {
            page = page.child(self.adapters(cx));
        } else if enabled {
            page = page.children(self.devices(cx));
        }
        page
    }
}
