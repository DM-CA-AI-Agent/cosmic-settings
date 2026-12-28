//! Pop!_OS's automatic system and application updates.

use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, Render, Window, div, px};
use pop_system_updater_zbus::client::ClientProxy;
use pop_system_updater_zbus::client::notification::ClientProxy as NotificationProxy;
use pop_system_updater_zbus::{Config, Frequency, Interval, Local, Schedule};

use crate::ui::{self, Dropdown};

const INTERVALS: [Interval; 8] = [
    Interval::Monday,
    Interval::Tuesday,
    Interval::Wednesday,
    Interval::Thursday,
    Interval::Friday,
    Interval::Saturday,
    Interval::Sunday,
    Interval::Weekdays,
];
const FREQUENCIES: [Frequency; 3] = [Frequency::Daily, Frequency::Weekly, Frequency::Monthly];

/// Whether two values are the same variant; these types can't be compared.
fn same<T>(a: &T, b: &T) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// A 24-hour `hour` as the 12-hour clock shows it, and whether it's afternoon.
fn twelve(hour: u8) -> (u8, bool) {
    (
        match hour % 12 {
            0 => 12,
            hour => hour,
        },
        hour >= 12,
    )
}

fn twenty_four(hour: u8, afternoon: bool) -> u8 {
    hour % 12 + if afternoon { 12 } else { 0 }
}

#[derive(Clone, Copy)]
enum Change {
    Automatic(bool),
    Notify(Option<Frequency>),
    Schedule(Interval, u8, u8),
}

async fn send(change: Change) -> zbus::Result<()> {
    match change {
        Change::Automatic(on) => {
            let system = zbus::Connection::system().await?;
            ClientProxy::new(&system).await?.auto_update_set(on).await
        }
        Change::Schedule(interval, hour, minute) => {
            let system = zbus::Connection::system().await?;
            let schedule = Schedule {
                interval,
                hour,
                minute,
            };
            ClientProxy::new(&system)
                .await?
                .update_scheduling_set(schedule)
                .await
        }
        Change::Notify(frequency) => {
            let session = zbus::Connection::session().await?;
            let mut client = NotificationProxy::new(&session).await?;
            client.notifications_enabled(frequency.is_some()).await?;
            match frequency {
                Some(frequency) => client.set_notification_frequency(frequency).await,
                None => Ok(()),
            }
        }
    }
}

pub struct Updates {
    runtime: tokio::runtime::Handle,
    loaded: Option<(Config, Local)>,
}

impl Updates {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let reading = runtime.spawn(async {
            (
                pop_system_updater_zbus::config::load_system().await,
                pop_system_updater_zbus::config::load_session().await,
            )
        });
        cx.spawn(async move |this, cx| {
            let Ok(loaded) = reading.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.loaded = Some(loaded);
                cx.notify();
            });
        })
        .detach();
        Self {
            runtime,
            loaded: None,
        }
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some((config, local)) = &mut self.loaded else {
            return;
        };
        match change {
            Change::Automatic(on) => config.auto_update = on,
            Change::Notify(frequency) => {
                local.enabled = frequency.is_some();
                if let Some(frequency) = frequency {
                    local.notification_frequency = frequency;
                }
            }
            Change::Schedule(interval, hour, minute) => {
                config.schedule = Some(Schedule {
                    interval,
                    hour,
                    minute,
                });
            }
        }
        self.runtime.spawn(async move {
            if let Err(error) = send(change).await {
                tracing::error!(%error, "failed to change the update settings");
            }
        });
        cx.notify();
    }

    fn schedule(&self, config: &Config, cx: &mut Context<Self>) -> AnyElement {
        let schedule = config
            .schedule
            .clone()
            .unwrap_or_else(Config::default_schedule);
        let (interval, at, minute) = (schedule.interval, schedule.hour, schedule.minute);
        let (hour, afternoon) = twelve(at);

        let days = vec![
            fl!("time-monday"),
            fl!("time-tuesday"),
            fl!("time-wednesday"),
            fl!("time-thursday"),
            fl!("time-friday"),
            fl!("time-saturday"),
            fl!("time-sunday"),
            fl!("time-weekdays"),
        ];
        let day = Dropdown::new(
            "update-day",
            days,
            INTERVALS.iter().position(|i| same(i, &interval)),
            cx.listener(move |this, index: &usize, _, cx| {
                if let Some(interval) = INTERVALS.get(*index).copied() {
                    this.change(Change::Schedule(interval, at, minute), cx);
                }
            }),
        );
        let hours = Dropdown::new(
            "update-hour",
            (1..=12).map(|hour| format!("{hour:02}")).collect(),
            Some(usize::from(hour) - 1),
            cx.listener(move |this, index: &usize, _, cx| {
                let at = twenty_four(*index as u8 + 1, afternoon);
                this.change(Change::Schedule(interval, at, minute), cx);
            }),
        );
        let minutes = Dropdown::new(
            "update-minute",
            (0..60).map(|minute| format!("{minute:02}")).collect(),
            Some(usize::from(minute)),
            cx.listener(move |this, index: &usize, _, cx| {
                this.change(Change::Schedule(interval, at, *index as u8), cx);
            }),
        );
        let half = Dropdown::new(
            "update-half",
            vec![fl!("time-am"), fl!("time-pm")],
            Some(usize::from(afternoon)),
            cx.listener(move |this, index: &usize, _, cx| {
                let at = twenty_four(hour, *index == 1);
                this.change(Change::Schedule(interval, at, minute), cx);
            }),
        );
        let control = div()
            .flex()
            .gap(px(8.0))
            .child(day)
            .child(hours)
            .child(minutes)
            .child(half);
        ui::row(fl!("system-and-app-updates", "schedule"), None, control)
    }
}

impl Render for Updates {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().flex().flex_col();
        let Some((config, local)) = self.loaded.take() else {
            return page;
        };

        let chosen = if local.enabled {
            FREQUENCIES
                .iter()
                .position(|f| same(f, &local.notification_frequency))
                .map(|index| index + 1)
        } else {
            Some(0)
        };
        let frequency = Dropdown::new(
            "update-notifications",
            vec![
                fl!("disabled"),
                fl!("frequency-daily"),
                fl!("frequency-weekly"),
                fl!("frequency-monthly"),
            ],
            chosen,
            cx.listener(|this, index: &usize, _, cx| {
                let frequency = index.checked_sub(1).and_then(|i| FREQUENCIES.get(i));
                this.change(Change::Notify(frequency.copied()), cx);
            }),
        );
        let mut rows = vec![
            ui::row(
                fl!("system-and-app-updates", "notifications-toggle"),
                None,
                frequency,
            ),
            ui::toggle(
                "auto-update",
                fl!("system-and-app-updates", "automatic-toggle"),
                None,
                config.auto_update,
                cx.listener(|this, on: &bool, _, cx| this.change(Change::Automatic(*on), cx)),
                cx,
            ),
        ];
        if config.auto_update {
            rows.push(self.schedule(&config, cx));
        }
        self.loaded = Some((config, local));
        page.child(ui::section(None, rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_hour_survives_the_twelve_hour_clock() {
        for hour in 0..24 {
            let (shown, afternoon) = twelve(hour);
            assert!((1..=12).contains(&shown));
            assert_eq!(twenty_four(shown, afternoon), hour);
        }
    }
}
