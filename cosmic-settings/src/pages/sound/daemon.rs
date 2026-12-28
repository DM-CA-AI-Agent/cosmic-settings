//! Requests to cosmic-settings-daemon's audio service, one at a time.

use cosmic_settings_sound::audio_client::{self, Client, CosmicAudioProxy};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Default(u32),
    SinkMuteToggle,
    SourceMuteToggle,
    SinkVolume(u32),
    SourceVolume(u32),
    Balance(u32, f32),
    NodeVolume(u32, u32),
    NodeMute(u32, bool),
    PlaybackSink(u32, u32),
    Profile(u32, u32),
}

impl Command {
    /// Whether this makes an earlier command not worth sending: a slider being
    /// dragged asks far more often than the daemon needs to hear.
    fn replaces(&self, earlier: &Command) -> bool {
        match (self, earlier) {
            (Self::SinkVolume(_), Self::SinkVolume(_))
            | (Self::SourceVolume(_), Self::SourceVolume(_)) => true,
            (Self::Balance(a, _), Self::Balance(b, _))
            | (Self::NodeVolume(a, _), Self::NodeVolume(b, _)) => a == b,
            _ => false,
        }
    }
}

fn add(waiting: &mut Vec<Command>, command: Command) {
    waiting.retain(|earlier| !command.replaces(earlier));
    waiting.push(command);
}

pub async fn run(mut commands: UnboundedReceiver<Command>) {
    let mut client = None;
    while let Some(first) = commands.next().await {
        let mut waiting = vec![first];
        while let Ok(command) = commands.try_recv() {
            add(&mut waiting, command);
        }
        for command in waiting {
            if client.is_none() {
                client = audio_client::connect()
                    .await
                    .inspect_err(|why| tracing::error!(?why, "no sound service"))
                    .ok();
            }
            let Some(connected) = &mut client else {
                continue;
            };
            if let Err(why) = send(connected, command).await {
                tracing::error!(?why, ?command, "sound request failed");
                // Start afresh in case the connection is what broke.
                client = None;
            }
        }
    }
}

/// `Err` is a broken connection; a refusal from the daemon is only logged.
async fn send(client: &mut Client, command: Command) -> audio_client::zlink::Result<()> {
    let conn = &mut client.conn;
    let refused = match command {
        Command::Default(node) => conn.set_default(node, true).await?.err(),
        Command::SinkMuteToggle => conn.sink_mute_toggle().await?.err(),
        Command::SourceMuteToggle => conn.source_mute_toggle().await?.err(),
        Command::SinkVolume(volume) => conn.set_sink_volume(volume).await?.err(),
        Command::SourceVolume(volume) => conn.set_source_volume(volume).await?.err(),
        Command::Balance(node, balance) => conn
            .set_node_volume_balance(node, Some(balance))
            .await?
            .err(),
        Command::NodeVolume(node, volume) => conn.set_node_volume(node, volume).await?.err(),
        Command::NodeMute(node, mute) => conn.set_node_mute(node, mute).await?.err(),
        Command::PlaybackSink(node, sink) => conn.set_playback_sink(node, sink).await?.err(),
        Command::Profile(device, profile) => conn.set_profile(device, profile, true).await?.err(),
    };
    if let Some(why) = refused {
        tracing::error!(?why, ?command, "the daemon refused");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_of_a_dragged_value_is_kept() {
        let mut waiting = Vec::new();
        for command in [
            Command::NodeVolume(1, 10),
            Command::NodeVolume(2, 10),
            Command::SinkMuteToggle,
            Command::NodeVolume(1, 30),
            Command::SinkMuteToggle,
        ] {
            add(&mut waiting, command);
        }
        assert_eq!(
            waiting,
            [
                Command::NodeVolume(2, 10),
                Command::SinkMuteToggle,
                Command::NodeVolume(1, 30),
                Command::SinkMuteToggle,
            ]
        );
    }
}
