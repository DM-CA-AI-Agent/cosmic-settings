use std::sync::Arc;

use cosmic_gpui::{
    Button, ButtonKind, CosmicTheme, body, heading, icon, icon_button, lookup_icon, rgba,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, IntoElement, Render, Rgba, Window, black, canvas, div, fill, point,
    px, size, white,
};

use super::backend::available_wifi::{AccessPoint, NetworkType};
use super::backend::current_networks::ActiveConnectionInfo;
use super::backend::devices::{DeviceState, DeviceType};
use super::backend::{NetworkManagerState, Request};
use super::model::{self, is_connected, state_label, wifi_icon};
use super::{Dialog, Network, Open, Target, View};
use crate::page::PageId;
use crate::ui;

/// Networks listed before a search box appears.
const SEARCH_FROM: usize = 15;

fn named_icon(name: &str, color: Rgba) -> impl IntoElement {
    div()
        .size(px(16.0))
        .flex_none()
        .children(lookup_icon(name).map(|path| icon(path, px(16.0), color)))
}

/// A list entry: icons and a name on the left, controls on the right.
fn entry(
    icons: Vec<&'static str>,
    name: String,
    controls: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let color = rgba(CosmicTheme::get(cx).background(false).on);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .min_h(px(32.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .children(icons.into_iter().map(|name| named_icon(name, color)))
                .child(body(name)),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .child(controls),
        )
        .into_any_element()
}

fn centered(text: String) -> AnyElement {
    div()
        .flex()
        .justify_center()
        .child(body(text).opacity(0.7))
        .into_any_element()
}

fn qr_code(code: Arc<qrcode::QrCode>) -> impl IntoElement {
    const CELL: f32 = 5.0;
    // Readers need a light margin of four modules around the code.
    const MARGIN: usize = 4;
    let side = px((code.width() + 2 * MARGIN) as f32 * CELL);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            window.paint_quad(fill(bounds, white()));
            let width = code.width();
            for (index, color) in code.to_colors().into_iter().enumerate() {
                if color != qrcode::Color::Dark {
                    continue;
                }
                let (x, y) = (index % width + MARGIN, index / width + MARGIN);
                let origin = bounds.origin + point(px(x as f32 * CELL), px(y as f32 * CELL));
                window.paint_quad(fill(
                    gpui::Bounds::new(origin, size(px(CELL), px(CELL))),
                    black(),
                ));
            }
        },
    )
    .size(side)
    .flex_none()
}

impl Network {
    /// The "…" button of an entry and, below it, the menu it opens.
    fn more(&self, key: &str, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu.as_deref() == Some(key);
        let key = key.to_string();
        icon_button(format!("more-{key}"), "view-more-symbolic", "⋯", cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = (!open).then(|| key.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    fn menu_row(&self, buttons: Vec<AnyElement>) -> AnyElement {
        div()
            .flex()
            .justify_end()
            .flex_wrap()
            .gap(px(8.0))
            .children(buttons)
            .into_any_element()
    }

    fn menu_button(
        &self,
        id: String,
        label: String,
        kind: ButtonKind,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        Button::new(id, label)
            .kind(kind)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                action(this, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn dialog_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let (title, text, fields, primary): (String, Option<String>, Vec<AnyElement>, _) =
            match dialog {
                Dialog::Password(asked) => {
                    let text = asked.note.clone().unwrap_or_else(|| match asked.target {
                        Target::Wifi { .. } => fl!("auth-dialog", "wifi-description"),
                        Target::Vpn { .. } => fl!("auth-dialog", "vpn-description"),
                    });
                    let text = match &asked.target {
                        Target::Wifi { ssid, .. } => format!("{ssid}: {text}"),
                        Target::Vpn { .. } => text,
                    };
                    let shown = asked.password.read(cx).is_revealed();
                    let password = asked.password.clone();
                    let reveal = icon_button(
                        "reveal",
                        if shown {
                            "view-conceal-symbolic"
                        } else {
                            "view-reveal-symbolic"
                        },
                        "👁",
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        password.update(cx, |input, cx| input.set_revealed(!shown, cx));
                    });
                    let mut fields: Vec<AnyElement> = asked
                        .identity
                        .iter()
                        .map(|input| input.clone().into_any_element())
                        .collect();
                    fields.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().child(asked.password.clone()))
                            .child(reveal)
                            .into_any_element(),
                    );
                    let connect = Button::new("dialog-connect", fl!("connect"))
                        .kind(ButtonKind::Suggested)
                        .on_click(cx.listener(|this, _, _, cx| this.submit_password(cx)));
                    (fl!("auth-dialog"), Some(text), fields, Some(connect))
                }
                Dialog::ForgetWifi(ssid) => {
                    let ssid = ssid.clone();
                    let forget = Button::new("dialog-forget", fl!("forget"))
                        .kind(ButtonKind::Destructive)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dialog = None;
                            this.send(Request::Forget(ssid.clone()));
                            cx.notify();
                        }));
                    (
                        fl!("forget-dialog"),
                        Some(fl!("forget-dialog", "description")),
                        Vec::new(),
                        Some(forget),
                    )
                }
                Dialog::Remove(uuid) => {
                    let uuid = uuid.clone();
                    let remove = Button::new("dialog-remove", fl!("remove"))
                        .kind(ButtonKind::Destructive)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dialog = None;
                            this.send(Request::Remove(uuid.clone()));
                            cx.notify();
                        }));
                    let text = if self.view == View::Vpn {
                        fl!("remove-connection-dialog", "vpn-description")
                    } else {
                        fl!("remove-connection-dialog", "wired-description")
                    };
                    (
                        fl!("remove-connection-dialog"),
                        Some(text),
                        Vec::new(),
                        Some(remove),
                    )
                }
                Dialog::WireGuard { name, .. } => {
                    let add = Button::new("dialog-add", fl!("connect"))
                        .kind(ButtonKind::Suggested)
                        .on_click(cx.listener(|this, _, _, cx| this.add_wireguard(cx)));
                    (
                        fl!("wireguard-dialog"),
                        Some(fl!("wireguard-dialog", "description")),
                        vec![name.clone().into_any_element()],
                        Some(add),
                    )
                }
                Dialog::Error(title, why) => (title.clone(), Some(why.clone()), Vec::new(), None),
            };
        let dismiss = Button::new(
            "dialog-cancel",
            if primary.is_some() {
                fl!("cancel")
            } else {
                fl!("ok")
            },
        )
        .on_click(cx.listener(|this, _, _, cx| this.cancel_dialog(cx)));
        Some(
            cosmic_gpui::card(cx)
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(heading(title))
                .children(text.map(body))
                .children(fields)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(dismiss)
                        .children(primary),
                )
                .into_any_element(),
        )
    }

    fn share_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let share = self.share.as_ref()?;
        let code = match &share.code {
            Some(code) => qr_code(code.clone()).into_any_element(),
            None => body(fl!("qr-code-unavailable")).into_any_element(),
        };
        let close =
            Button::new("share-close", fl!("ok")).on_click(cx.listener(|this, _, _, cx| {
                this.share = None;
                cx.notify();
            }));
        let mut rows = vec![ui::row(
            fl!("network-name"),
            None,
            ui::value(share.ssid.to_string()),
        )];
        if let Some(password) = &share.password {
            rows.push(ui::row(
                fl!("password"),
                None,
                ui::value(password.unsecure().to_string()),
            ));
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(div().flex().justify_center().child(code))
                .child(centered(fl!("scan-to-connect-description")))
                .child(ui::section(Some(fl!("share")), rows, cx))
                .child(div().flex().justify_end().child(close))
                .into_any_element(),
        )
    }

    fn overview(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count = |kind| {
            self.devices
                .iter()
                .filter(|d| d.device_type == kind)
                .count()
        };
        let link = |id: String,
                    icons: &'static str,
                    name: String,
                    status: String,
                    page: PageId,
                    cx: &mut Context<Self>| {
            let open = Button::new(id, format!("{status}  ›"))
                .kind(ButtonKind::Text)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Open(page))));
            entry(vec![icons], name, open, cx)
        };
        let mut rows = Vec::new();
        for (kind, page, icons) in [
            (
                DeviceType::Wifi,
                PageId::Wireless,
                "preferences-wireless-symbolic",
            ),
            (
                DeviceType::Ethernet,
                PageId::Wired,
                "preferences-wired-symbolic",
            ),
        ] {
            let several = count(kind) > 1;
            for device in self.devices.iter().filter(|d| d.device_type == kind) {
                let id = device.interface.as_str();
                let wired = kind == DeviceType::Ethernet;
                let name = match (wired, several) {
                    (true, true) => fl!("wired", "adapter", id = id),
                    (true, false) => fl!("wired"),
                    (false, true) => fl!("wifi", "adapter", id = id),
                    (false, false) => fl!("wifi"),
                };
                rows.push(link(
                    format!("open-{id}"),
                    icons,
                    name,
                    state_label(device.state, wired),
                    page,
                    cx,
                ));
            }
        }
        rows.push(link(
            "open-vpn".to_string(),
            "preferences-vpn-symbolic",
            fl!("vpn"),
            String::new(),
            PageId::Vpn,
            cx,
        ));
        vec![ui::section(None, rows, cx)]
    }

    fn wifi_entry(
        &self,
        network: &AccessPoint,
        state: &NetworkManagerState,
        saved: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let ssid = network.ssid.clone();
        let connected = is_connected(state, &ssid);
        let connect = if connected {
            body(fl!("connected")).into_any_element()
        } else if self.connecting.contains(&ssid) {
            body(fl!("connecting")).into_any_element()
        } else {
            let ssid = ssid.clone();
            Button::new(format!("connect-{ssid}"), fl!("connect"))
                .kind(ButtonKind::Text)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.connect_wifi(ssid.clone(), saved, cx);
                }))
                .into_any_element()
        };
        let mut icons = vec![wifi_icon(network.strength)];
        if network.network_type != NetworkType::Open {
            icons.push("connection-secure-symbolic");
        }
        let controls = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(connect)
            .when(saved, |row| row.child(self.more(&ssid, cx)));
        let mut rows = vec![entry(icons, ssid.to_string(), controls, cx)];
        if saved && self.menu.as_deref() == Some(ssid.as_ref()) {
            let mut buttons = Vec::new();
            if connected {
                let ssid = ssid.clone();
                buttons.push(self.menu_button(
                    "disconnect".into(),
                    fl!("disconnect"),
                    ButtonKind::Standard,
                    cx,
                    move |this, _| this.send(Request::Disconnect(ssid.clone())),
                ));
            }
            if let Some(uuid) = self.wifi_profiles.get(ssid.as_ref()) {
                let argument = format!("--edit={uuid}");
                buttons.push(self.menu_button(
                    "settings".into(),
                    fl!("settings"),
                    ButtonKind::Standard,
                    cx,
                    move |this, cx| this.edit_connection(vec![argument.clone()], cx),
                ));
            }
            let shared = ssid.clone();
            buttons.push(self.menu_button(
                "share".into(),
                fl!("share"),
                ButtonKind::Standard,
                cx,
                move |this, _| this.share_wifi(shared.clone()),
            ));
            let forgotten = ssid.clone();
            buttons.push(self.menu_button(
                "forget".into(),
                fl!("wifi", "forget"),
                ButtonKind::Destructive,
                cx,
                move |this, _| this.dialog = Some(Dialog::ForgetWifi(forgotten.clone())),
            ));
            rows.push(self.menu_row(buttons));
        }
        rows
    }

    fn wifi(&self, state: &NetworkManagerState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let enabled = state.wifi_enabled;
        let switch = ui::toggle(
            "wifi",
            fl!("wifi"),
            state.airplane_mode.then(|| fl!("airplane-on")),
            enabled,
            cx.listener(|this, on: &bool, _, cx| {
                if !on {
                    this.connecting.clear();
                }
                this.send(Request::SetWiFi(*on));
                this.send(Request::Reload);
                cx.notify();
            }),
            cx,
        );
        let mut sections = vec![ui::section(None, [switch], cx)];
        let (known, visible) = model::split(state);
        if known.is_empty() && visible.is_empty() {
            if !state.airplane_mode {
                sections.push(centered(fl!("no-networks")));
            }
            return sections;
        }
        if !known.is_empty() {
            let rows: Vec<_> = known
                .into_iter()
                .flat_map(|network| self.wifi_entry(network, state, true, cx))
                .collect();
            sections.push(ui::section(Some(fl!("known-networks")), rows, cx));
        }
        if !visible.is_empty() {
            let searchable = state.wireless_access_points.len() >= SEARCH_FROM;
            let query = if searchable {
                self.search.read(cx).text().trim().to_lowercase()
            } else {
                String::new()
            };
            let rows: Vec<_> = visible
                .into_iter()
                .filter(|network| network.ssid.to_lowercase().contains(&query))
                .flat_map(|network| self.wifi_entry(network, state, false, cx))
                .collect();
            if searchable {
                sections.push(self.search.clone().into_any_element());
            }
            if rows.is_empty() {
                sections.push(centered(fl!("no-search-results")));
            } else {
                sections.push(ui::section(Some(fl!("visible-networks")), rows, cx));
            }
        }
        sections
    }

    /// A saved profile: its name, whether it is up, and what can be done to it.
    #[allow(clippy::too_many_arguments)]
    fn profile(
        &self,
        uuid: Arc<str>,
        name: String,
        connected: bool,
        removable: bool,
        connect: AnyElement,
        down: ButtonKind,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let connect = if connected {
            body(fl!("connected")).into_any_element()
        } else {
            connect
        };
        let controls = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(connect)
            .child(self.more(&uuid, cx));
        let mut rows = vec![entry(Vec::new(), name, controls, cx)];
        if self.menu.as_deref() != Some(uuid.as_ref()) {
            return rows;
        }
        let mut buttons = Vec::new();
        if connected {
            let uuid = uuid.clone();
            buttons.push(self.menu_button(
                "disconnect".into(),
                fl!("disconnect"),
                down,
                cx,
                move |this, _| this.send(Request::Deactivate(uuid.clone())),
            ));
        }
        let argument = format!("--edit={uuid}");
        buttons.push(self.menu_button(
            "settings".into(),
            fl!("settings"),
            ButtonKind::Standard,
            cx,
            move |this, cx| this.edit_connection(vec![argument.clone()], cx),
        ));
        if removable {
            buttons.push(self.menu_button(
                "remove".into(),
                fl!("remove"),
                ButtonKind::Destructive,
                cx,
                move |this, _| this.dialog = Some(Dialog::Remove(uuid.clone())),
            ));
        }
        rows.push(self.menu_row(buttons));
        rows
    }

    fn wired(&self, state: &NetworkManagerState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let devices: Vec<_> = self
            .devices
            .iter()
            .filter(|d| d.device_type == DeviceType::Ethernet)
            .collect();
        let several = devices.len() > 1;
        let mut sections = Vec::new();
        for device in devices {
            let removable = device.known_connections.len() > 1;
            let mut rows = Vec::new();
            for profile in &device.known_connections {
                let connected = state.active_conns.iter().any(|active| {
                    matches!(active, ActiveConnectionInfo::Wired { name, .. } if *name == profile.id)
                });
                let connect = if device.state == DeviceState::Unavailable {
                    body(fl!("network-device-state", "unplugged")).into_any_element()
                } else {
                    let path = device.path.clone();
                    let profile = device
                        .available_connections
                        .iter()
                        .find(|c| c.uuid == profile.uuid)
                        .map(|c| c.path.clone());
                    Button::new(
                        format!("up-{}-{}", device.interface, rows.len()),
                        fl!("connect"),
                    )
                    .kind(ButtonKind::Text)
                    .on_click(cx.listener(move |this, _, _, _| {
                        if let Some(profile) = &profile {
                            this.send(Request::Activate(path.clone(), profile.clone()));
                        }
                    }))
                    .into_any_element()
                };
                rows.extend(self.profile(
                    profile.uuid.clone(),
                    profile.id.clone(),
                    connected,
                    removable,
                    connect,
                    ButtonKind::Standard,
                    cx,
                ));
            }
            if rows.is_empty() {
                let status = ui::value(state_label(device.state, true));
                rows.push(ui::row(device.interface.clone(), None, status));
            }
            let title = if several {
                fl!("wired", "adapter", id = device.interface.as_str())
            } else {
                fl!("wired", "connections")
            };
            sections.push(ui::section(Some(title), rows, cx));
        }
        sections
    }

    fn vpn(&self, state: &NetworkManagerState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.vpns.is_empty() {
            return vec![centered(fl!("no-vpn"))];
        }
        let mut rows = Vec::new();
        for (uuid, vpn) in &self.vpns {
            let connected = state.active_conns.iter().any(|active| {
                matches!(active, ActiveConnectionInfo::Vpn { name, .. } if *name == vpn.name)
            });
            let id = uuid.clone();
            let connect = Button::new(format!("up-{uuid}"), fl!("connect"))
                .kind(ButtonKind::Text)
                .on_click(cx.listener(move |this, _, _, cx| this.connect_vpn(id.clone(), cx)))
                .into_any_element();
            rows.extend(self.profile(
                uuid.clone(),
                vpn.name.clone(),
                connected,
                true,
                connect,
                ButtonKind::Standard,
                cx,
            ));
        }
        vec![ui::section(Some(fl!("vpn", "connections")), rows, cx)]
    }

    /// The button above a page that adds a profile.
    fn add_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (label, editor) = match self.view {
            View::Overview => return None,
            View::Wifi => (fl!("add-network"), Some("--type=802-11-wireless")),
            View::Wired => (fl!("add-network", "profile"), Some("--type=802-3-ethernet")),
            View::Vpn => (fl!("add-vpn"), None),
        };
        let button =
            Button::new("add", label).on_click(cx.listener(move |this, _, _, cx| match editor {
                Some(kind) => this.edit_connection(vec![kind.into(), "-c".into()], cx),
                None => this.import_vpn(cx),
            }));
        Some(div().flex().justify_end().child(button).into_any_element())
    }
}

impl Render for Network {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focus_dialog(window, cx);
        let page = div().flex().flex_col().gap(px(16.0));
        if self.unreachable.is_some() {
            return page.child(centered(fl!("dbus-connection-error")));
        }
        let dialog = self.dialog_card(cx);
        let share = self.share_card(cx);
        let Some(state) = &self.state else {
            return page.children(dialog);
        };
        // The builders take `&self`, so hand them a copy of the state.
        let state = state.clone();
        let sections = match self.view {
            View::Overview => self.overview(cx),
            View::Wifi => self.wifi(&state, cx),
            View::Wired => self.wired(&state, cx),
            View::Vpn => self.vpn(&state, cx),
        };
        page.children(dialog)
            .children(share)
            .children(self.add_button(cx))
            .children(sections)
    }
}
