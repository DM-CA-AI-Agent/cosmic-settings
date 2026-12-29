use i18n_embed::DesktopLanguageRequester;
use i18n_embed::fluent::{FluentLanguageLoader, fluent_language_loader};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../i18n"]
struct Localizations;

pub static LANGUAGE_LOADER: std::sync::LazyLock<FluentLanguageLoader> =
    std::sync::LazyLock::new(|| {
        let loader: FluentLanguageLoader = fluent_language_loader!();
        let requested_languages = DesktopLanguageRequester::requested_languages();
        let _result = i18n_embed::select(&loader, &Localizations, &requested_languages);
        // No invisible direction marks around the values put into messages.
        loader.set_use_isolating(false);
        loader
    });

/// A translated message, an attribute of one, or either with arguments.
#[macro_export]
macro_rules! fl {
    ($message_id:literal) => {{ i18n_embed_fl::fl!($crate::localize::LANGUAGE_LOADER, $message_id) }};

    ($message_id:literal, $($args:tt)*) => {{
        i18n_embed_fl::fl!($crate::localize::LANGUAGE_LOADER, $message_id, $($args)*)
    }};
}
