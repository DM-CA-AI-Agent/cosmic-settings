//! Time zone, network time and how the panel shows the clock.

use cosmic_gpui::{Button, ButtonKind, TextInput};
use gpui::prelude::*;
use gpui::{
    AppContext, Context, Entity, IntoElement, Render, Task, UniformListScrollHandle, Window, div,
    px, uniform_list,
};
use timedate1_zbus::TimeDateProxy;

use crate::ui::{self, Dropdown};

/// The days a week can start on, with the numbers the clock applet stores.
const FIRST_DAYS: [usize; 4] = [4, 5, 6, 0];

#[derive(Clone, Default)]
struct Clock {
    ntp: bool,
    zone: String,
    zones: Vec<String>,
}

async fn load() -> zbus::Result<Clock> {
    let connection = zbus::Connection::system().await?;
    let proxy = TimeDateProxy::new(&connection).await?;
    let can_ntp = proxy.can_ntp().await.unwrap_or_default();
    Ok(Clock {
        ntp: can_ntp && proxy.ntp().await.unwrap_or_default(),
        zone: proxy.timezone().await.unwrap_or_default(),
        zones: proxy.list_timezones().await.unwrap_or_default(),
    })
}

async fn set_zone(zone: String) -> zbus::Result<()> {
    let connection = zbus::Connection::system().await?;
    let proxy = TimeDateProxy::new(&connection).await?;
    proxy.set_timezone(&zone, true).await?;
    proxy.set_ntp(true, true).await
}

/// The zones whose name has `query` in it, ignoring case and `_`.
fn matching(zones: &[String], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    zones
        .iter()
        .filter(|zone| {
            zone.to_lowercase().contains(&query)
                || zone.replace('_', " ").to_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

pub struct DateTime {
    runtime: tokio::runtime::Handle,
    applet: Option<cosmic_config::Config>,
    military: bool,
    seconds: bool,
    weekday: bool,
    date: bool,
    first_day: usize,
    clock: Clock,
    choosing: bool,
    search: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    _load: Task<()>,
}

impl DateTime {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let applet = super::config("com.system76.CosmicAppletTime");
        let flag = |key, default| super::read(applet.as_ref(), key, default);
        let search = cx.new(|cx| TextInput::new(fl!("time-zone"), cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            military: flag("military_time", false),
            seconds: flag("show_seconds", false),
            weekday: flag("show_weekday", false),
            date: flag("show_date_in_top_panel", true),
            first_day: super::read(applet.as_ref(), "first_day_of_week", 6),
            applet,
            runtime,
            clock: Clock::default(),
            choosing: false,
            search,
            scroll: UniformListScrollHandle::new(),
            _load: Task::ready(()),
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let loading = self.runtime.spawn(load());
        self._load = cx.spawn(async move |this, cx| match loading.await {
            Ok(Ok(clock)) => {
                let _ = this.update(cx, |this, cx| {
                    this.clock = clock;
                    cx.notify();
                });
            }
            Ok(Err(error)) => tracing::error!(%error, "failed to read the clock"),
            Err(error) => tracing::error!(%error, "failed to read the clock"),
        });
    }

    fn choose(&mut self, zone: String, cx: &mut Context<Self>) {
        self.choosing = false;
        let setting = self.runtime.spawn(set_zone(zone));
        cx.spawn(async move |this, cx| {
            match setting.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::error!(%error, "failed to set the time zone"),
                Err(error) => tracing::error!(%error, "failed to set the time zone"),
            }
            // Shows what the system ended up with either way.
            let _ = this.update(cx, |this, cx| this.reload(cx));
        })
        .detach();
        cx.notify();
    }

    fn zone_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let zones = matching(&self.clock.zones, self.search.read(cx).text());
        let count = zones.len();
        let view = cx.entity();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(self.search.clone())
            .child(
                uniform_list("zones", count, move |range, _, _| {
                    range
                        .map(|index| {
                            let zone = zones[index].clone();
                            let view = view.clone();
                            Button::new(("zone", index), zone.replace('_', " "))
                                .kind(ButtonKind::Text)
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |this, cx| this.choose(zone.clone(), cx));
                                })
                        })
                        .collect()
                })
                .track_scroll(&self.scroll)
                .h(px(280.0)),
            )
    }
}

impl Render for DateTime {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = jiff::ZonedDateTime::now();
        let now = match (self.military, self.seconds) {
            (true, true) => now.strftime("%A %-d %B %Y, %H:%M:%S"),
            (true, false) => now.strftime("%A %-d %B %Y, %H:%M"),
            (false, true) => now.strftime("%A %-d %B %Y, %-I:%M:%S %p"),
            (false, false) => now.strftime("%A %-d %B %Y, %-I:%M %p"),
        }
        .to_string();

        let clock = [ui::row(
            fl!("time-date"),
            self.clock.ntp.then(|| fl!("time-date", "auto-ntp")),
            ui::value(now),
        )];

        let choosing = self.choosing;
        let zone_button = Button::new(
            "choose-zone",
            format!("{}  ▾", self.clock.zone.replace('_', " ")),
        )
        .disabled(self.clock.zones.is_empty())
        .on_click(cx.listener(move |this, _, window, cx| {
            this.choosing = !choosing;
            this.search.update(cx, |search, cx| search.clear(cx));
            if this.choosing {
                window.focus(&gpui::Focusable::focus_handle(this.search.read(cx), cx), cx);
            }
            cx.notify();
        }));
        let mut zone = vec![ui::row(fl!("time-zone"), None, zone_button)];
        if choosing {
            zone.push(self.zone_list(cx).into_any_element());
        }

        let toggle =
            |id, label, on, key: &'static str, set: fn(&mut Self, bool), cx: &mut Context<Self>| {
                ui::toggle(
                    id,
                    label,
                    None,
                    on,
                    cx.listener(move |this, on: &bool, _, cx| {
                        set(this, *on);
                        super::write(this.applet.as_ref(), key, *on);
                        cx.notify();
                    }),
                    cx,
                )
            };
        let first_day = Dropdown::new(
            "first-day",
            vec![
                fl!("time-format", "friday"),
                fl!("time-format", "saturday"),
                fl!("time-format", "sunday"),
                fl!("time-format", "monday"),
            ],
            FIRST_DAYS.iter().position(|day| *day == self.first_day),
            cx.listener(|this, index: &usize, _, cx| {
                if let Some(day) = FIRST_DAYS.get(*index) {
                    this.first_day = *day;
                    super::write(this.applet.as_ref(), "first_day_of_week", *day);
                    cx.notify();
                }
            }),
        );
        let format = [
            toggle(
                "military",
                fl!("time-format", "twenty-four"),
                self.military,
                "military_time",
                |this, on| this.military = on,
                cx,
            ),
            toggle(
                "seconds",
                fl!("time-format", "show-seconds"),
                self.seconds,
                "show_seconds",
                |this, on| this.seconds = on,
                cx,
            ),
            toggle(
                "weekday",
                fl!("time-format", "show-weekday"),
                self.weekday,
                "show_weekday",
                |this, on| this.weekday = on,
                cx,
            ),
            toggle(
                "show-date",
                fl!("time-format", "date"),
                self.date,
                "show_date_in_top_panel",
                |this, on| this.date = on,
                cx,
            ),
            ui::row(fl!("time-format", "first"), None, first_day),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(ui::section(None, clock, cx))
            .child(ui::section(None, zone, cx))
            .child(ui::section(Some(fl!("time-format")), format, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_match_with_spaces_and_any_case() {
        let zones = ["America/Los_Angeles".to_string(), "Europe/Paris".into()];
        assert_eq!(matching(&zones, "los angeles"), ["America/Los_Angeles"]);
        assert_eq!(matching(&zones, "PAR"), ["Europe/Paris"]);
        assert_eq!(matching(&zones, "").len(), 2);
    }
}
