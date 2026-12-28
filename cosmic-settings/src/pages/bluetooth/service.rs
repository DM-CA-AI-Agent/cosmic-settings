//! Whether bluetoothd is installed, running and started at boot, and the
//! commands that change that. Changes go through `pkexec`.

use std::path::Path;
use std::process::Stdio;

use tokio::process::Command;

const SERVICE: &str = "bluetooth";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Missing,
    Disabled,
    Inactive,
}

fn systemd() -> bool {
    Path::new("/run/systemd/system").exists()
}

async fn succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|status| status.success())
}

/// Why org.bluez isn't on the bus.
pub async fn state() -> State {
    if systemd() {
        if !succeeds("systemctl", &["cat", SERVICE]).await {
            State::Missing
        } else if !succeeds("systemctl", &["is-enabled", SERVICE]).await {
            State::Disabled
        } else {
            State::Inactive
        }
    } else if Path::new("/run/openrc").exists() && Path::new("/etc/init.d/bluetooth").exists() {
        State::Inactive
    } else {
        State::Missing
    }
}

/// Starts the service, and at every boot from now on if `enable`.
pub async fn start(enable: bool) {
    let commands: &[&[&str]] = match (systemd(), enable) {
        (true, true) => &[&["systemctl", "enable", "--now", SERVICE]],
        (true, false) => &[&["systemctl", "start", SERVICE]],
        (false, true) => &[
            &["rc-update", "add", SERVICE, "default"],
            &["rc-service", SERVICE, "start"],
        ],
        (false, false) => &[&["rc-service", SERVICE, "start"]],
    };
    for command in commands {
        match Command::new("pkexec").args(*command).status().await {
            Ok(status) if status.success() => {}
            Ok(status) => tracing::warn!("{command:?} failed: {status}"),
            Err(why) => tracing::error!("could not run {command:?}: {why}"),
        }
    }
}
