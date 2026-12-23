//! The menu's languages. The texts in the code are English and are the keys of
//! `lang/*.txt` (`English = translation`, a `|` where a new line starts); a text
//! that is not there stays English. The ini and the log are always English.

use std::collections::HashMap;
use std::sync::OnceLock;

/// What the ini calls each language (and "auto" first), as `menu_language`'s choices.
pub(crate) const CODES: &[&str] =
    &["auto", "en", "es", "pt-BR", "fr", "de", "it", "pl", "cs", "hu", "uk", "ru", "tr", "ar", "zh-CN", "ja", "ko", "hi"];
/// Their own names, for the menu.
const NAMES: [&str; 18] = [
    "auto", "English", "Español", "Português (Brasil)", "Français", "Deutsch", "Italiano", "Polski", "Čeština", "Magyar", "Українська",
    "Русский", "Türkçe", "العربية", "简体中文", "日本語", "한국어", "हिन्दी",
];
/// From "es" on.
const TEXTS: [&str; 16] = [
    include_str!("lang/es.txt"),
    include_str!("lang/pt-BR.txt"),
    include_str!("lang/fr.txt"),
    include_str!("lang/de.txt"),
    include_str!("lang/it.txt"),
    include_str!("lang/pl.txt"),
    include_str!("lang/cs.txt"),
    include_str!("lang/hu.txt"),
    include_str!("lang/uk.txt"),
    include_str!("lang/ru.txt"),
    include_str!("lang/tr.txt"),
    include_str!("lang/ar.txt"),
    include_str!("lang/zh-CN.txt"),
    include_str!("lang/ja.txt"),
    include_str!("lang/ko.txt"),
    include_str!("lang/hi.txt"),
];
const EN: usize = 1;

/// Windows' own language, as an index into [`CODES`].
fn of_windows() -> usize {
    #[cfg(test)]
    return EN;
    #[cfg(not(test))]
    {
        static FOUND: OnceLock<usize> = OnceLock::new();
        // SAFETY: a plain query.
        *FOUND.get_or_init(|| from_id(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() }))
    }
}

/// By the primary language of a Windows language id.
fn from_id(id: u16) -> usize {
    let code = match id & 0x3FF {
        0x0A => "es",
        0x16 => "pt-BR",
        0x0C => "fr",
        0x07 => "de",
        0x10 => "it",
        0x15 => "pl",
        0x05 => "cs",
        0x0E => "hu",
        0x22 => "uk",
        0x19 => "ru",
        0x1F => "tr",
        0x01 => "ar",
        0x04 => "zh-CN",
        0x11 => "ja",
        0x12 => "ko",
        0x39 => "hi",
        _ => "en",
    };
    CODES.iter().position(|&c| c == code).unwrap_or(EN)
}

/// The language now, as an index into [`CODES`], never "auto".
fn now() -> usize {
    match usize::from(crate::settings::value(crate::settings::LANGUAGE)) {
        0 => of_windows(),
        n => n.min(CODES.len() - 1),
    }
}

/// Written from right to left.
pub(crate) fn rtl() -> bool {
    CODES[now()] == "ar"
}

fn table(lang: usize) -> Option<&'static HashMap<&'static str, &'static str>> {
    static TABLES: [OnceLock<HashMap<&'static str, &'static str>>; TEXTS.len()] = [const { OnceLock::new() }; TEXTS.len()];
    let i = lang.checked_sub(EN + 1)?;
    Some(TABLES.get(i)?.get_or_init(|| TEXTS[i].lines().filter_map(|l| l.split_once(" = ")).collect()))
}

#[cfg(test)]
pub(crate) static MISSING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// `text` in the menu's language.
pub(crate) fn tr(text: &str) -> &str {
    #[cfg(test)]
    if table(now()).is_some_and(|t| !t.contains_key(text)) {
        MISSING.lock().unwrap().push(text.to_owned());
    }
    table(now()).and_then(|t| t.get(text).copied()).unwrap_or(text)
}

/// [`tr`] of a strength, "strength: " before it.
pub(crate) fn strength(text: &str) -> String {
    tr(text).trim_start_matches("strength: ").to_owned()
}

/// [`tr`] of a text with `{}` in it, filled in order.
pub(crate) fn fill(text: &str, with: &[&str]) -> String {
    let mut out = String::new();
    let mut with = with.iter();
    for (i, part) in tr(text).split("{}").enumerate() {
        if i > 0 {
            out.push_str(with.next().copied().unwrap_or_default());
        }
        out.push_str(part);
    }
    out
}

/// [`tr`] in capitals, for a heading.
pub(crate) fn heading(text: &str) -> String {
    let text = tr(text);
    if CODES[now()] == "tr" { text.replace('i', "İ").to_uppercase() } else { text.to_uppercase() }
}

/// The name of choice `v` of the language itself.
pub(crate) fn name(v: u8) -> String {
    match usize::from(v) {
        0 => format!("{} ({})", tr("auto"), NAMES[of_windows()]),
        n => NAMES[n.min(NAMES.len() - 1)].to_owned(),
    }
}

/// About how wide `text` is, in its own height; rather more than less.
pub(crate) fn width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{D7FF}' | '\u{F900}'..='\u{FFEF}' => 1.0,
            'i' | 'j' | 'l' | 'ı' | 'І' | 'і' | 'ї' | 'I' | 'İ' | ' ' | '.' | ',' | ':' | ';' | '|' | '!' | '\'' | '(' | ')' | '-' | '/' | 'f' | 't' | 'r' => 0.325,
            'm' | 'w' | 'M' | 'W' | '%' | 'ш' | 'щ' | 'ж' | 'ю' | 'ы' | 'Ш' | 'Щ' | 'Ж' | 'Ю' | 'М' | 'м' | 'ф' => 0.87,
            c if c.is_uppercase() => 0.71,
            _ => 0.59,
        })
        .sum()
}

/// `text` in at most two lines, the first no wider than `most` (as [`width`]).
pub(crate) fn wrap(text: &str, most: f32) -> [String; 2] {
    if let Some((a, b)) = text.split_once('|') {
        return [a.to_owned(), b.to_owned()];
    }
    if width(text) <= most {
        return [text.to_owned(), String::new()];
    }
    // The last place to break at that still fits: a space, or after any
    // character where words have none.
    let wide = |c: char| c >= '\u{2E80}';
    let mut at = None;
    let mut last = None;
    for (i, c) in text.char_indices() {
        if width(&text[..i]) > most {
            break;
        }
        let no_start = "。、，；,.:)?!".contains(c);
        if c == ' ' || (i > 0 && !no_start && wide(c) && last.is_some_and(wide)) {
            at = Some(i);
        }
        last = Some(c);
    }
    match at {
        Some(i) => [text[..i].to_owned(), text[i..].trim_start().to_owned()],
        None => [text.to_owned(), String::new()],
    }
}

/// Texts translated only into Polish so far; other languages follow later. Must be empty before a release.
#[cfg(test)]
pub(crate) const LATER: &[&str] = &[
    "Police chase",
    "Low health",
    "Flashlight",
    "Priority",
    "Low health: light bar pulses",
    "The bar pulses slowly while your health is under this share of its full amount. On its own it heals to about 50%.",
    "Low health: colour",
    "The colour it pulses in.",
    "Police chase: light bar",
    "Two colours in turn, like their lights: a few quick ones as it begins, then slower, and slower still while they have lost you.",
    "First colour",
    "Second colour",
    "The two colours in turn while the police are after you.",
    "Flashlight: light bar",
    "The bar shines steadily while your flashlight is on.",
    "Flashlight: colour",
    "The colour while your flashlight is on.",
    "1st place",
    "2nd place",
    "3rd place",
    "4th place",
    "What the bar shows when several effects have something to show: the first of them here. Choosing one swaps it with the one that was in this place.",
    "low health",
    "police chase",
    "flashlight",
    "driving",
    "under 20%",
    "under 30%",
    "under 40%",
    "Default colour",
    "Wanted stars: small lights",
    "The five small white lights under the touchpad show the stars; with six, the middle one blinks. All blink while the police have lost you.",
    "lime",
    "mint",
    "sky blue",
    "magenta",
    "On: the effects below. Launcher's: this mod leaves the bar alone. Off: always dark. The last two whatever is chosen below.",
    "What the bar shows while no effect does. Launcher's: the one your launcher shows.",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_text() {
        assert_eq!((CODES.len(), NAMES.len(), TEXTS.len()), (18, 18, 16));
        let keys: Vec<&str> = TEXTS[0].lines().map(|l| l.split_once(" = ").unwrap().0).collect();
        for (i, text) in TEXTS.iter().enumerate() {
            let code = CODES[i + 2];
            let lines: Vec<_> = text.lines().map(|l| l.split_once(" = ").unwrap()).collect();
            assert_eq!(lines.iter().map(|l| l.0).filter(|k| !LATER.contains(k)).collect::<Vec<_>>(), keys, "{code}");
            assert_eq!(table(i + 2).unwrap().len(), keys.len() + if code == "pl" { LATER.len() } else { 0 }, "{code}");
            for (en, to) in lines {
                assert!(!to.trim().is_empty() && to.trim() == to, "{code}: {en}");
                for mark in ["{}", "|"] {
                    assert_eq!(en.matches(mark).count(), to.matches(mark).count(), "{code}: {en}");
                }
            }
        }
        assert!(table(0).is_none() && table(1).is_none());
    }

    #[test]
    fn windows_languages_are_known() {
        for (id, code) in [(0x040C, "fr"), (0x0C0A, "es"), (0x0416, "pt-BR"), (0x0407, "de"), (0x0410, "it"), (0x0415, "pl"), (0x0409, "en"), (0x0419, "ru"), (0x0422, "uk"), (0x0401, "ar"), (0x0804, "zh-CN"), (0x0411, "ja"), (0x0412, "ko"), (0x0439, "hi"), (0x041D, "en")] {
            assert_eq!(CODES[from_id(id)], code);
        }
    }

    #[test]
    fn long_texts_wrap() {
        assert_eq!(wrap("short", 10.0), ["short", ""]);
        assert_eq!(wrap("one|two", 1.0), ["one", "two"]);
        let [a, b] = wrap("a text that is rather long for it", 12.0);
        assert!(width(&a) <= 12.0 && format!("{a} {b}") == "a text that is rather long for it");
        let [a, b] = wrap("天気を選んですぐに確認できます。", 8.0);
        assert_eq!((a.chars().count(), format!("{a}{b}")), (8, "天気を選んですぐに確認できます。".to_owned()));
    }
}
