//! Preferred languages and the region dates and numbers are written for.

use std::collections::BTreeSet;

use cosmic_config::ConfigGet;
use cosmic_gpui::{Button, ButtonKind, TextInput, TextInputEvent, body, icon_button};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, Render, Subscription, Window, div, px,
};
use icu::datetime::input::{Date, DateTime, Time};
use icu::datetime::{DateTimeFormatter, DateTimeFormatterPreferences, fieldsets};
use icu::decimal::DecimalFormatter;
use icu::decimal::input::Decimal;
use icu::locale::Locale;

use crate::ui;

const SELECTOR: &str = "gnome-language-selector";
/// Matches shown in a list; typing narrows it.
const SHOWN: usize = 12;

#[derive(Clone)]
struct SystemLocale {
    code: String,
    /// The language first, then the country.
    language: String,
    /// The country first, then the language.
    region: String,
}

#[derive(Clone, Default)]
struct Samples {
    date: String,
    time: String,
    date_time: String,
    number: String,
}

struct Loaded {
    /// The preferred languages, most wanted first.
    chosen: Vec<String>,
    available: Vec<SystemLocale>,
    language: Option<String>,
    region: Option<String>,
    samples: Samples,
    selector: bool,
}

/// `de_DE.UTF-8@euro` without its encoding and modifier.
fn base(locale: &str) -> &str {
    let locale = locale.split('.').next().unwrap_or(locale);
    locale.split('@').next().unwrap_or(locale)
}

fn parse(locale: &str) -> Option<Locale> {
    base(locale).replacen('_', "-", 1).parse().ok()
}

/// The UTF-8 locales among the lines of `locale -a`.
fn utf8_locales(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| {
            let mut parts = line.splitn(2, '.');
            let name = parts.next().unwrap_or_default();
            let encoding = parts.next().unwrap_or_default();
            let encoding = encoding.split('@').next().unwrap_or_default();
            name != "C"
                && name != "POSIX"
                && (encoding.eq_ignore_ascii_case("utf8") || encoding.eq_ignore_ascii_case("utf-8"))
        })
        .map(str::to_owned)
        .collect()
}

/// The `LANGUAGE` variable for these preferences. English ends the list: it is
/// what applications are written in, so there is nothing to fall back past it.
fn language_list(locales: &[String]) -> String {
    let mut parts = Vec::new();
    for locale in locales {
        let base = base(locale);
        let language = base.split('_').next().unwrap_or(base);
        parts.push(base);
        if language != base {
            parts.push(language);
        }
        if language == "en" {
            break;
        }
    }
    parts.join(":")
}

/// `LANG` takes the language and every format takes the region.
fn settings(language: &str, region: &str) -> Vec<String> {
    let formats = [
        "ADDRESS",
        "IDENTIFICATION",
        "MEASUREMENT",
        "MONETARY",
        "NAME",
        "NUMERIC",
        "PAPER",
        "TELEPHONE",
        "TIME",
    ];
    std::iter::once(format!("LANG={language}"))
        .chain(formats.iter().map(|name| format!("LC_{name}={region}")))
        .collect()
}

fn samples(time: &str, numbers: &str) -> Samples {
    // 4 July 1776, at one in the afternoon to tell the clocks apart.
    let (Ok(date), Ok(clock)) = (
        Date::try_new_gregorian(1776, 7, 4),
        Time::try_new(13, 0, 0, 0),
    ) else {
        return Samples::default();
    };
    let at = DateTime { date, time: clock };
    let mut samples = Samples::default();
    if let Some(locale) = parse(time) {
        let prefs = DateTimeFormatterPreferences::from(&locale);
        if let Ok(format) = DateTimeFormatter::try_new(prefs, fieldsets::YMD::medium()) {
            samples.date = format.format(&at).to_string();
        }
        if let Ok(format) = DateTimeFormatter::try_new(prefs, fieldsets::T::medium()) {
            samples.time = format.format(&at).to_string();
        }
        if let Ok(format) = DateTimeFormatter::try_new(prefs, fieldsets::YMDT::long()) {
            samples.date_time = format.format(&at).to_string();
        }
    }
    if let Some(locale) = parse(numbers)
        && let Ok(format) = DecimalFormatter::try_new((&locale).into(), Default::default())
    {
        let mut value = Decimal::from(123456789);
        value.multiply_pow10(-2);
        samples.number = format.format(&value).to_string();
    }
    samples
}

/// Carries the region's clock and first day of the week over to the panel.
fn follow_region(region: &str) {
    let Some(config) = super::config("com.system76.CosmicAppletTime") else {
        return;
    };
    let Some(locale) = parse(region) else {
        return;
    };
    let prefs = DateTimeFormatterPreferences::from(&locale);
    if let (Ok(format), Ok(date), Ok(time)) = (
        DateTimeFormatter::try_new(prefs, fieldsets::T::medium()),
        Date::try_new_gregorian(2024, 1, 1),
        Time::try_new(13, 0, 0, 0),
    ) {
        let military = format
            .format(&DateTime { date, time })
            .to_string()
            .contains("13");
        super::write(Some(&config), "military_time", military);
    }
    let week = icu::calendar::week::WeekPreferences::from(&locale);
    if let Ok(week) = icu::calendar::week::WeekInformation::try_new(week) {
        // The applet counts from Monday.
        let first = week.first_weekday as usize - 1;
        super::write(Some(&config), "first_day_of_week", first);
    }
}

fn named(registry: &locales_rs::Registry, code: String) -> Option<SystemLocale> {
    let locale = registry.locale(&code)?;
    let language = gettextrs::dgettext("iso_639", &locale.language.display_name);
    let country = gettextrs::dgettext("iso_3166", &locale.territory.display_name);
    let mut letters = language.chars();
    let language = match letters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + letters.as_str(),
        None => language,
    };
    Some(SystemLocale {
        code,
        region: format!("{country} ({language})"),
        language: format!("{language} ({country})"),
    })
}

async fn system_locale() -> zbus::Result<Vec<(String, String)>> {
    let connection = zbus::Connection::system().await?;
    let proxy = locale1_zbus::locale1Proxy::new(&connection).await?;
    Ok(proxy
        .locale()
        .await?
        .iter()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect())
}

async fn load() -> Result<Loaded, String> {
    let system = system_locale().await.map_err(|error| error.to_string())?;
    let get = |name: &str| {
        system
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    let registry = locales_rs::Registry::new().map_err(|error| error.to_string())?;
    let listed = tokio::process::Command::new("locale")
        .arg("-a")
        .output()
        .await
        .map_err(|error| error.to_string())?;
    let mut seen = BTreeSet::new();
    let mut available: Vec<SystemLocale> = utf8_locales(&String::from_utf8_lossy(&listed.stdout))
        .into_iter()
        .filter_map(|code| named(&registry, code))
        .filter(|locale| seen.insert(locale.language.clone()))
        .collect();
    available.sort_by(|a, b| a.language.cmp(&b.language));

    let lang = get("LANG");
    let language = get("LC_ALL").or_else(|| lang.clone());
    let region = get("LC_TIME").or_else(|| lang.clone());
    let chosen = super::config("com.system76.CosmicSettings")
        .and_then(|config| config.get::<Vec<String>>("system_locales").ok())
        .unwrap_or_else(|| vec![lang.clone().unwrap_or_else(|| "en_US.UTF-8".into())]);
    let fallback = lang.unwrap_or_else(|| "en_US.UTF-8".into());
    let samples = samples(
        region.as_deref().unwrap_or(&fallback),
        get("LC_NUMERIC").as_deref().unwrap_or(&fallback),
    );
    let selector = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(SELECTOR).is_file()));
    Ok(Loaded {
        chosen,
        available,
        language,
        region,
        samples,
        selector,
    })
}

/// Asks systemd-localed, which has polkit ask the user if it must.
async fn set_locale(language: &str, region: &str) -> zbus::Result<()> {
    let connection = zbus::Connection::system().await?;
    let proxy = locale1_zbus::locale1Proxy::new(&connection).await?;
    let settings = settings(language, region);
    let settings: Vec<&str> = settings.iter().map(String::as_str).collect();
    proxy.set_locale(&settings, true).await
}

/// Sets this user's `LANGUAGE` through AccountsService.
async fn set_user_language(list: &str) -> zbus::Result<()> {
    let connection = zbus::Connection::system().await?;
    let uid = rustix::process::getuid().as_raw().into();
    let user = accounts_zbus::UserProxy::from_uid(&connection, uid).await?;
    user.set_language(list).await
}

/// What the open list is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picking {
    Language,
    Region,
}

/// A change to apply to the system before the page is read again.
enum Apply {
    Languages {
        list: String,
        /// The new first language and the region, if the first one changed.
        locale: Option<(String, String)>,
    },
    Region {
        language: String,
        region: String,
    },
    Install,
}

async fn apply(change: Apply) {
    match change {
        Apply::Languages { list, locale } => {
            if let Some((language, region)) = locale
                && let Err(error) = set_locale(&language, &region).await
            {
                tracing::error!(%error, "failed to set the system language");
            }
            if let Err(error) = set_user_language(&list).await {
                tracing::error!(%error, "failed to set the user's language");
            }
        }
        Apply::Region { language, region } => match set_locale(&language, &region).await {
            Ok(()) => follow_region(&region),
            Err(error) => tracing::error!(%error, "failed to set the region"),
        },
        Apply::Install => {
            if let Err(error) = tokio::process::Command::new(SELECTOR).status().await {
                tracing::error!(%error, "failed to open the language installer");
            }
        }
    }
}

pub struct Region {
    runtime: tokio::runtime::Handle,
    loaded: Option<Result<Loaded, String>>,
    picking: Option<Picking>,
    search: Entity<TextInput>,
    _search: Subscription,
}

impl Region {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(fl!("type-to-search"), cx));
        let searched = cx.subscribe(&search, |_, _, _: &TextInputEvent, cx| cx.notify());
        let mut page = Self {
            runtime,
            loaded: None,
            picking: None,
            search,
            _search: searched,
        };
        page.reload(None, cx);
        page
    }

    /// Applies `change`, if any, then reads the system again.
    fn reload(&mut self, change: Option<Apply>, cx: &mut Context<Self>) {
        let reading = self.runtime.spawn(async move {
            if let Some(change) = change {
                apply(change).await;
            }
            load().await
        });
        cx.spawn(async move |this, cx| {
            let Ok(loaded) = reading.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = &loaded {
                    tracing::error!(error, "failed to read the system's languages");
                }
                this.loaded = Some(loaded);
                cx.notify();
            });
        })
        .detach();
    }

    /// Changes the preferred languages, saves them and applies them.
    fn change(&mut self, edit: impl FnOnce(&mut Vec<String>), cx: &mut Context<Self>) {
        let Some(Ok(loaded)) = &mut self.loaded else {
            return;
        };
        let first = loaded.chosen.first().cloned();
        edit(&mut loaded.chosen);
        let chosen = loaded.chosen.clone();
        let locale = chosen
            .first()
            .filter(|now| Some(*now) != first.as_ref())
            .map(|language| {
                let region = loaded.region.clone().unwrap_or_else(|| language.clone());
                (language.clone(), region)
            });
        let change = Apply::Languages {
            list: language_list(&chosen),
            locale,
        };
        super::write(
            super::config("com.system76.CosmicSettings").as_ref(),
            "system_locales",
            chosen,
        );
        self.reload(Some(change), cx);
        cx.notify();
    }

    fn open(&mut self, picking: Option<Picking>, window: &mut Window, cx: &mut Context<Self>) {
        self.picking = picking;
        self.search.update(cx, |search, cx| search.clear(cx));
        if picking.is_some() {
            self.search.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn matches(
        &self,
        loaded: &Loaded,
        picking: Picking,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        loaded
            .available
            .iter()
            .filter(|locale| locale.language.to_lowercase().contains(&query))
            .filter(|locale| match picking {
                Picking::Language => !loaded.chosen.contains(&locale.code),
                Picking::Region => loaded.region.as_ref() != Some(&locale.code),
            })
            .take(SHOWN)
            .enumerate()
            .map(|(index, locale)| {
                let code = locale.code.clone();
                let name = match picking {
                    Picking::Language => locale.language.clone(),
                    Picking::Region => locale.region.clone(),
                };
                let label = match picking {
                    Picking::Language => fl!("add-language"),
                    Picking::Region => "✓".to_string(),
                };
                let button = Button::new(("pick", index), label)
                    .kind(ButtonKind::Text)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open(None, window, cx);
                        this.pick(picking, code.clone(), cx);
                    }));
                ui::row(name, None, button)
            })
            .collect()
    }

    fn pick(&mut self, picking: Picking, code: String, cx: &mut Context<Self>) {
        match picking {
            Picking::Language => self.change(|chosen| chosen.push(code), cx),
            Picking::Region => {
                let Some(Ok(loaded)) = &self.loaded else {
                    return;
                };
                let language = loaded.language.clone().unwrap_or_else(|| code.clone());
                self.reload(
                    Some(Apply::Region {
                        language,
                        region: code,
                    }),
                    cx,
                );
            }
        }
    }

    fn languages(&self, loaded: &Loaded, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let last = loaded.chosen.len().saturating_sub(1);
        loaded
            .chosen
            .iter()
            .enumerate()
            .map(|(index, code)| {
                let name = loaded
                    .available
                    .iter()
                    .find(|locale| &locale.code == code)
                    .map_or_else(|| code.clone(), |locale| locale.language.clone());
                let mut buttons = div().flex().gap(px(4.0));
                if index > 0 {
                    buttons = buttons.child(
                        icon_button(("up", index), "go-up-symbolic", "↑", cx).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.change(|chosen| chosen.swap(index, index - 1), cx)
                            }),
                        ),
                    );
                }
                if index < last {
                    buttons = buttons.child(
                        icon_button(("down", index), "go-down-symbolic", "↓", cx).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.change(|chosen| chosen.swap(index, index + 1), cx)
                            }),
                        ),
                    );
                }
                // There is always one language left.
                if last > 0 {
                    buttons = buttons.child(
                        icon_button(("remove", index), "edit-delete-symbolic", "✕", cx).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.change(
                                    |chosen| {
                                        chosen.remove(index);
                                    },
                                    cx,
                                )
                            }),
                        ),
                    );
                }
                ui::row(name, None, buttons)
            })
            .collect()
    }

    fn formats(&self, loaded: &Loaded, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let samples = loaded.samples.clone();
        let region = loaded
            .region
            .as_ref()
            .and_then(|code| loaded.available.iter().find(|l| &l.code == code))
            .map(|locale| locale.region.clone())
            .or_else(|| loaded.region.clone())
            .unwrap_or_default();
        let choose =
            Button::new("choose-region", region).on_click(cx.listener(|this, _, window, cx| {
                this.open(Some(Picking::Region), window, cx);
            }));
        let mut rows: Vec<AnyElement> = [
            (fl!("formatting", "dates"), samples.date),
            (fl!("formatting", "time"), samples.time),
            (fl!("formatting", "date-and-time"), samples.date_time),
            (fl!("formatting", "numbers"), samples.number),
        ]
        .into_iter()
        .map(|(label, sample)| ui::row(label, None, ui::value(sample)))
        .collect();
        rows.push(ui::row(fl!("region"), None, choose));
        rows
    }
}

impl Render for Region {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().flex().flex_col().gap(px(16.0));
        let loaded = match self.loaded.take() {
            None => return page,
            Some(Err(error)) => {
                let shown = page.child(body(error.clone()));
                self.loaded = Some(Err(error));
                return shown;
            }
            Some(Ok(loaded)) => loaded,
        };

        let page = if let Some(picking) = self.picking {
            let found = self.matches(&loaded, picking, cx);
            let title = match picking {
                Picking::Language => fl!("add-language"),
                Picking::Region => fl!("region"),
            };
            let cancel = Button::new("cancel-pick", fl!("cancel"))
                .on_click(cx.listener(|this, _, window, cx| this.open(None, window, cx)));
            let mut page =
                page.child(self.search.clone())
                    .child(ui::section(Some(title), found, cx));
            let mut buttons = div().flex().justify_end().gap(px(8.0));
            if picking == Picking::Language && loaded.selector {
                buttons = buttons.child(
                    Button::new("install", fl!("install-additional-languages")).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.open(None, window, cx);
                            this.reload(Some(Apply::Install), cx);
                        }),
                    ),
                );
            }
            page = page.child(buttons.child(cancel));
            page
        } else {
            let languages = self.languages(&loaded, cx);
            let formats = self.formats(&loaded, cx);
            let add = Button::new("add-language", fl!("add-language")).on_click(
                cx.listener(|this, _, window, cx| this.open(Some(Picking::Language), window, cx)),
            );
            page.child(ui::section(Some(fl!("preferred-languages")), languages, cx))
                .child(cosmic_gpui::caption(fl!("preferred-languages", "desc")).opacity(0.7))
                .child(div().flex().justify_end().child(add))
                .child(ui::section(Some(fl!("formatting")), formats, cx))
        };
        self.loaded = Some(Ok(loaded));
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_utf8_locales_are_offered() {
        let listed =
            "C\nC.utf8\nPOSIX\nen_US\n en_US.utf8 \nca_ES.UTF-8@valencia\nde_DE.iso88591\n";
        assert_eq!(utf8_locales(listed), ["en_US.utf8", "ca_ES.UTF-8@valencia"]);
    }

    #[test]
    fn the_language_list_stops_at_english() {
        let chosen = ["de_DE.UTF-8", "en_GB.UTF-8", "fr_FR.UTF-8"].map(String::from);
        assert_eq!(language_list(&chosen), "de_DE:de:en_GB:en");
    }

    #[test]
    fn formats_follow_the_region_and_lang_the_language() {
        let settings = settings("fr_FR.UTF-8", "en_GB.UTF-8");
        assert_eq!(settings.len(), 10);
        assert_eq!(settings[0], "LANG=fr_FR.UTF-8");
        assert!(
            settings[1..]
                .iter()
                .all(|line| line.ends_with("=en_GB.UTF-8"))
        );
    }

    #[test]
    fn samples_are_written_for_the_locale() {
        let german = samples("de_DE.UTF-8", "de_DE.UTF-8");
        assert_eq!(german.number, "1.234.567,89");
        assert!(german.time.starts_with("13"));
    }
}
