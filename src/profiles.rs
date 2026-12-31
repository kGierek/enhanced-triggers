//! Profiles: complete copies of the settings file in a folder next to it. The name of a file is the name of its profile,
//! so that profiles can be renamed, copied and shared as files.
//!
//! Files are read, written and deleted only in that folder: a name that is not a plain file name has no path.

use std::io::Read;
use std::path::PathBuf;

use crate::settings;

/// The folder, next to the settings file.
pub(crate) const FOLDER: &str = "EnhancedTriggers profiles";
/// The profile with the settings that were in use before the new defaults of a version.
pub(crate) const PREVIOUS: &str = "My previous settings";
/// This and the name of a loaded profile: the one with the settings that were in use until then.
const BEFORE: &str = "Before ";
/// Number of profiles in the menu. The copies that the mod makes itself have as many places of their own, so that they do
/// not take one from the others.
pub(crate) const MOST: usize = 20;
/// Limits for a folder with other content: number of files that are read, and bytes that are read of each. A settings
/// file has about 12000 bytes.
const FILES: usize = 200;
const BYTES: u64 = 1 << 18;
/// Characters of a profile's name that are used in the name of the copy made before it is loaded: the name of a file is
/// limited to 255 units of UTF-16.
const LONG: usize = 100;

/// A profile, as the menu shows it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Profile {
    pub(crate) name: String,
    /// The current settings are the same.
    pub(crate) in_use: bool,
}

/// The result of loading a profile.
#[derive(PartialEq, Eq, Debug)]
pub(crate) enum Loaded {
    /// With the name of the profile that has the settings from before now; None: there was one already.
    Yes(Option<String>),
    /// The file is no longer there or cannot be read.
    Unreadable,
    /// The current settings could not be saved, so nothing was changed.
    NotKept,
}

fn folder() -> Option<PathBuf> {
    #[cfg(test)]
    return tests::MADE_UP.lock().unwrap_or_else(|e| e.into_inner()).clone();
    #[cfg(not(test))]
    settings::beside(FOLDER)
}

/// The file of a profile. None: the name is not one of a file in the folder.
fn path(name: &str) -> Option<PathBuf> {
    // A colon would stand for a drive, or for another stream of a file.
    let plain = !name.is_empty() && !name.contains("..") && !name.contains(|c: char| c.is_control() || "/\\:*?\"<>|".contains(c));
    folder().filter(|_| plain).map(|folder| folder.join(format!("{name}.ini")))
}

/// Whether the mod itself makes a profile with this name.
fn is_copy(name: &str) -> bool {
    name == PREVIOUS || name.starts_with(BEFORE)
}

/// For sorting: upper and lower case are the same, and numbers are in the order of their values.
fn sorted_by(name: &str) -> String {
    let mut key = String::new();
    let mut number = String::new();
    for c in name.to_lowercase().chars().chain(['\0']) {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if !number.is_empty() {
            key.push_str(&format!("{number:0>20}"));
            number.clear();
        }
        key.push(c);
    }
    key
}

/// The names of all ini files in the folder.
fn names() -> Vec<String> {
    let files = folder().and_then(|folder| std::fs::read_dir(folder).ok()).into_iter().flatten().flatten();
    let name = |file: PathBuf| {
        let ini = file.extension()?.eq_ignore_ascii_case("ini");
        file.file_stem().filter(|_| ini)?.to_str().map(str::to_owned)
    };
    let mut names: Vec<String> = files.filter_map(|file| name(file.file_name().into())).collect();
    names.sort_by_cached_key(|name| (sorted_by(name), name.clone()));
    names
}

/// The text of a profile. None: the file cannot be read, or it is no settings file of this mod.
fn read(name: &str) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path(name)?).ok()?.take(BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    settings::is_ini(&text).then_some(text)
}

/// The profiles by name, without files that cannot be read.
pub(crate) fn list() -> Vec<Profile> {
    let now = settings::text();
    let mut places = [MOST; 2];
    let mut all = Vec::new();
    for name in names().into_iter().take(FILES) {
        let places = &mut places[usize::from(is_copy(&name))];
        if *places == 0 {
            continue;
        }
        if let Some(text) = read(&name) {
            *places -= 1;
            all.push(Profile { name, in_use: settings::same(&now, &text) });
        }
    }
    all
}

/// The name of the next profile to be saved: the first number that no file has. None: `listed` has [`MOST`] already.
pub(crate) fn next(listed: &[Profile]) -> Option<String> {
    if listed.iter().filter(|p| !is_copy(&p.name)).count() >= MOST {
        return None;
    }
    let free = |name: &String| path(name).is_none_or(|path| path.symlink_metadata().is_err());
    (1..1000).map(|n| format!("Profile {n}")).find(free)
}

/// Saves the current settings as the profile `name`, in place of one with this name. Returns whether they are saved.
pub(crate) fn save(name: &str) -> bool {
    let Some(path) = path(name) else { return false };
    let folder = path.parent().map_or(Ok(()), std::fs::create_dir_all);
    match folder.and_then(|()| settings::write(&path)) {
        Ok(()) => {
            tracing::info!("profiles: the settings are saved as \"{name}\"");
            true
        }
        Err(e) => {
            tracing::warn!("profiles: \"{name}\" not saved: {e}");
            false
        }
    }
}

/// Applies a profile. The settings used until then are saved first, unless a profile has them already: loading two
/// profiles in turn does not replace what was in use before the first one.
pub(crate) fn load(name: &str) -> Loaded {
    let Some(text) = read(name) else {
        tracing::warn!("profiles: \"{name}\" cannot be read");
        return Loaded::Unreadable;
    };
    let kept = if list().iter().any(|p| p.in_use) { None } else { Some(format!("{BEFORE}{}", name.chars().take(LONG).collect::<String>())) };
    if kept.as_ref().is_some_and(|kept| !save(kept)) {
        return Loaded::NotKept;
    }
    settings::take(&text);
    tracing::info!("profiles: \"{name}\" loaded");
    Loaded::Yes(kept)
}

/// Deletes the file of a profile. Returns whether it is gone.
pub(crate) fn delete(name: &str) -> bool {
    let Some(path) = path(name) else { return false };
    match std::fs::remove_file(path) {
        Ok(()) => {
            tracing::info!("profiles: \"{name}\" deleted");
            true
        }
        Err(e) => {
            tracing::warn!("profiles: \"{name}\" not deleted: {e}");
            e.kind() == std::io::ErrorKind::NotFound
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::settings::{self as s, CHOICES, Mark};
    use crate::{inputs, presets};

    /// The folder of the profiles in a test; None: the folder of the settings file is not known.
    pub(super) static MADE_UP: Mutex<Option<PathBuf>> = Mutex::new(None);

    /// A temporary folder in which that of the profiles does not exist yet. It is deleted with this value.
    pub(crate) struct Place(PathBuf);

    pub(crate) fn place(name: &str) -> Place {
        let at = std::env::temp_dir().join(format!("et-profiles-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        *MADE_UP.lock().unwrap() = Some(at.join(FOLDER));
        Place(at)
    }

    impl Place {
        pub(crate) fn folder(&self) -> PathBuf {
            self.0.join(FOLDER)
        }

        /// Writes a file into the folder of the profiles.
        pub(crate) fn put(&self, file: &str, text: impl AsRef<[u8]>) {
            std::fs::create_dir_all(self.folder()).unwrap();
            std::fs::write(self.folder().join(file), text).unwrap();
        }

        /// Whether the file system can store this name: Wine cannot store all of them without a UTF-8 locale.
        fn can_store(&self, name: &str) -> bool {
            let file = self.0.join(name);
            std::fs::write(&file, "").and_then(|()| std::fs::remove_file(&file)).is_ok()
        }

        /// The files in the folder, by name.
        pub(crate) fn files(&self) -> Vec<String> {
            let mut all: Vec<String> = std::fs::read_dir(self.folder()).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
            all.sort();
            all
        }

        fn text(&self, name: &str) -> String {
            std::fs::read_to_string(self.folder().join(format!("{name}.ini"))).unwrap()
        }

        /// The folder can no longer be written to: a file has its place.
        pub(crate) fn block(&self) {
            let _ = std::fs::remove_dir_all(self.folder());
            std::fs::write(self.folder(), "").unwrap();
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            *MADE_UP.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn listed() -> Vec<String> {
        list().into_iter().map(|p| p.name).collect()
    }

    /// Every option except the menu's language and position and the rows of the own colours, these colours, the menu's inputs, and
    /// the kept values of presets.
    fn all() -> (Vec<u8>, [String; 2], Vec<String>, String) {
        let apart = |i: usize| matches!(i, s::LANGUAGE | s::PLACE | s::OWN_COLOUR..=s::OWN_BRIGHTNESS);
        let values = (0..CHOICES.len()).map(|i| if apart(i) { 0 } else { s::value(i) }).collect();
        let names = crate::swipe::Dir::ALL.map(s::swipe_name).into_iter().chain(s::own_colours());
        (values, [inputs::key().0, inputs::pad().0], names.collect(), presets::lines())
    }

    /// Sets every option to its default or a number of choices further. Options that exclude each other: only one is on.
    fn choose(by: usize) {
        s::reset();
        crate::swipe::forget_own();
        s::read_for_tests("menu_key = K\r\nmenu_pad = L3 + R3\r\nswipe_up = key F8\r\nswipe_down = L2 + Square\r\nswipe_left = key B\r\nswipe_right = L2 + R3\r\n");
        for (i, c) in CHOICES.iter().enumerate() {
            s::set(i, ((usize::from(c.default) + by) % c.choices.len()) as u8);
        }
        [s::PEDAL_LIGHT, s::EACH_PROFILE].into_iter().for_each(|i| s::set(i, 0));
        // One of the own colours has other values now; the others get them too.
        for (n, hue) in [(1, 7), (2, 31), (3, 50)] {
            s::set(s::OWN_COLOUR, (n + by as u8) % 4);
            s::set(s::OWN_HUE, (hue + by as u8) % 72);
        }
    }

    /// Each option with each of its choices, loaded while all of them have another one.
    #[test]
    fn a_profile_has_every_setting() {
        let _place = place("all");
        let most = CHOICES.iter().map(|c| c.choices.len()).max().unwrap();
        for by in 0..most {
            choose(by);
            // The second half with own values of a preset that are kept while an entry of its row is selected.
            if by > most / 2 {
                presets::GROUPS[presets::PRESET].step(1);
                assert!(presets::lines().contains("preset_own = "), "{by}");
            }
            let was = all();
            assert!(save("It") && list() == [Profile { name: "It".into(), in_use: true }], "{by}");
            choose(by + 1);
            inputs::set_key("F9");
            assert!(all() != was && !list()[0].in_use, "{by}");
            assert_eq!(load("It"), Loaded::Yes(Some("Before It".into())));
            let now = all();
            let differ: Vec<_> = (0..CHOICES.len()).filter(|&i| now.0[i] != was.0[i]).map(|i| (CHOICES[i].key, was.0[i], now.0[i])).collect();
            assert!(differ.is_empty() && now == was, "{by}: {differ:?} {:?} {:?}", (&was.1, &was.2, &was.3), (&now.1, &now.2, &now.3));
            assert_eq!(list().iter().map(|p| p.in_use).collect::<Vec<_>>(), [false, true], "{by}");
            assert!(delete("It") && delete("Before It") && listed().is_empty());
        }
        crate::swipe::forget_own();
        s::reset();
    }

    /// Options that are not in the file get their defaults. The menu's language and position, the marks and the question
    /// about new defaults do not depend on a profile.
    #[test]
    fn a_profile_need_not_be_complete() {
        let place = place("part");
        s::as_if_loaded(Some("version = 0.3.0\r\n"));
        let marks = || (0..CHOICES.len()).map(s::mark).collect::<Vec<_>>();
        let marked = marks();
        assert!(marked.contains(&Some(Mark::New)) && s::asks());
        choose(1);
        s::as_if_loaded(Some("version = 0.3.0\r\n"));
        [(s::LANGUAGE, 3), (s::PLACE, 2)].into_iter().for_each(|(i, v)| s::set(i, v));
        let lines = "version = 1.0.0\r\nunseen = throttle\r\nnew_defaults = answered 1.0.0\r\nmenu_language = pl\r\nmenu_place = top left\r\nbrake = firm\r\nno_such_option = on\r\ngrip = nonsense\r\n";
        place.put("Brakes.ini", lines);
        assert!(!list()[0].in_use);
        assert_eq!(load("Brakes"), Loaded::Yes(Some("Before Brakes".into())));
        for i in 0..CHOICES.len() {
            let is = match i { s::LANGUAGE => 3, s::PLACE => 2, s::BRAKE => 4, _ => CHOICES[i].default };
            assert_eq!(s::value(i), is, "{}", CHOICES[i].key);
        }
        assert_eq!((inputs::key().0.as_str(), inputs::pad().0.as_str()), inputs::defaults());
        assert!(marks() == marked && s::asks() && list()[1].in_use);
        // Without its key and its buttons the menu could not be opened any more: those in use stay.
        inputs::set_key("F9");
        place.put("Closed.ini", "brake = light\r\nmenu_key = off\r\nmenu_pad = off\r\n");
        assert_eq!(load("Closed"), Loaded::Yes(Some("Before Closed".into())));
        assert_eq!((s::value(s::BRAKE), inputs::key().0.as_str(), inputs::pad().0.as_str()), (2, "F9", inputs::defaults().1));
        place.put("Key.ini", "brake = light\r\nmenu_key = F7\r\nmenu_pad = off\r\n");
        assert_eq!((load("Key"), listed().len()), (Loaded::Yes(Some("Before Key".into())), 6));
        assert_eq!((inputs::key().0.as_str(), inputs::pad().0.as_str()), ("F7", "off"));
        // The kept values of a preset are those of the profile.
        choose(2);
        presets::GROUPS[presets::PRESET].step(1);
        assert!(!presets::lines().is_empty());
        load("Brakes");
        assert_eq!(presets::lines(), "");
        s::as_if_loaded(None);
        crate::swipe::forget_own();
        s::reset();
    }

    #[test]
    fn a_file_that_is_no_profile_is_left_out() {
        let place = place("broken");
        s::reset();
        let whole = s::text();
        for (file, text) in [
            ("empty.ini", ""),
            ("desktop.ini", "[.ShellClassInfo]\r\nIconResource=C:\\x.ico,0\r\n"),
            ("values.ini", "brake = nonsense\r\nhaptics = \r\n= on\r\n===\r\n"),
            ("comment.ini", "; brake = firm\r\n# brake = firm\r\n"),
            ("notes.txt", whole.as_str()),
            ("It.ini.tmp", whole.as_str()),
            ("no extension", whole.as_str()),
        ] {
            place.put(file, text);
        }
        place.put("noise.ini", (0..5000u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8).collect::<Vec<u8>>());
        place.put("wide.ini", whole.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
        std::fs::create_dir(place.folder().join("folder.ini")).unwrap();
        assert_eq!(listed(), Vec::<String>::new());
        // A part of a file, and lines among other bytes, are read as far as they are valid.
        let half = &whole[..whole.len() / 2];
        place.put("half.ini", half);
        place.put("lines.ini", [b"\xFF\xFE\x00\r\nbrake=firm\r\n\xC3\x28 = \x80\r\n".as_slice(), &[0; 100]].concat());
        assert_eq!(listed(), ["half", "lines"]);
        s::set(s::GAS, 0);
        let now = s::text();
        for name in ["empty", "desktop", "values", "noise", "wide", "folder", "notes", "none"] {
            assert_eq!((load(name), s::text() == now), (Loaded::Unreadable, true), "{name}");
        }
        assert_eq!(load("lines"), Loaded::Yes(Some("Before lines".into())));
        assert_eq!((s::value(s::BRAKE), s::value(s::GAS)), (4, CHOICES[s::GAS].default));
        load("half");
        assert_eq!(s::text(), whole);
        s::reset();
    }

    #[test]
    fn the_folder_is_made_when_a_profile_is_saved() {
        let place = place("none");
        s::reset();
        let first = Some("Profile 1".to_owned());
        assert_eq!((list(), next(&[]), load("It"), place.folder().exists()), (vec![], first.clone(), Loaded::Unreadable, false));
        assert!(delete("It") && !place.folder().exists());
        assert!(save("It"));
        assert_eq!((place.files(), place.text("It")), (vec!["It.ini".to_owned()], s::text()));
        // The folder of the settings file is not known.
        *MADE_UP.lock().unwrap() = None;
        assert_eq!((list(), next(&[]), load("It"), save("It"), delete("It")), (vec![], first, Loaded::Unreadable, false, false));
    }

    /// Where a file cannot be written, nothing is changed, and no part of it is left.
    #[test]
    fn a_folder_that_cannot_be_written_to() {
        let place = place("blocked");
        s::reset();
        assert!(save("It"));
        s::set(s::BRAKE, 1);
        let now = s::text();
        // The copy that is made before loading fails: its temporary file, then the file itself, each with a folder in its
        // place that is not empty.
        for blocked in ["Before It.ini.tmp", "Before It.ini"] {
            std::fs::create_dir_all(place.folder().join(blocked).join("folder")).unwrap();
            assert_eq!((load("It"), s::text() == now), (Loaded::NotKept, true), "{blocked}");
            assert_eq!(place.files(), [blocked, "It.ini"]);
            std::fs::remove_dir_all(place.folder().join(blocked)).unwrap();
        }
        assert_eq!(load("It"), Loaded::Yes(Some("Before It".into())));
        place.block();
        assert_eq!((save(PREVIOUS), list(), next(&[])), (false, vec![], Some("Profile 1".into())));
        s::reset();
    }

    /// A name is one of a file in the folder, or it has no file at all.
    #[test]
    fn a_name_never_leads_out_of_the_folder() {
        let place = place("names");
        s::reset();
        let outside = place.0.join("out.ini");
        std::fs::write(&outside, s::text()).unwrap();
        for bad in ["", "..", "../out", "..\\out", "a..b", "a/b", "/out", "a\\b", "C:out", "It:stream", "a\0b", "a\nb", "a*", "a?", "<a>", "a|b", "\""] {
            assert_eq!((path(bad), save(bad), load(bad), delete(bad)), (None, false, Loaded::Unreadable, false), "{bad:?}");
        }
        assert!(!place.folder().exists() && std::fs::read_dir(&place.0).unwrap().count() == 1);
        let odd = ["Za\u{17C}\u{F3}\u{142}\u{107}", "\u{30EC}\u{30FC}\u{30B9} 2", "\u{1F3CE} fast", "\u{0645}\u{0644}\u{0641}"];
        let mut names = vec!["' or 1", " spaced ", "-rf", ".dot", "100% = 1; #a, {b}", "v1.2.ini"];
        names.extend(odd.into_iter().filter(|name| place.can_store(name)));
        for name in &names {
            assert!(save(name), "{name}");
        }
        let mut all = listed();
        all.sort();
        names.sort();
        assert_eq!(all, names);
        for name in names {
            assert_eq!(load(name), Loaded::Yes(None), "{name}");
            assert!(delete(name) && !listed().contains(&name.to_owned()), "{name}");
        }
        assert!(place.files().is_empty() && outside.exists());
    }

    #[test]
    fn the_list_is_sorted_and_limited() {
        let place = place("many");
        s::reset();
        let whole = s::text();
        for n in (1..=25).rev() {
            place.put(&format!("Profile {n}.ini"), &whole);
        }
        let first: Vec<String> = (1..=20).map(|n| format!("Profile {n}")).collect();
        assert_eq!((listed(), next(&list())), (first.clone(), None));
        // The copies that the mod makes itself take no place from the others.
        for copy in ["Before Profile 3.ini", "Before Profile 20.ini", "My previous settings.ini"] {
            place.put(copy, &whole);
        }
        let copies = ["Before Profile 3", "Before Profile 20", PREVIOUS].map(str::to_owned);
        assert_eq!((listed(), next(&list())), ([&copies[..], &first].concat(), None));
        for n in 1..=99 {
            place.put(&format!("Before {n}.ini"), &whole);
        }
        assert_eq!(listed().len(), 40);
        // The next one gets the first free number: that of a file that is not listed is not free.
        let _ = std::fs::remove_dir_all(place.folder());
        for name in ["profile a", "Zebra", "alpha", "Profile 1", "Profile 4", "2 fast", "10 fast"] {
            place.put(&format!("{name}.ini"), &whole);
        }
        place.put("Profile 2.ini", "");
        assert_eq!(listed(), ["2 fast", "10 fast", "alpha", "Profile 1", "Profile 4", "profile a", "Zebra"]);
        assert!(sorted_by("A 9 b 10") < sorted_by("a 09 B 11") && sorted_by("\u{141}\u{F3}d\u{17A} 2") < sorted_by("\u{142}\u{D3}D\u{17A} 10"));
        assert_eq!(next(&list()).as_deref(), Some("Profile 3"));
        assert!(save("Profile 3"));
        assert_eq!((next(&list()).as_deref(), place.text("Profile 2").as_str()), (Some("Profile 5"), ""));
    }

    /// What was in use before a profile was loaded is kept, unless a profile has it: changing between two of them does
    /// not replace the copy.
    #[test]
    fn what_was_in_use_is_kept() {
        let place = place("kept");
        s::reset();
        for (name, brake) in [("A", 1), ("B", 2)] {
            s::set(s::BRAKE, brake);
            assert!(save(name));
        }
        s::set(s::BRAKE, 3);
        s::set(s::GAS, 0);
        let mine = s::text();
        assert_eq!(load("A"), Loaded::Yes(Some("Before A".into())));
        for name in ["B", "A", "A", "B"] {
            assert_eq!(load(name), Loaded::Yes(None));
        }
        assert_eq!((s::value(s::BRAKE), place.text("Before A") == mine), (2, true));
        assert_eq!(list().iter().filter(|p| p.in_use).map(|p| p.name.as_str()).collect::<Vec<_>>(), ["B"]);
        assert_eq!((load("Before A"), s::text() == mine), (Loaded::Yes(None), true));
        // Changed since: a copy again, in place of the last one with this name.
        s::set(s::GAS, 1);
        let changed = s::text();
        assert_eq!(load("A"), Loaded::Yes(Some("Before A".into())));
        assert_eq!((place.text("Before A") == changed, listed()), (true, ["A", "B", "Before A"].map(str::to_owned).to_vec()));
        // The name of the copy is not longer than that of a file may be.
        let long = "long ".repeat(47).trim_end().to_owned();
        assert!(save(&long));
        s::set(s::GAS, 2);
        assert_eq!(load(&long), Loaded::Yes(Some(format!("Before {}", &long[..LONG]))));
        assert_eq!((s::value(s::GAS), listed().len()), (CHOICES[s::GAS].default, 5));
        s::reset();
    }
}
