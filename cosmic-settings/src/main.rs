//! COSMIC Settings on GPUI.

// The upstream files compiled into this crate reach cosmic-config this way.
extern crate self as cosmic;
pub use cosmic_config;

#[macro_use]
mod localize;
mod command;
mod page;
mod pages;
mod shell;
mod ui;

use crate::pages::appearance;
use cosmic_gpui::{Activation, CosmicTheme, Instance, single_instance};
use futures::StreamExt;
use gpui::{
    App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, px,
    size,
};

const APP_ID: &str = "com.system76.CosmicSettings";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"))
        .format_timestamp_millis()
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let request = match command::parse(&args) {
        command::Command::Open(page) => page,
        command::Command::ImportTheme(path) => return Ok(appearance::import_file(&path)?),
        command::Command::ExportTheme(path) => return Ok(appearance::export_file(&path)?),
    };
    if request
        .as_deref()
        .is_some_and(|name| page::named(name).is_none())
    {
        eprintln!("usage: cosmic-settings [page]\n\npages:");
        for page in page::PAGES {
            eprintln!("  {}", page.command());
        }
        std::process::exit(2);
    }

    let runtime = tokio::runtime::Runtime::new()?;
    // A second `cosmic-settings` hands its page to the open window.
    let activations = match runtime.block_on(single_instance(APP_ID, request.as_deref())) {
        Ok(Instance::Forwarded) => return Ok(()),
        Ok(Instance::Primary(connection, activations)) => Some((connection, activations)),
        Err(error) => {
            log::warn!("running without single instance: {error}");
            None
        }
    };
    let start = request
        .as_deref()
        .and_then(page::named)
        .unwrap_or(page::PageId::Wallpaper);
    let handle = runtime.handle().clone();

    gpui_platform::application().run(move |cx: &mut App| {
        CosmicTheme::set_mode(cosmic_gpui::Mode::System, cx);
        CosmicTheme::follow_changes(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1024.0), px(768.0)),
                cx,
            ))),
            window_min_size: Some(size(px(360.0), px(300.0))),
            app_id: Some(APP_ID.into()),
            titlebar: Some(TitlebarOptions {
                title: Some(fl!("app").into()),
                ..Default::default()
            }),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |_, cx| {
            cx.new(|cx| shell::Shell::new(handle, start, cx))
        });
        cx.spawn(async move |cx| {
            let window = match opened.await {
                Ok(window) => window,
                Err(error) => {
                    log::error!("failed to open the window: {error:#}");
                    cx.update(|cx| cx.quit());
                    return;
                }
            };
            // The connection holds the name for as long as it lives.
            let Some((_connection, mut activations)) = activations else {
                return;
            };
            while let Some(activation) = activations.next().await {
                let page = match &activation {
                    Activation::Action { action, .. } => page::named(action),
                    Activation::Activate { .. } => None,
                };
                let shown = window.update(cx, |shell, window, cx| {
                    if let Some(page) = page {
                        shell.open(page, cx);
                    }
                    window.activate_window();
                });
                if shown.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}
