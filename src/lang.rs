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

/// Texts only in Polish so far. Empty before a release.
#[cfg(test)]
pub(crate) const LATER: &[&str] = &[
    "Left / right: browse the effects. Enter or X: put this one here. The bar shows the highest one that is active.",
    "Enter or X: put it here. The two change places.",
    "Weather",
    "Brightness",
    "How bright the light bar is, with an effect or without one. 0%: always dark.",
    "Storm: bar goes dark",
    "While there is lightning in the sky the default colour goes dark, so the flashes stand out. It is back 20 seconds after the last one.",
    "At full gas or full brake the light bar blinks in the colour set below. Light: it dims in between. Strong: it goes dark.",
    "Boats, planes, helicopters",
    "Boats: light bar",
    "Engine speed, speed: the Engine speed page's colours. Throttle: the further you pull, the brighter. Off: the default colour.",
    "Planes: light bar",
    "Engine speed, speed: the Engine speed page's colours. Throttle: the further you pull, the brighter. Beacon: a flash a second.",
    "Helicopters: light bar",
    "Speed: the Engine speed page's colours. Throttle: the further you pull, the brighter. Beacon: a flash a second.",
    "engine speed",
    "speed",
    "throttle",
    "beacon",
    "Throttle: R2 colour",
    "While R2 is pulled: ahead, or up in a helicopter.",
    "Throttle: L2 colour",
    "While L2 is pulled: back, or down in a helicopter.",
    "Beacon: colour",
    "The colour of its flash. On real aircraft it is red.",
    "Underwater",
    "Underwater: light bar",
    "Under water the bar shines in the colour below instead of the default colour.",
    "Underwater: colour",
    "The colour of the water.",
    "Also while swimming",
    "At the surface too.",
    "Also in a boat",
    "In boats, on jet skis and in whatever you paddle too.",
    "ABS: L2 pulse",
    "When you brake so hard that a wheel is about to lock, L2 pulses, as with ABS.",
    "Brake: L2 free travel",
    "How far L2 moves before the brake pushes back. 50%: the first half free.",
    "light, pulling away",
    "Light: the lightest there is. From half: the first half of R2 free. Pulling away: only until the car is moving fast.",
    "Gas",
    "Brake",
    "Engine, gears and more",
    "Engine and gears",
    "These do not work together. Off now: {}",
    "On again: {}",
    "Does nothing until this is on: {}",
    "Planes, helicopters, parachute",
    "Parachute: L2 and R2 resistance",
    "L2 pulls the left line down, R2 the right one: heavier the further you pull.",
    "Parachute opens: jolt",
    "A tug in both triggers as the canopy catches the air.",
    "Bicycle: R2 resistance",
    "light once it rolls",
    "Light once it rolls: heavier as you set off, lighter the faster you go.",
    "Plane: the engine at full throttle, until you go fast. Helicopter: the rotor, until just after you lift off.",
    "How heavy the weights and the kettlebell feel. Off: no resistance, only the buzzes and jolts below.",
    "The speed limiter's notch on the throttle grip. As cars: as set under Cars > Gas.",
    "Where the notch is on the grip. As cars: as set under Cars > Gas.",
    "Weapon wheel: L2 and R2 free",
    "Grows the further you press, like a real brake.",
    "A small click at the very end of R2 when you aim with no ammo left. While reloading R2 stays free. Off: no click.",
    "Car start: two clicks",
    "The spring of the throttle grip, jet skis too. From half: the first half of R2 free.",
    "Boat: L2 and R2 resistance",
    "Weights: L2 and R2 resistance",
    "Kettlebell: L2 and R2 resistance",
    "A notch like R2's while L2 drives backwards. As R2: as strong as the speed limiter's; none while that is off.",
    "R2 shakes while the wheels spin in place, the harder the further it is pulled. Motorcycles too.",
    "sometimes",
    "Below half its health the engine coughs on the gas, more often the worse it is. Motorcycles too.",
    "At full gas, when the speed rises no more; motorcycles too. Short: once, and again only after you let off the gas.",
    "A gear change while you brake: the same on L2.",
    "Refuelling: R2 buzz",
    "Refuelling: R2 resistance instead",
    "At start-up, asks GitHub once whether a newer version is out. If so, a short notice is shown in the game.",
    "Shift light: a blink near the redline, while there is a gear to shift up to. Colours: the three below, by the revs. Both: together.",
    "High revs: colour",
    "On: the effects below. Launcher's: this mod leaves the bar alone. Off: always dark, whatever is set below.",
    "Colours, language, size, position, keys, updates, reset.",
    "Not running: see EnhancedTriggers.log|next to EnhancedTriggers.asi.",
    "Does nothing until a row above is set to: {}",
    "Which effect the bar shows when several are active.",
    "While the engine is held at its redline, as on a steep hill; not in top gear. A burnout has its own buzz. In reverse: on L2.",
    "A short thump in both triggers when the car comes down from a jump.",
    "When a weight is too heavy, or your arms get tired.",
    "Inflatables: L2 and R2",
    "The flamingo and the towring. Resistance on both triggers, or a buzz in R2 as you paddle. Off: as the game has it.",
    "buzz",
    "strong buzz",
    "Kayak: L2 and R2 resistance",
    "Both triggers push back as you paddle. From half: the first half of the pull free. Off: as the game has it.",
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
