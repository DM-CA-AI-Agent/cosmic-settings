//! The tokio side: talks to NetworkManager and reports back to the page.

use std::path::PathBuf;
use std::sync::Arc;

use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use nmrs::NetworkManager;
use tokio::sync::Notify;
use tokio::task::JoinSet;

use super::backend::devices::{self, DeviceInfo};
use super::backend::{self, NetworkManagerState, nm_secret_agent};
use super::model::{self, Vpn};

/// Everything the pages show, read in one go.
pub struct Snapshot {
    pub state: NetworkManagerState,
    pub devices: Vec<DeviceInfo>,
    /// Saved VPN profiles by UUID, in name order.
    pub vpns: Vec<(Arc<str>, Vpn)>,
    /// UUIDs of saved Wi-Fi profiles by SSID.
    pub wifi: Vec<(Box<str>, Box<str>)>,
}

pub enum Message {
    Ready {
        requests: mpsc::UnboundedSender<backend::Request>,
    },
    Snapshot(Box<Snapshot>),
    Backend(Box<backend::Event>),
    Secret(nm_secret_agent::Event),
    Unreachable(String),
}

async fn vpns(nm: &NetworkManager) -> Result<Vec<(Arc<str>, Vpn)>, String> {
    use nmrs::VpnType;
    let mut list: Vec<(Arc<str>, Vpn)> = nm
        .list_vpn_connections()
        .await
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|vpn| {
            let (username, password) = match vpn.vpn_type {
                VpnType::OpenVpn {
                    connection_type,
                    user_name,
                    password_flags,
                    ..
                } => {
                    let uses_password = matches!(
                        connection_type,
                        Some(
                            nmrs::OpenVpnConnectionType::Password
                                | nmrs::OpenVpnConnectionType::PasswordTls
                        )
                    );
                    (
                        user_name,
                        uses_password.then(|| model::password_flag(password_flags.0)),
                    )
                }
                VpnType::OpenConnect {
                    user_name,
                    password_flags,
                    ..
                }
                | VpnType::StrongSwan {
                    user_name,
                    password_flags,
                    ..
                }
                | VpnType::Pptp {
                    user_name,
                    password_flags,
                    ..
                }
                | VpnType::L2tp {
                    user_name,
                    password_flags,
                    ..
                }
                | VpnType::Generic {
                    user_name,
                    password_flags,
                    ..
                } => (user_name, Some(model::password_flag(password_flags.0))),
                _ => (None, None),
            };
            let profile = Vpn {
                name: vpn.id,
                username,
                password,
            };
            (Arc::from(vpn.uuid.as_str()), profile)
        })
        .collect();
    list.sort_by_key(|(_, vpn)| vpn.name.to_lowercase());
    Ok(list)
}

async fn snapshot(nm: &NetworkManager) -> Snapshot {
    let (state, devices, vpns, wifi) = futures::join!(
        NetworkManagerState::new(nm),
        devices::list(nm, |_| true),
        vpns(nm),
        backend::wifi_connection_settings(nm.clone()),
    );
    Snapshot {
        state: logged(state),
        devices: logged(devices),
        vpns: logged(vpns),
        wifi: logged(wifi).into_iter().collect(),
    }
}

fn logged<T: Default, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result
        .inspect_err(|error| tracing::error!(%error, "NetworkManager"))
        .unwrap_or_default()
}

/// Watches NetworkManager until the returned future is dropped.
///
/// `refresh` asks for the state to be read again; notifications that arrive
/// while one read is running are merged into the next.
pub async fn run(
    secrets: Option<(
        &'static str,
        tokio::sync::mpsc::Receiver<nm_secret_agent::Request>,
    )>,
    refresh: Arc<Notify>,
    mut out: mpsc::Sender<Message>,
) {
    let nm = match NetworkManager::new().await {
        Ok(nm) => nm,
        Err(error) => {
            let _ = out.send(Message::Unreachable(error.to_string())).await;
            return;
        }
    };

    // Dropping the set, with this future, stops all three.
    let mut tasks = JoinSet::new();
    let (events_in, mut events) = mpsc::channel(4);
    tasks.spawn(backend::watch(nm.clone(), events_in));

    if let Some((identifier, requests)) = secrets {
        let mut out = out.clone();
        tasks.spawn(async move {
            let agent = nm_secret_agent::secret_agent_stream(identifier, requests);
            futures::pin_mut!(agent);
            while let Some(event) = agent.next().await {
                if out.send(Message::Secret(event)).await.is_err() {
                    return;
                }
            }
        });
    }

    {
        let mut out = out.clone();
        let refresh = refresh.clone();
        tasks.spawn(async move {
            loop {
                refresh.notified().await;
                let snapshot = Box::new(snapshot(&nm).await);
                if out.send(Message::Snapshot(snapshot)).await.is_err() {
                    return;
                }
            }
        });
    }

    while let Some(event) = events.next().await {
        let message = match event {
            backend::Event::Init { sender, .. } => Message::Ready { requests: sender },
            event => Message::Backend(Box::new(event)),
        };
        refresh.notify_one();
        if out.send(message).await.is_err() {
            return;
        }
    }
}

/// Opens `nm-connection-editor`, which edits what these pages don't.
pub async fn connection_editor(args: Vec<String>) -> Result<(), String> {
    let output = tokio::process::Command::new("nm-connection-editor")
        .args(args)
        .output()
        .await
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

pub async fn import_openvpn(path: PathBuf) -> Result<(), String> {
    backend::import_openvpn(path)
        .await
        .map_err(|error| error.to_string())
}

pub async fn import_wireguard(path: PathBuf, name: String) -> Result<(), String> {
    backend::import_wireguard(path, &name)
        .await
        .map_err(|error| error.to_string())
}
