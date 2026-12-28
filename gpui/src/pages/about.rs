//! The device's name, hardware and operating system.

use cosmic_gpui::{TextInput, TextInputEvent};
use gpui::prelude::*;
use gpui::{AppContext, Context, Entity, IntoElement, Render, Task, Window, div, px};

use crate::ui;

#[allow(dead_code, unexpected_cfgs)]
#[path = "../../../cosmic-settings/src/pages/system/info.rs"]
mod info;

use info::Info;

/// Display adapters as `lspci` names them.
fn graphics() -> Vec<String> {
    let Ok(output) = std::process::Command::new("lspci").output() else {
        return Vec::new();
    };
    parse_lspci(&String::from_utf8_lossy(&output.stdout))
}

fn parse_lspci(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once(' ')?;
            let (class, name) = rest.split_once(": ")?;
            matches!(
                class,
                "VGA compatible controller" | "3D controller" | "Display controller"
            )
            .then(|| name.trim().to_string())
        })
        .collect()
}

async fn set_hostname(hostname: String) -> zbus::Result<()> {
    let connection = zbus::Connection::system().await?;
    hostname1_zbus::Hostname1Proxy::new(&connection)
        .await?
        .set_static_hostname(&hostname, false)
        .await
}

pub struct About {
    runtime: tokio::runtime::Handle,
    info: Info,
    name: Entity<TextInput>,
    _load: Task<()>,
}

impl About {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| TextInput::new("", cx).keep_text_on_escape());
        cx.subscribe(&name, |this, _, event, cx| {
            if matches!(event, TextInputEvent::Submitted) {
                this.rename(cx);
            }
        })
        .detach();
        let loader = runtime.clone();
        let load = cx.spawn(async move |this, cx| {
            let loaded = loader.spawn(async {
                let mut info = Info::load().await;
                info.graphics = graphics();
                info
            });
            let Ok(info) = loaded.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.name
                    .update(cx, |input, cx| input.set_text(&info.device_name, cx));
                this.info = info;
                cx.notify();
            });
        });
        Self {
            runtime,
            info: Info::default(),
            name,
            _load: load,
        }
    }

    /// Asks the system to use the typed name, and shows the old one if it won't.
    fn rename(&mut self, cx: &mut Context<Self>) {
        let hostname = self.name.read(cx).text().to_string();
        if hostname == self.info.device_name || !hostname_validator::is_valid(&hostname) {
            return;
        }
        let asked = self.runtime.spawn(set_hostname(hostname.clone()));
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => this.info.device_name = hostname,
                    Ok(Err(error)) => tracing::error!(%error, "failed to set the hostname"),
                    Err(error) => tracing::error!(%error, "failed to set the hostname"),
                }
                let shown = this.info.device_name.clone();
                this.name.update(cx, |input, cx| input.set_text(&shown, cx));
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let info = &self.info;
        let fact = |label: String, text: &str| ui::row(label, None, ui::value(text.to_string()));
        let mut hardware = vec![
            fact(fl!("about-hardware", "model"), &info.hardware_model),
            fact(fl!("about-hardware", "memory"), &info.memory),
            fact(fl!("about-hardware", "processor"), &info.processor),
        ];
        hardware.extend(
            info.graphics
                .iter()
                .map(|card| fact(fl!("about-hardware", "graphics"), card)),
        );
        hardware.push(fact(
            fl!("about-hardware", "disk-capacity"),
            &info.disk_capacity,
        ));
        let os = [
            fact(fl!("about-os", "os"), &info.operating_system),
            fact(fl!("about-os", "os-architecture"), &info.os_architecture),
            fact(fl!("about-os", "kernel"), &info.kernel_version),
            fact(
                fl!("about-os", "desktop-environment"),
                &info.desktop_environment,
            ),
            fact(fl!("about-os", "windowing-system"), &info.windowing_system),
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(ui::section(
                None,
                [ui::row(
                    fl!("about-device"),
                    Some(fl!("about-device", "desc")),
                    div().w(px(250.0)).child(self.name.clone()),
                )],
                cx,
            ))
            .child(ui::section(Some(fl!("about-hardware")), hardware, cx))
            .child(ui::section(Some(fl!("about-os")), os, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_display_adapters_are_listed() {
        let output = "00:00.0 Host bridge: Intel Corporation Device\n\
                      00:02.0 VGA compatible controller: Intel Corporation UHD Graphics\n\
                      01:00.0 3D controller: NVIDIA Corporation GA107M\n";
        assert_eq!(
            parse_lspci(output),
            [
                "Intel Corporation UHD Graphics",
                "NVIDIA Corporation GA107M"
            ]
        );
    }
}
