//! The tree of settings pages and the names they're opened by.

use gpui::{AnyView, AppContext, Context};

use crate::pages::about::About;
use crate::pages::accessibility::{self, Accessibility};
use crate::pages::appearance::Appearance;
use crate::pages::bluetooth::Bluetooth;
use crate::pages::date_time::DateTime;
use crate::pages::default_apps::DefaultApps;
use crate::pages::displays::Displays;
use crate::pages::input::{Device, Input};
use crate::pages::keyboard::Keyboard;
use crate::pages::legacy_apps::LegacyApps;
use crate::pages::network::{Network, Open, View};
use crate::pages::panel::{Panel, Which};
use crate::pages::power::Power;
use crate::pages::region::Region;
use crate::pages::shortcuts::Shortcuts;
use crate::pages::sound::Sound;
use crate::pages::startup_apps::StartupApps;
use crate::pages::tablet::Tablet;
#[cfg(feature = "pop-os")]
use crate::pages::updates::Updates;
use crate::pages::users::Users;
use crate::pages::wallpaper::Wallpaper;
use crate::pages::windows::Windows;
use crate::pages::workspaces::Workspaces;
use crate::shell::Shell;

macro_rules! pages {
    ($($(#[$only:meta])? $variant:ident($command:literal, $depth:literal, $title:expr),)*) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum PageId {
            $($(#[$only])? $variant,)*
        }

        /// Every page, in the order the sidebar lists them.
        pub const PAGES: &[PageId] = &[$($(#[$only])? PageId::$variant,)*];

        impl PageId {
            /// The name `cosmic-settings <name>` opens the page by.
            pub fn command(self) -> &'static str {
                match self {
                    $($(#[$only])? Self::$variant => $command,)*
                }
            }

            /// How deeply the page is nested.
            pub fn depth(self) -> u8 {
                match self {
                    $($(#[$only])? Self::$variant => $depth,)*
                }
            }

            pub fn title(self) -> String {
                match self {
                    $($(#[$only])? Self::$variant => $title,)*
                }
            }
        }
    };
}

pages! {
    Network("network", 0, fl!("network-and-wireless")),
    Wireless("wireless", 1, fl!("wifi")),
    Wired("wired", 1, fl!("wired")),
    Vpn("vpn", 1, fl!("vpn")),
    Bluetooth("bluetooth", 0, fl!("bluetooth")),
    Accessibility("accessibility", 0, fl!("accessibility")),
    Magnifier("accessibility-magnifier", 1, fl!("magnifier")),
    Desktop("desktop", 0, fl!("desktop")),
    Wallpaper("wallpaper", 1, fl!("wallpaper")),
    Appearance("appearance", 1, fl!("appearance")),
    Panel("panel", 1, fl!("panel")),
    Dock("dock", 1, fl!("dock")),
    Windows("window-management", 1, fl!("window-management")),
    Workspaces("workspaces", 1, fl!("workspaces")),
    Displays("displays", 0, fl!("display")),
    Sound("sound", 0, fl!("sound")),
    Power("power", 0, fl!("power")),
    Input("input", 0, fl!("input-devices")),
    Keyboard("keyboard", 1, fl!("keyboard")),
    Shortcuts("keyboard-shortcuts", 1, fl!("keyboard-shortcuts")),
    Mouse("mouse", 1, fl!("mouse")),
    Touchpad("touchpad", 1, fl!("touchpad")),
    Tablet("drawing-tablet", 1, fl!("drawing-tablet")),
    Applications("applications", 0, fl!("applications")),
    DefaultApps("default-apps", 1, fl!("default-apps")),
    StartupApps("startup-apps", 1, fl!("startup-apps")),
    LegacyApps("legacy-applications", 1, fl!("legacy-applications")),
    Time("time", 0, fl!("time")),
    DateTime("date-time", 1, fl!("time-date")),
    Region("region-language", 1, fl!("time-region")),
    System("system", 0, fl!("system")),
    Users("users", 1, fl!("users")),
    About("about", 1, fl!("about")),
    #[cfg(feature = "pop-os")]
    Updates("os-updates", 1, fl!("system-and-app-updates")),
}

/// The page `name` opens. Names upstream spells more than one way all work.
pub fn named(name: &str) -> Option<PageId> {
    let name = match name {
        "accessibility-osk" => "accessibility",
        "dock-applet" => "dock",
        "panel-applet" => "panel",
        other => other,
    };
    PAGES.iter().copied().find(|page| page.command() == name)
}

/// The pages directly under `parent`.
pub fn children(parent: PageId) -> Vec<PageId> {
    PAGES
        .iter()
        .copied()
        .skip_while(|page| *page != parent)
        .skip(1)
        .take_while(|page| page.depth() > parent.depth())
        .collect()
}

fn parent(page: PageId) -> Option<PageId> {
    let index = PAGES.iter().position(|p| *p == page)?;
    PAGES[..index]
        .iter()
        .rev()
        .copied()
        .find(|p| p.depth() < page.depth())
}

/// What the sidebar shows: while searching, every page whose title matches;
/// otherwise the top pages, with the current one's group opened.
pub fn listed(current: PageId, query: &str) -> Vec<(PageId, u8)> {
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        return PAGES
            .iter()
            .filter(|page| page.title().to_lowercase().contains(&query))
            .map(|page| (*page, 0))
            .collect();
    }
    let group = parent(current).unwrap_or(current);
    PAGES
        .iter()
        .filter(|page| page.depth() == 0 || parent(**page) == Some(group))
        .map(|page| (*page, page.depth()))
        .collect()
}

/// A fresh view of `page`, if it has been ported.
pub fn build(
    page: PageId,
    runtime: &tokio::runtime::Handle,
    cx: &mut Context<Shell>,
) -> Option<AnyView> {
    let runtime = runtime.clone();
    Some(match page {
        PageId::Network => {
            let overview = cx.new(|cx| Network::new(View::Overview, runtime, cx));
            cx.subscribe(&overview, |shell, _, Open(page), cx| shell.open(*page, cx))
                .detach();
            overview.into()
        }
        PageId::Wireless => cx.new(|cx| Network::new(View::Wifi, runtime, cx)).into(),
        PageId::Wired => cx.new(|cx| Network::new(View::Wired, runtime, cx)).into(),
        PageId::Vpn => cx.new(|cx| Network::new(View::Vpn, runtime, cx)).into(),
        PageId::Accessibility => {
            let overview =
                cx.new(|cx| Accessibility::new(accessibility::View::Overview, runtime, cx));
            cx.subscribe(&overview, |shell, _, Open(page), cx| shell.open(*page, cx))
                .detach();
            overview.into()
        }
        PageId::Magnifier => cx
            .new(|cx| Accessibility::new(accessibility::View::Magnifier, runtime, cx))
            .into(),
        PageId::Region => cx.new(|cx| Region::new(runtime, cx)).into(),
        PageId::Users => cx.new(|cx| Users::new(runtime, cx)).into(),
        #[cfg(feature = "pop-os")]
        PageId::Updates => cx.new(|cx| Updates::new(runtime, cx)).into(),
        PageId::DefaultApps => cx.new(|cx| DefaultApps::new(runtime, cx)).into(),
        PageId::StartupApps => cx.new(|cx| StartupApps::new(runtime, cx)).into(),
        PageId::LegacyApps => cx.new(|cx| LegacyApps::new(runtime, cx)).into(),
        PageId::About => cx.new(|cx| About::new(runtime, cx)).into(),
        PageId::DateTime => cx.new(|cx| DateTime::new(runtime, cx)).into(),
        PageId::Wallpaper => cx.new(|cx| Wallpaper::new(runtime, cx)).into(),
        PageId::Appearance => cx.new(Appearance::new).into(),
        PageId::Keyboard => cx.new(Keyboard::new).into(),
        PageId::Shortcuts => cx.new(Shortcuts::new).into(),
        PageId::Panel => cx
            .new(|cx| Panel::new(Which::Panel, runtime.clone(), cx))
            .into(),
        PageId::Dock => cx
            .new(|cx| Panel::new(Which::Dock, runtime.clone(), cx))
            .into(),
        PageId::Sound => cx.new(|cx| Sound::new(runtime, cx)).into(),
        PageId::Bluetooth => cx.new(|cx| Bluetooth::new(runtime, cx)).into(),
        PageId::Displays => cx.new(|cx| Displays::new(runtime, cx)).into(),
        PageId::Power => cx.new(|cx| Power::new(runtime, cx)).into(),
        PageId::Mouse => cx.new(|_| Input::new(Device::Mouse)).into(),
        PageId::Tablet => cx.new(|cx| Tablet::new(runtime, cx)).into(),
        PageId::Touchpad => cx.new(|_| Input::new(Device::Touchpad)).into(),
        PageId::Windows => cx.new(Windows::new).into(),
        PageId::Workspaces => cx.new(|_| Workspaces::new()).into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_opens_by_its_name() {
        for page in PAGES {
            assert_eq!(named(page.command()), Some(*page));
        }
        assert_eq!(named("panel-applet"), Some(PageId::Panel));
        assert_eq!(named("nonsense"), None);
    }

    #[test]
    fn the_sidebar_opens_only_the_current_group() {
        let listed: Vec<_> = listed(PageId::Mouse, "").iter().map(|p| p.0).collect();
        assert!(listed.contains(&PageId::Touchpad));
        assert!(listed.contains(&PageId::Network));
        assert!(!listed.contains(&PageId::Wireless));
        assert_eq!(children(PageId::Time), [PageId::DateTime, PageId::Region]);
    }
}
