//! The interface's words in another language. English stays in the code: it is
//! the source and what shows when a translation is missing. `locales/fr.json`
//! gives the French of each text, keyed by its English.
//!
//! Text is translated where it is drawn, never where it is made: whatever the
//! CLI, MCP, project files, G-code or logs can see stays English. So a
//! function that returns a label returns English, and the view that shows it
//! calls [`tr`]. `tests/translations.rs` fails when a text has no French.
//!
//! The language belongs to the thread that draws, like the colours; every
//! other thread, and every test, stays English.
use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;

/// A language the interface can be drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    English,
    French,
}

impl Locale {
    /// The locale for a system language tag such as `fr_FR.UTF-8` or `en-GB`.
    pub fn from_tag(tag: &str) -> Self {
        match tag.split(['-', '_', '.']).next() {
            Some(language) if language.eq_ignore_ascii_case("fr") => Self::French,
            _ => Self::English,
        }
    }
}

thread_local! {
    static LOCALE: Cell<Locale> = const { Cell::new(Locale::English) };
}

/// Sets the language this thread draws in; returns whether it changed.
pub fn set_locale(locale: Locale) -> bool {
    LOCALE.replace(locale) != locale
}

pub fn locale() -> Locale {
    LOCALE.get()
}

pub static FRENCH_JSON: &str = include_str!("../locales/fr.json");

static FRENCH: LazyLock<HashMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(FRENCH_JSON).expect("locales/fr.json"));

fn find(text: &str) -> Option<&'static str> {
    match locale() {
        Locale::English => None,
        Locale::French => FRENCH.get(text).map(String::as_str),
    }
}

/// Text a view can draw: a literal, or text put together earlier.
pub trait Text {
    fn translated(self) -> Self;
}
impl Text for &'static str {
    fn translated(self) -> Self {
        find(self).unwrap_or(self)
    }
}
impl Text for String {
    fn translated(self) -> Self {
        match locale() {
            Locale::English => self,
            _ => tr_text(&self),
        }
    }
}

/// `text` in the language being drawn.
pub fn tr<T: Text>(text: T) -> T {
    text.translated()
}

/// [`tr`] for a word whose translation depends on where it is used; the
/// French is under `context|text`.
pub fn tr_in(context: &str, text: &'static str) -> &'static str {
    match locale() {
        Locale::English => text,
        Locale::French => find(&format!("{context}|{text}")).unwrap_or_else(|| tr(text)),
    }
}

/// [`tr`] for text only known at run time: a refusal from the engine, a
/// numbered name such as `Rectangle #2` or `3 Score`, or parts joined by ` · `.
pub fn tr_text(text: &str) -> String {
    if locale() == Locale::English {
        return text.to_owned();
    }
    if let Some(found) = find(text) {
        return found.to_owned();
    }
    if text.contains(" · ") && by_pattern(text).is_none() {
        return text
            .split(" · ")
            .map(tr_text)
            .collect::<Vec<_>>()
            .join(" · ");
    }
    let word = text.trim_start_matches(|c: char| c.is_ascii_digit());
    match find(word.trim_start()) {
        Some(found) if word.len() < text.len() && word.starts_with(' ') => {
            format!("{} {found}", &text[..text.len() - word.len()])
        }
        _ => by_pattern(text)
            .or_else(|| {
                // `Elapsed: 00:01:02`
                let (label, value) = text.split_once(": ")?;
                Some(format!("{}\u{a0}: {}", find(label)?, tr_text(value)))
            })
            .or_else(|| {
                // `X spacing (mm)`
                let (label, unit) = text.strip_suffix(')')?.rsplit_once(" (")?;
                Some(format!("{} ({unit})", find(label)?))
            })
            .unwrap_or_else(|| tr_name(text)),
    }
}

/// A sentence the engine already put its values in, such as `Width must be
/// 1 to 9`, found again through its translation's `{a} must be {b} to {c}`.
fn by_pattern(text: &str) -> Option<String> {
    PATTERNS.iter().find_map(|(english, parts)| {
        let mut rest = text.strip_prefix(parts[0].1.as_str())?;
        let mut values: Vec<(&str, &str)> = Vec::new();
        for (index, (name, after)) in parts.iter().enumerate().skip(1) {
            let end = match (after.is_empty(), index + 1 == parts.len()) {
                (true, true) => rest.len(),
                (_, true) => rest.strip_suffix(after.as_str())?.len(),
                _ => rest.find(after.as_str())?,
            };
            if end == 0 {
                return None;
            }
            values.push((name, rest[..end].trim_start()));
            rest = &rest[end + after.len()..];
        }
        let values: Vec<(&str, &dyn Display)> = values
            .iter()
            .map(|(name, value)| (*name, value as &dyn Display))
            .collect();
        Some(fill_shown(find(english)?, &values))
    })
}

/// The French sentences with values, cut at each one: its name and the text
/// after it. Those with too few words of their own would match anything.
type Pattern = (String, Vec<(String, String)>);
static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let mut patterns: Vec<Pattern> = FRENCH
        .keys()
        .filter(|key| key.contains('{') && !key.contains('|'))
        .map(|key| {
            let mut pieces = key.split('{');
            let mut parts = vec![(String::new(), pieces.next().unwrap_or("").to_owned())];
            parts.extend(pieces.map(|piece| {
                let (name, after) = piece.split_once('}').unwrap_or((piece, ""));
                (name.to_owned(), after.to_owned())
            }));
            (key.clone(), parts)
        })
        .filter(|(_, parts)| {
            // `Pause: {error}` says what failed.
            if parts[0].1.ends_with(": ") {
                return true;
            }
            let own = parts.iter().map(|(_, after)| after);
            own.flat_map(|after| after.chars())
                .filter(|c| c.is_alphabetic())
                .count()
                >= 8
        })
        .collect();
    // The most specific first, and always in the same order.
    patterns.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    patterns
});

/// Runs `work` in `locale`, for a thread that draws for the window: the
/// phone's page, or the camera's refusal.
pub fn with_locale<T>(locale: Locale, work: impl FnOnce() -> T) -> T {
    let before = LOCALE.replace(locale);
    let result = work();
    LOCALE.set(before);
    result
}

/// The name of an object, layer or sheet: only the app's own numbered ones
/// (`Rectangle #2`, `Layer 1`) are translated, never what a person typed.
pub fn tr_name(text: &str) -> String {
    let name = text.trim_end_matches(|c: char| c.is_ascii_digit());
    let word = name.trim_end_matches([' ', '#']);
    match find(&format!("name|{word}")).or_else(|| find(word)) {
        Some(found) if name.len() < text.len() && word.len() < name.len() => {
            format!("{found}{}", &text[word.len()..])
        }
        _ => text.to_owned(),
    }
}

/// `text`, already translated, with its `values` translated and put in.
pub fn fill_shown(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let words: Vec<_> = values
        .iter()
        .map(|(name, value)| (*name, tr_text(&value.to_string())))
        .collect();
    let values: Vec<_> = words
        .iter()
        .map(|(name, value)| (*name, value as &dyn Display))
        .collect();
    fill(text, &values)
}

/// Puts `values` in the `{name}` places of `text`.
pub fn fill(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let (before, after) = rest.split_at(open);
        out.push_str(before);
        let value = after[1..].find('}').and_then(|close| {
            let name = &after[1..=close];
            let (_, value) = values.iter().find(|(key, _)| *key == name)?;
            Some((value, &after[close + 2..]))
        });
        match value {
            Some((value, after)) => {
                out.push_str(&value.to_string());
                rest = after;
            }
            None => {
                out.push('{');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A translated text with values in it: `t!("{count} objects", count = 3)`.
#[macro_export]
macro_rules! t {
    ($text:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::fill_shown(
            $crate::i18n::tr($text),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*],
        )
    };
}

/// A message kept in English, which the CLI and MCP read, together with what
/// the window shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub english: String,
    pub shown: String,
}

impl Message {
    /// Adds a sentence, in both languages.
    pub fn push(&mut self, more: impl Into<Message>) {
        let more = more.into();
        self.english += &more.english;
        self.shown += &more.shown;
    }
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        Self {
            english: text.to_owned(),
            shown: tr_text(text),
        }
    }
}
impl From<String> for Message {
    fn from(text: String) -> Self {
        Self {
            shown: tr_text(&text),
            english: text,
        }
    }
}
impl From<&String> for Message {
    fn from(text: &String) -> Self {
        text.as_str().into()
    }
}

/// A [`Message`] with values in it: `message!("{count} objects", count = 3)`.
#[macro_export]
macro_rules! message {
    ($text:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        let values: &[(&str, &dyn ::std::fmt::Display)] =
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*];
        $crate::i18n::Message {
            english: $crate::i18n::fill($text, values),
            shown: $crate::i18n::fill_shown($crate::i18n::tr($text), values),
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_draws_english_until_told_otherwise() {
        assert_eq!(tr("Undo"), "Undo");
        assert!(set_locale(Locale::French));
        assert!(!set_locale(Locale::French));
        assert_eq!(tr("Undo"), "Annuler");
        assert_eq!(std::thread::spawn(|| tr("Undo")).join().unwrap(), "Undo");
        // Unknown text stays as it is.
        assert_eq!(tr("Nothing like this"), "Nothing like this");
        assert_eq!(tr_text("device_busy"), "device_busy");
    }

    #[test]
    fn a_context_chooses_between_two_meanings() {
        set_locale(Locale::French);
        assert_eq!(
            tr_text(
                "The Cut speed of operation 2 of Layer 3 is under 1 mm/s, the slowest allowed for the laser"
            ),
            "La vitesse «\u{a0}Découper\u{a0}» de l'opération 2 de Calque 3 est inférieure à 1 mm/s, le minimum pour le laser"
        );
        assert_eq!(tr("Cut"), "Découper");
        assert_eq!(tr_in("edit", "Cut"), "Couper");
        assert_eq!(tr_in("edit", "Undo"), "Annuler");
        set_locale(Locale::English);
        assert_eq!(tr_in("edit", "Cut"), "Cut");
    }

    #[test]
    fn a_refusal_keeps_each_of_its_values() {
        set_locale(Locale::French);
        for (english, french) in [
            (
                "The resolution must be 72 to 1200 DPI",
                "La résolution va de 72 à 1200 DPI",
            ),
            (
                "Aligning needs at least 2 separate objects",
                "Aligner demande au moins 2 objets séparés",
            ),
            (
                "Black and white points: only close to the original on sheet \"Photos\", images #2, #5. Look at Preview",
                "Points noir et blanc\u{a0}: seulement proche de l'original sur la feuille «\u{a0}Photos\u{a0}», images #2, #5. Regardez l'aperçu",
            ),
            (
                "Shape #4 is not an image",
                "La forme n°\u{a0}4 n'est pas une image",
            ),
            (
                "{csv:Name} needs CSV data; import a CSV",
                "{csv:Name} demande des données CSV\u{a0}; importez un fichier CSV",
            ),
        ] {
            assert_eq!(tr_text(english), french);
        }
    }

    #[test]
    fn a_field_keeps_its_unit_and_a_button_says_which_undo() {
        set_locale(Locale::French);
        assert_eq!(tr_text("X spacing (mm)"), "Espacement X (mm)");
        assert_eq!(tr_text("Adds 3 copies"), "Ajoute 3 copies");
        assert_eq!(tr_in("size", "W"), "L");
        assert_eq!(tr_in("size", "X"), "X");
        // Beside a Cancel, which is "Annuler" too.
        assert_ne!(tr_in("marking", "Undo"), tr_in("marking", "Cancel"));
    }

    #[test]
    fn values_go_in_their_places_once() {
        assert_eq!(
            fill("{a} of {b}{a}", &[("a", &"{b}"), ("b", &2)]),
            "{b} of 2{b}"
        );
        assert_eq!(fill("{missing} {", &[]), "{missing} {");
        assert_eq!(t!("{name}: on", name = "Snap"), "Snap: on");
        set_locale(Locale::French);
        assert_eq!(t!("{name}: on", name = "Snap"), "Magnétisme\u{a0}: oui");
        let message = message!("{name}: on", name = "Snap");
        assert_eq!(message.english, "Snap: on");
        assert_eq!(message.shown, "Magnétisme\u{a0}: oui");
    }

    #[test]
    fn numbered_names_and_joined_parts_are_translated_word_by_word() {
        let all = ["Layer 2", "Rectangle #12", "3 Layer", "Undo · 5% · Layer 1"];
        assert_eq!(all.map(tr_text), all);
        set_locale(Locale::French);
        assert_eq!(
            all.map(tr_text),
            [
                "Calque 2",
                "Rectangle #12",
                "3 Calque",
                "Annuler · 5% · Calque 1"
            ]
        );
        assert_eq!(tr_name("Layer 2"), "Calque 2");
        assert_eq!(tr_name("Undo"), "Undo");
        // The engine's sentences, with the values it put in them.
        assert_eq!(
            tr_text("Diameter (mm) must be 20 to 300"),
            "Diamètre (mm) doit aller de 20 à 300"
        );
        assert_eq!(
            tr_text("Paste failed: disk full"),
            "Échec du collage\u{a0}: disk full"
        );
        assert_eq!(
            tr_text(
                "Object #3 would move the laser head 2 mm past the edge of the bed. \
                 Move it at least 2 mm back onto the bed."
            ),
            "L'objet n°\u{a0}3 ferait dépasser la tête de 2 mm du plateau. \
             Ramenez-le d'au moins 2 mm sur le plateau."
        );
        for name in ["Porte 2", "12", "#3", "", "Layer two", "Layers2"] {
            assert_eq!(tr_text(name), name);
            assert_eq!(tr_name(name), name);
        }
        assert_eq!(t!("{name}: on", name = "Layer 2"), "Calque 2\u{a0}: oui");
    }

    #[test]
    fn system_tags_choose_the_locale() {
        for tag in ["fr", "fr_FR.UTF-8", "fr-CA", "FR"] {
            assert_eq!(Locale::from_tag(tag), Locale::French, "{tag}");
        }
        for tag in ["en_US.UTF-8", "C", "POSIX", "", "fry", "de-DE"] {
            assert_eq!(Locale::from_tag(tag), Locale::English, "{tag}");
        }
    }
}
