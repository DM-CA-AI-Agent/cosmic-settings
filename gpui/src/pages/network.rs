//! Network: an overview of the adapters, and the Wi-Fi, wired and VPN pages.

/// Upstream's NetworkManager code, which has no UI toolkit in it.
#[path = "../../../cosmic-settings/src/pages/networking/backend.rs"]
#[allow(dead_code, clippy::upper_case_acronyms, clippy::result_large_err)]
mod backend;
mod model;
mod service;
mod view;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use cosmic_gpui::{TextInput, TextInputEvent};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::prelude::*;
use gpui::{
    Context, Entity, EventEmitter, Focusable, PathPromptOptions, Subscription, Task, Window,
};
use secure_string::SecureString;
use tokio::sync::Notify;

use crate::page::PageId;
use backend::available_wifi::NetworkType;
use backend::nm_secret_agent::{self, SecretSender};
use backend::{NetworkManagerState, Request};
use model::Vpn;
use service::{Message, Snapshot};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Overview,
    Wifi,
    Wired,
    Vpn,
}

impl View {
    /// The name each page registers under to be asked for passwords.
    fn agent(self) -> Option<&'static str> {
        match self {
            Self::Wifi => Some("com.system76.CosmicSettings.WiFi.NetworkManager.SecretAgent"),
            Self::Vpn => Some("com.system76.CosmicSettings.VPN.NetworkManager.SecretAgent"),
            Self::Overview | Self::Wired => None,
        }
    }
}

/// Asks the window to show another page.
pub struct Open(pub PageId);

/// What a typed password is for.
#[derive(Clone)]
enum Target {
    Wifi { ssid: Arc<str>, kind: NetworkType },
    Vpn { uuid: Arc<str> },
}

struct Password {
    target: Target,
    identity: Option<Entity<TextInput>>,
    password: Entity<TextInput>,
    /// Set when NetworkManager is waiting for the answer. Dropping it refuses.
    reply: Option<SecretSender>,
    note: Option<String>,
    _submit: Vec<Subscription>,
}

struct Share {
    ssid: Arc<str>,
    password: Option<SecureString>,
    code: Option<Arc<qrcode::QrCode>>,
}

enum Dialog {
    Password(Box<Password>),
    ForgetWifi(Arc<str>),
    Remove(Arc<str>),
    WireGuard {
        name: Entity<TextInput>,
        path: std::path::PathBuf,
        _submit: Subscription,
    },
    Error(String, String),
}

pub struct Network {
    view: View,
    runtime: tokio::runtime::Handle,
    requests: Option<mpsc::UnboundedSender<Request>>,
    secrets: Option<tokio::sync::mpsc::Sender<nm_secret_agent::Request>>,
    refresh: Arc<Notify>,
    /// Why NetworkManager can't be used, if it can't.
    unreachable: Option<String>,
    state: Option<NetworkManagerState>,
    devices: Vec<backend::devices::DeviceInfo>,
    vpns: Vec<(Arc<str>, Vpn)>,
    wifi_profiles: BTreeMap<Box<str>, Box<str>>,
    connecting: BTreeSet<Arc<str>>,
    /// The entry whose menu is open: an SSID or a UUID.
    menu: Option<String>,
    dialog: Option<Dialog>,
    share: Option<Share>,
    search: Entity<TextInput>,
    _search: Subscription,
    _events: Task<()>,
    _released: Subscription,
    watcher: tokio::task::AbortHandle,
}

impl EventEmitter<Open> for Network {}

impl Network {
    pub fn new(view: View, runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let (secrets, requests) = match view.agent() {
            Some(identifier) => {
                let (sender, receiver) = tokio::sync::mpsc::channel(4);
                (Some(sender), Some((identifier, receiver)))
            }
            None => (None, None),
        };
        let refresh = Arc::new(Notify::new());
        let (sender, mut messages) = mpsc::channel(16);
        let watcher = runtime
            .spawn(service::run(requests, refresh.clone(), sender))
            .abort_handle();
        let events = cx.spawn(async move |this, cx| {
            while let Some(message) = messages.next().await {
                if this
                    .update(cx, |this, cx| this.receive(message, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let released = cx.on_release(|this, _| this.watcher.abort());
        let search = cx.new(|cx| TextInput::new(fl!("type-to-search"), cx));
        let searched = cx.subscribe(&search, |_, _, _: &TextInputEvent, cx| cx.notify());
        Self {
            view,
            runtime,
            requests: None,
            secrets,
            refresh,
            unreachable: None,
            state: None,
            devices: Vec::new(),
            vpns: Vec::new(),
            wifi_profiles: BTreeMap::new(),
            connecting: BTreeSet::new(),
            menu: None,
            dialog: None,
            share: None,
            search,
            _search: searched,
            _events: events,
            _released: released,
            watcher,
        }
    }

    fn send(&self, request: Request) {
        if let Some(requests) = &self.requests {
            let _ = requests.unbounded_send(request);
        }
    }

    fn receive(&mut self, message: Message, cx: &mut Context<Self>) {
        match message {
            Message::Ready { requests } => self.requests = Some(requests),
            Message::Snapshot(snapshot) => {
                let Snapshot {
                    state,
                    devices,
                    vpns,
                    wifi,
                } = *snapshot;
                self.connecting
                    .retain(|ssid| !model::is_connected(&state, ssid));
                self.state = Some(state);
                self.devices = devices;
                self.vpns = vpns;
                self.wifi_profiles = wifi.into_iter().collect();
            }
            Message::Backend(event) => self.backend_event(*event, cx),
            Message::Secret(event) => self.secret_event(event, cx),
            Message::Unreachable(why) => {
                tracing::error!(why, "failed to connect to NetworkManager");
                self.unreachable = Some(why);
            }
        }
        cx.notify();
    }

    fn backend_event(&mut self, event: backend::Event, cx: &mut Context<Self>) {
        match event {
            backend::Event::RequestResponse {
                req,
                success,
                state: _,
            } => {
                if !success {
                    // The request itself holds passwords, so it isn't logged.
                    tracing::error!("a NetworkManager request failed");
                }
                match req {
                    Request::Authenticate {
                        ssid, network_type, ..
                    } => {
                        self.connecting.remove(ssid.as_str());
                        if !success {
                            let target = Target::Wifi {
                                ssid: ssid.into(),
                                kind: network_type,
                            };
                            self.ask(target, None, Some(fl!("vpn-error", "connect")), cx);
                        }
                    }
                    Request::SelectAccessPoint(ssid, kind, ..) => {
                        self.connecting.remove(&ssid);
                        if !success && kind != NetworkType::Open {
                            self.ask(Target::Wifi { ssid, kind }, None, None, cx);
                        }
                    }
                    Request::ActivateVpn(_) if !success => {
                        self.dialog =
                            Some(Dialog::Error(fl!("vpn-error"), fl!("vpn-error", "connect")));
                    }
                    _ => {}
                }
            }
            backend::Event::WiFiCredentials {
                ssid,
                password,
                security_type,
            } => {
                let text = model::qr_text(
                    &ssid,
                    password.as_ref().map(SecureString::unsecure),
                    security_type,
                );
                self.share = Some(Share {
                    ssid,
                    password,
                    code: qrcode::QrCode::new(text).ok().map(Arc::new),
                });
            }
            _ => {}
        }
    }

    fn secret_event(&mut self, event: nm_secret_agent::Event, cx: &mut Context<Self>) {
        match event {
            nm_secret_agent::Event::RequestSecret {
                uuid,
                name,
                description,
                tx,
                ..
            } => {
                let target = if self.view == View::Wifi {
                    let found = self
                        .wifi_profiles
                        .iter()
                        .find(|(_, uuid)| uuid.as_ref() == name)
                        .map(|(ssid, _)| Arc::<str>::from(ssid.as_ref()));
                    let kind = found.as_ref().and_then(|ssid| self.kind_of(ssid));
                    match (found, kind) {
                        (Some(ssid), Some(kind)) => Target::Wifi { ssid, kind },
                        // Dropping `tx` tells NetworkManager there is no answer.
                        _ => return,
                    }
                } else {
                    Target::Vpn { uuid: uuid.into() }
                };
                let note = description.filter(|_| self.view == View::Vpn);
                self.ask(target, Some(tx), note, cx);
            }
            nm_secret_agent::Event::CancelGetSecrets { .. } => {
                if let Some(Dialog::Password(asked)) = &self.dialog {
                    if let Target::Wifi { ssid, .. } = &asked.target {
                        self.connecting.remove(ssid);
                    }
                    self.dialog = None;
                }
            }
            // Without a keyring, typed passwords go straight to NetworkManager.
            nm_secret_agent::Event::Failed(error) => {
                tracing::error!(%error, "secret agent failure");
                self.secrets = None;
                if let Some(Dialog::Password(asked)) = &mut self.dialog {
                    asked.reply = None;
                }
            }
        }
    }

    fn kind_of(&self, ssid: &str) -> Option<NetworkType> {
        let state = self.state.as_ref()?;
        state
            .wireless_access_points
            .iter()
            .chain(&state.known_access_points)
            .find(|ap| ap.ssid.as_ref() == ssid)
            .map(|ap| ap.network_type)
    }

    /// Opens the password dialog.
    fn ask(
        &mut self,
        target: Target,
        reply: Option<SecretSender>,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let identity = match &target {
            Target::Wifi {
                kind: NetworkType::EAP,
                ..
            } => Some(fl!("identity")),
            Target::Vpn { uuid } => self
                .vpns
                .iter()
                .find(|(id, _)| id == uuid)
                .and_then(|(_, vpn)| vpn.username.clone())
                .map(|_| fl!("username")),
            Target::Wifi { .. } => None,
        }
        .map(|placeholder| cx.new(|cx| TextInput::new(placeholder, cx)));
        if let (Some(input), Target::Vpn { uuid }) = (&identity, &target)
            && let Some(name) = self
                .vpns
                .iter()
                .find(|(id, _)| id == uuid)
                .and_then(|(_, vpn)| vpn.username.clone())
        {
            input.update(cx, |input, cx| input.set_text(&name, cx));
        }
        let password = cx.new(|cx| TextInput::password(fl!("password"), cx));
        let submit = identity
            .iter()
            .chain([&password])
            .map(|input| {
                cx.subscribe(input, |this, _, event: &TextInputEvent, cx| {
                    if matches!(event, TextInputEvent::Submitted) {
                        this.submit_password(cx);
                    }
                })
            })
            .collect();
        self.dialog = Some(Dialog::Password(Box::new(Password {
            target,
            identity,
            password,
            reply,
            note,
            _submit: submit,
        })));
        cx.notify();
    }

    fn submit_password(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Password(asked)) = self.dialog.take() else {
            return;
        };
        let identity = asked
            .identity
            .as_ref()
            .map(|input| input.read(cx).text().to_string());
        let password = SecureString::from(asked.password.read(cx).text());
        asked.password.update(cx, |input, cx| input.clear(cx));
        if let Target::Wifi { ssid, .. } = &asked.target {
            self.connecting.insert(ssid.clone());
        }
        let requests = self.requests.clone();
        let secrets = self.secrets.clone();
        let (target, reply) = (asked.target, asked.reply);
        self.runtime.spawn(async move {
            if let Some(reply) = reply
                && let Some(reply) = reply.lock().await.take()
            {
                let _ = reply.send(password);
                return;
            }
            let Some(requests) = requests else {
                return;
            };
            match target {
                Target::Wifi { ssid, kind } => {
                    let _ = requests.unbounded_send(Request::Authenticate {
                        ssid: ssid.to_string(),
                        identity,
                        password,
                        network_type: kind,
                        secret_tx: secrets,
                        interface: None,
                    });
                }
                Target::Vpn { uuid } => {
                    if let Some(secrets) = secrets {
                        store_vpn_password(&secrets, &uuid, password).await;
                    }
                    if let Some(username) = identity.filter(|name| !name.is_empty()) {
                        let _ = requests.unbounded_send(Request::SetVpnUsername {
                            uuid: uuid.clone(),
                            username,
                        });
                    }
                    let _ = requests.unbounded_send(Request::ActivateVpn(uuid));
                }
            }
        });
        cx.notify();
    }

    fn cancel_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Password(asked)) = self.dialog.take() {
            if let Target::Wifi { ssid, .. } = &asked.target {
                self.connecting.remove(ssid);
            }
            asked.password.update(cx, |input, cx| input.clear(cx));
        }
        cx.notify();
    }

    /// Connects to a network, asking for a password first when none is saved.
    fn connect_wifi(&mut self, ssid: Arc<str>, saved: bool, cx: &mut Context<Self>) {
        let Some(kind) = self.kind_of(&ssid) else {
            return;
        };
        if !saved && kind != NetworkType::Open {
            self.ask(Target::Wifi { ssid, kind }, None, None, cx);
            return;
        }
        self.connecting.insert(ssid.clone());
        self.send(Request::SelectAccessPoint(
            ssid,
            kind,
            self.secrets.clone(),
            None,
        ));
        cx.notify();
    }

    fn connect_vpn(&mut self, uuid: Arc<str>, cx: &mut Context<Self>) {
        let asks = self
            .vpns
            .iter()
            .any(|(id, vpn)| *id == uuid && vpn.asks_first());
        if asks {
            self.ask(Target::Vpn { uuid }, None, None, cx);
        } else {
            self.send(Request::ActivateVpn(uuid));
        }
        cx.notify();
    }

    fn share_wifi(&mut self, ssid: Arc<str>) {
        let Some(kind) = self.kind_of(&ssid) else {
            return;
        };
        let uuid = self
            .wifi_profiles
            .get(ssid.as_ref())
            .map(|uuid| Arc::from(uuid.as_ref()))
            .unwrap_or_else(|| Arc::from(""));
        self.send(Request::GetWiFiCredentials(
            ssid,
            uuid,
            kind,
            self.secrets.clone(),
        ));
    }

    /// Runs `nm-connection-editor`, then reads the profiles again.
    fn edit_connection(&mut self, args: Vec<String>, cx: &mut Context<Self>) {
        let done = self.runtime.spawn(service::connection_editor(args));
        cx.spawn(async move |this, cx| {
            let result = done.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(why)) = result {
                    this.dialog = Some(Dialog::Error(fl!("vpn-error", "connection-editor"), why));
                }
                this.refresh.notify_one();
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks for an OpenVPN or WireGuard file and adds it.
    fn import_vpn(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(fl!("vpn", "select-file").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if path.extension().is_some_and(|ext| ext == "conf") {
                    this.name_wireguard(path, cx);
                } else {
                    this.import(service::import_openvpn(path), cx);
                }
            });
        })
        .detach();
    }

    fn name_wireguard(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let suggested = path
            .file_stem()
            .map(|stem| model::device_name(&stem.to_string_lossy()))
            .unwrap_or_default();
        let name = cx.new(|cx| TextInput::new(fl!("wireguard-dialog"), cx));
        name.update(cx, |input, cx| input.set_text(&suggested, cx));
        let submit = cx.subscribe(&name, |this, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Submitted) {
                this.add_wireguard(cx);
            }
        });
        self.dialog = Some(Dialog::WireGuard {
            name,
            path,
            _submit: submit,
        });
        cx.notify();
    }

    fn add_wireguard(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::WireGuard { name, path, .. }) = &self.dialog else {
            return;
        };
        let device = model::device_name(name.read(cx).text());
        if device.is_empty() {
            return;
        }
        let path = path.clone();
        self.dialog = None;
        self.import(service::import_wireguard(path, device), cx);
        cx.notify();
    }

    fn import(
        &mut self,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let done = self.runtime.spawn(work);
        cx.spawn(async move |this, cx| {
            let result = done.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(why)) = result {
                    this.dialog = Some(Dialog::Error(fl!("vpn-error", "config"), why));
                }
                this.refresh.notify_one();
                cx.notify();
            });
        })
        .detach();
    }

    fn focus_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = match &self.dialog {
            Some(Dialog::Password(asked)) => {
                let fields = [asked.identity.as_ref(), Some(&asked.password)];
                if fields
                    .iter()
                    .flatten()
                    .any(|input| input.focus_handle(cx).is_focused(window))
                {
                    return;
                }
                // Start at the first field that is still empty.
                asked
                    .identity
                    .as_ref()
                    .filter(|input| input.read(cx).text().is_empty())
                    .unwrap_or(&asked.password)
            }
            Some(Dialog::WireGuard { name, .. }) => name,
            _ => return,
        };
        input.focus_handle(cx).focus(window, cx);
    }
}

/// Has the keyring keep the password NetworkManager will ask for.
async fn store_vpn_password(
    secrets: &tokio::sync::mpsc::Sender<nm_secret_agent::Request>,
    uuid: &str,
    password: SecureString,
) {
    let (applied_tx, applied) = tokio::sync::oneshot::channel();
    let request = nm_secret_agent::Request::SetSecrets {
        setting_name: "vpn".to_string(),
        uuid: uuid.to_string(),
        secrets: std::collections::HashMap::from([("password".to_string(), password)]),
        applied_tx,
    };
    if secrets.send(request).await.is_err() {
        tracing::error!("the secret agent has stopped; the password wasn't saved");
        return;
    }
    if tokio::time::timeout(std::time::Duration::from_secs(1), applied)
        .await
        .is_err()
    {
        tracing::error!("timed out saving the password");
    }
}
