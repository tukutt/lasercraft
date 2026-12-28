//! The window's language: the choice in Settings, or the system's.
use lasercraft::app_preferences::Language;
use lasercraft_ui_model::i18n::{Locale, set_locale};
use std::sync::LazyLock;

/// The system's language when the app started. Tests read English.
static SYSTEM: LazyLock<Locale> = LazyLock::new(|| {
    if cfg!(test) {
        return Locale::English;
    }
    sys_locale::get_locale().map_or(Locale::English, |tag| Locale::from_tag(&tag))
});

pub fn locale(choice: Language) -> Locale {
    match choice {
        Language::System => *SYSTEM,
        Language::English => Locale::English,
        Language::French => Locale::French,
    }
}

/// Draws this frame in `choice`.
pub fn apply(choice: Language) {
    set_locale(locale(choice));
}

/// The Settings menu entry, also shown when the choice is saved.
pub fn label(choice: Language) -> &'static str {
    match choice {
        Language::System => "Language: follow system",
        // Each in its own language, so it can be found again.
        Language::English => "Language: English",
        Language::French => "Langue : français",
    }
}
