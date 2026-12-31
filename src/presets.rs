//! Rows of the menu that set a group of options at once: the presets, which select the effects of the whole mod, and one
//! level for all special trigger effects.
//!
//! - The selected entry is not stored. It is the one whose values all options of the group have, so that the row and the
//!   options cannot contradict each other.
//! - Values that match no entry are the user's own. When an entry is selected instead, they are kept, are offered as the
//!   last entry of the row, and are saved in one line of the ini. Other own values replace them when the row is changed.
//! - An option added by a later version is missing in a saved ini. If the other options have the values of an entry, it
//!   gets its value in that entry as well, otherwise its default.
//!
//! The overall strength is a separate option (`OVERALL` in settings.rs), which applies on top of all others. Colours,
//! positions, orders and the options for the resistance of the triggers are not changed by a preset.
//!
//! A new option on the pages of the haptics needs a line in [`PRESETS`], and so does a new effect of the triggers that is on by
//! default and comes on top of the resistance. The effects of the light bar are selected by one option, which has its sets in settings.rs (`LIGHT_SHOWS`).

use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::settings::{self as s, CHOICES};

/// Choices in [`PRESETS`]. `SAME`: the default of the option, as in "balanced".
const OFF: &str = "off";
const LIGHT: &str = "light";
const FULL: &str = "100%";
const SAME: &str = "";

/// The choice of each option in the presets "minimal", "immersive", "action" and "driver". The first preset, "balanced",
/// consists of the defaults. Options that have no effect while another one is off keep their default, so that they are
/// set sensibly if that one is switched on again.
const PRESETS: &[(usize, [&str; 4])] = &[
    // On foot.
    (s::HAPTICS_FOOTSTEPS, [OFF, FULL, OFF, OFF]),
    (s::HAPTICS_JOG, [OFF, FULL, OFF, OFF]),
    (s::HAPTICS_SPRINT, [OFF, FULL, OFF, OFF]),
    (s::HAPTICS_STAIRS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_FOOTING, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_CRUNCH, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_GRASS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_JUMPS, [OFF, SAME, FULL, OFF]),
    (s::HAPTICS_STEPS, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_FALLS, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_PASSING, [OFF, SAME, OFF, SAME]),
    // Hands and activities.
    (s::HAPTICS_HANDS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_THINGS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_ANIMALS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_GYM, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_FISHING, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_LIGHTER, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_BINOCULARS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_DETECTOR, [OFF, SAME, FULL, OFF]),
    // Weapons and fights.
    (s::HAPTICS_SHOTS, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_RECOIL, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_PUNCH, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_STYLE, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_HANDLING, [OFF, SAME, FULL, OFF]),
    (s::HAPTICS_TORCH, [OFF, SAME, FULL, OFF]),
    (s::HAPTICS_EXPLOSIONS, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_FLASHBANG, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_FIGHTS, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_FISTS, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_HURT, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_THROWS, [OFF, SAME, FULL, OFF]),
    (s::HAPTICS_HEART, [OFF, SAME, FULL, OFF]),
    (s::HAPTICS_FOCUS, [OFF, "whenever it is on", "whenever it is on", OFF]),
    // Vehicles.
    (s::HAPTICS_GROUND, [OFF, SAME, OFF, SAME]),
    (s::HAPTICS_SLIDES, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_ABS, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_COUGH, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_ENGINE_UNTIL, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_ENGINE_CLOSE, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_DRIFT, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_LONG, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_ROAD, [OFF, SAME, OFF, SAME]),
    (s::HAPTICS_HABIT, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_BALANCE, ["strong", SAME, SAME, SAME]),
    (s::HAPTICS_TYRES, [FULL, SAME, FULL, SAME]),
    (s::HAPTICS_CRASHES, [FULL, SAME, FULL, SAME]),
    (s::HAPTICS_SCRAPING, [OFF, SAME, OFF, SAME]),
    (s::HAPTICS_ENGINES, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_START, [OFF, SAME, OFF, SAME]),
    (s::HAPTICS_ROAR, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_EXHAUST, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_NITRO, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_BICYCLE, [OFF, SAME, OFF, SAME]),
    (s::HAPTICS_DOORS, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_SEAT, [OFF, FULL, OFF, SAME]),
    (s::HAPTICS_HANDBRAKE, [OFF, SAME, OFF, SAME]),
    (s::HANDBRAKE_WHEN, [SAME, SAME, SAME, SAME]),
    (s::EXPLOSIONS_FROM, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_FUEL, [OFF, SAME, OFF, SAME]),
    // Weather, water and air. The three below "Rain" apply to rain and snow only.
    (s::HAPTICS_RAIN, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_CLOSED, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_OPEN, [SAME, SAME, SAME, SAME]),
    (s::HAPTICS_WHILE, [SAME, "walking too", SAME, SAME]),
    (s::HAPTICS_SNOW, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_WEATHER, [SAME, FULL, SAME, SAME]),
    (s::HAPTICS_WATER, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_HULL, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_SWELL, [OFF, SAME, FULL, SAME]),
    (s::HAPTICS_PARACHUTE, [FULL, SAME, FULL, FULL]),
    // The feel that these effects belong to.
    (s::HAPTICS_FEEL, [SAME, SAME, SAME, SAME]),
    // Phone and the rest.
    (s::HAPTICS_PHONE, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_CALLS, [FULL, SAME, FULL, FULL]),
    (s::HAPTICS_MENUS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_SCENES, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_CLUBS, [OFF, SAME, OFF, OFF]),
    (s::HAPTICS_RUMBLE, [SAME, SAME, SAME, SAME]),
    // Triggers: the special effects of the weapons.
    (s::PISTOL_STORY, [OFF, SAME, SAME, LIGHT]),
    (s::AUTO_STORY, [OFF, SAME, SAME, LIGHT]),
    (s::SHOTGUN_STORY, [OFF, SAME, SAME, LIGHT]),
    (s::SNIPER_STORY, [OFF, SAME, SAME, LIGHT]),
    (s::SCOPE_HEART, [OFF, SAME, SAME, LIGHT]),
    (s::LAUNCHER_STORY, [OFF, SAME, SAME, LIGHT]),
    (s::HIT_TICKS, [OFF, SAME, SAME, LIGHT]),
    (s::MAGAZINE_END, [OFF, SAME, SAME, LIGHT]),
    (s::SOFT_SHOTS, [OFF, SAME, SAME, SAME]),
    (s::WEAK_HANDS, [OFF, SAME, SAME, LIGHT]),
    (s::ADRENALINE_TRIGGERS, [OFF, SAME, SAME, SAME]),
    // Those of the vehicles.
    (s::EDGE, [OFF, SAME, LIGHT, SAME]),
    (s::AIR_BRAKES, [OFF, SAME, LIGHT, SAME]),
    (s::KERBS, [OFF, SAME, LIGHT, SAME]),
    (s::FLAT_TYRE, [OFF, SAME, LIGHT, SAME]),
    (s::BIKE_LIFTS, [OFF, SAME, LIGHT, SAME]),
    (s::BIKE_IDLE, [OFF, SAME, LIGHT, SAME]),
    (s::BOAT_WAVES, [OFF, SAME, LIGHT, SAME]),
    (s::BOAT_HUMP, [OFF, SAME, LIGHT, SAME]),
    (s::BOAT_GEAR, [OFF, SAME, LIGHT, SAME]),
    (s::BOAT_AGROUND, [OFF, SAME, LIGHT, SAME]),
    (s::HELI_ROTOR, [OFF, SAME, LIGHT, SAME]),
    (s::HELI_SKIDS, [OFF, SAME, LIGHT, SAME]),
    (s::HELI_SHUDDER, [OFF, SAME, LIGHT, SAME]),
    (s::HELI_LOST, [OFF, SAME, LIGHT, SAME]),
    (s::PLANE_STALL, [OFF, SAME, LIGHT, SAME]),
    (s::PLANE_WHEELS, [OFF, SAME, LIGHT, SAME]),
    (s::PLANE_LOAD, [OFF, SAME, LIGHT, SAME]),
    (s::PLANE_SPOOL, [OFF, SAME, LIGHT, SAME]),
    // Further effects that come on top of the resistance.
    (s::START_CAR, [OFF, SAME, SAME, SAME]),
    (s::START_BIKE, [OFF, SAME, SAME, SAME]),
    (s::GEAR_SHIFT, [OFF, SAME, SAME, SAME]),
    (s::BIKE_GEAR_SHIFT, [OFF, SAME, SAME, SAME]),
    (s::LANDING, [OFF, SAME, SAME, SAME]),
    (s::BRAKE_FADE, [OFF, SAME, LIGHT, SAME]),
    (s::REFUEL, [OFF, SAME, LIGHT, SAME]),
    (s::PLANE_ENGINE, [OFF, SAME, SAME, SAME]),
    (s::BICYCLE_STROKES, [OFF, SAME, LIGHT, SAME]),
    (s::KAYAK_STROKES, [OFF, SAME, LIGHT, SAME]),
    (s::RUBBER, [OFF, SAME, LIGHT, SAME]),
    (s::HANDS, [OFF, SAME, OFF, OFF]),
    (s::GRENADE, [OFF, SAME, SAME, SAME]),
    (s::BARREL, [SAME, SAME, SAME, SAME]),
    (s::AIM_JERK, [OFF, SAME, SAME, LIGHT]),
    (s::AIM_FOCUS, [SAME, SAME, SAME, SAME]),
    (s::AIM_FOCUS_AT, [SAME, SAME, SAME, SAME]),
    (s::AIM_FOCUS_WALL, [SAME, SAME, SAME, SAME]),
    (s::EMPTY, [OFF, SAME, SAME, SAME]),
    (s::ABS, [OFF, SAME, SAME, SAME]),
    (s::BIKE_ABS, [OFF, SAME, SAME, SAME]),
    (s::AIR_START, [OFF, SAME, SAME, SAME]),
    (s::CHUTE_JOLT, [OFF, SAME, SAME, SAME]),
    (s::GYM_BUZZ, [OFF, SAME, OFF, OFF]),
    (s::GYM_HIT, [OFF, SAME, OFF, OFF]),
    (s::GYM_LEGS, [OFF, SAME, OFF, OFF]),
    (s::LINE_CUT, [OFF, SAME, OFF, OFF]),
    // The signal to press R2, which is needed in every preset.
    (s::BITE, [SAME, SAME, SAME, SAME]),
    // The light bar.
    (s::LIGHT_SHOWS, ["minimal", SAME, "action", "driver"]),
];

/// Between the options in a line of the ini. Some choices contain a comma.
const BETWEEN: &str = " | ";

/// Name and help text of an entry.
type Entry = (&'static str, &'static str);
/// An option with its value in each entry, except the one for the user's own values.
type Line = (usize, Vec<u8>);

fn presets() -> Vec<Line> {
    let choice = |i: usize, name: &str| CHOICES[i].choices.iter().position(|&c| c == name).map_or(CHOICES[i].default, |v| v as u8);
    PRESETS.iter().map(|&(i, names)| (i, [SAME].into_iter().chain(names).map(|name| choice(i, name)).collect())).collect()
}

/// The special effects of the triggers (magic.rs, barrel.rs, craft.rs, pedals.rs) at each level; those without levels are on.
/// "normal" consists of the defaults. The nitrous (`NITRO`) and the climbing barrel (`BARREL`), off by default, are not set by this row.
fn specials() -> Vec<Line> {
    let all = (s::PISTOL_STORY..=s::AIR_BRAKES).chain(s::KERBS..=s::BIKE_IDLE).chain(s::SCOPE_HEART..=s::WEAK_HANDS).chain([s::AIM_JERK]);
    all.map(|i| (i, (0..LEVELS as u8).map(|level| level.min(CHOICES[i].choices.len() as u8 - 1)).collect())).collect()
}
const LEVELS: usize = 4;

/// The options that the row "Trigger specials: all" sets.
pub(crate) fn special_options() -> impl Iterator<Item = usize> {
    GROUPS[SPECIALS].table.iter().map(|line| line.0)
}

/// Whether the value of option `i` comes from the selected entry of a row. The last entry, the user's own values, does not
/// count.
pub(crate) fn sets(i: usize) -> bool {
    GROUPS.iter().any(|group| group.table.iter().any(|line| line.0 == i) && group.entry(&group.values()) != group.last())
}

/// A row that sets a group of options.
pub(crate) struct Group {
    pub(crate) label: &'static str,
    /// The last one stands for the user's own values.
    entries: &'static [Entry],
    table: LazyLock<Vec<Line>>,
    /// Key of the ini line with the user's own values.
    key: &'static str,
    /// The user's own values that were replaced by an entry, in the order of the table.
    own: Mutex<Option<Vec<u8>>>,
}

const SPECIALS_HELP: &str = "The special effects of guns, vehicles and aircraft in L2 and R2, all at once. Each also has a row of its own, most of them under More options.";

/// Indices into [`GROUPS`].
pub(crate) const PRESET: usize = 0;
pub(crate) const SPECIALS: usize = 1;
pub(crate) static GROUPS: [Group; 2] = [
    Group {
        label: "Preset",
        entries: &[
            ("balanced", "The default: what happens is felt, and little of what goes on all the time."),
            ("minimal", "Only what matters: shots, blows, crashes, falls, police and health. Triggers with their resistance, but without extras."),
            ("immersive", "Nearly everything there is: your steps, your clothes and the seat, thunder, and rain while you walk too."),
            ("action", "Weapons and fights in full, vehicles lighter, the world around you quiet."),
            ("driver", "Vehicles in full, weapons lighter, on foot only what matters."),
            ("your own", "As you have set it in the other sections."),
        ],
        table: LazyLock::new(presets),
        key: "preset_own",
        own: Mutex::new(None),
    },
    Group {
        label: "Trigger specials: all",
        entries: &[("off", SPECIALS_HELP), ("light", SPECIALS_HELP), ("normal", SPECIALS_HELP), ("strong", SPECIALS_HELP), ("mixed", SPECIALS_HELP)],
        table: LazyLock::new(specials),
        key: "trigger_specials_own",
        own: Mutex::new(None),
    },
];

impl Group {
    fn own(&self) -> MutexGuard<'_, Option<Vec<u8>>> {
        self.own.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Index of the user's own values in the row.
    fn last(&self) -> usize {
        self.entries.len() - 1
    }

    /// Current values of the options.
    fn values(&self) -> Vec<u8> {
        self.table.iter().map(|line| s::value(line.0)).collect()
    }

    /// Index of the entry with these values; the last one if there is none.
    fn entry(&self, values: &[u8]) -> usize {
        (0..self.last()).find(|&n| self.table.iter().zip(values).all(|(line, v)| line.1[n] == *v)).unwrap_or(self.last())
    }

    /// The names of the entries.
    pub(crate) fn names(&self) -> impl Iterator<Item = &'static str> {
        self.entries.iter().map(|entry| entry.0)
    }

    /// The selected entry.
    pub(crate) fn shown(&self) -> Entry {
        self.entries[self.entry(&self.values())]
    }

    /// Position of the selected entry on the scale of this row, for its bars in the menu: how many of how many are lit. Only the
    /// row for the special trigger effects has levels.
    pub(crate) fn level(&self) -> Option<(usize, usize)> {
        let at = self.entry(&self.values());
        (self.key == GROUPS[SPECIALS].key && at < self.last()).then_some((at, LEVELS - 1))
    }

    /// Whether an option differs from its default.
    pub(crate) fn changed(&self) -> bool {
        self.table.iter().any(|line| s::value(line.0) != CHOICES[line.0].default)
    }

    /// Whether the user's own values can be restored: an entry is selected, and they are kept.
    pub(crate) fn keeps(&self) -> bool {
        self.own().is_some() && self.entry(&self.values()) != self.last()
    }

    /// Selects the next or the previous entry. The user's own values are one as long as they are in use or kept.
    pub(crate) fn step(&self, by: i32) {
        let now = self.entry(&self.values());
        let count = self.last() + usize::from(now == self.last() || self.own().is_some());
        let to = (now as i32 + by).rem_euclid(count as i32) as usize;
        let values = if to == self.last() { self.own().take() } else { Some(self.table.iter().map(|line| line.1[to]).collect()) };
        if let Some(values) = values {
            self.set(values);
        }
    }

    /// Resets all options to their defaults. Returns whether anything changed.
    pub(crate) fn to_default(&self) -> bool {
        self.set(self.table.iter().map(|line| CHOICES[line.0].default).collect())
    }

    /// Sets all options, and keeps the values in use if they are the user's own: they match no entry of this row, and are not
    /// those of an entry of another one. Returns whether anything changed.
    fn set(&self, to: Vec<u8>) -> bool {
        let was = self.values();
        if to != was && self.entry(&was) == self.last() && !self.table.iter().all(|line| sets(line.0)) {
            *self.own() = Some(was.clone());
        }
        self.table.iter().zip(&to).for_each(|(line, v)| s::set(line.0, *v));
        to != was
    }

    /// The user's own values from their line in the ini: `key value | key value | ...`. Options that are not listed have
    /// their default; unknown keys and values are ignored. None if an entry has these values.
    fn parse(&self, line: &str) -> Option<Vec<u8>> {
        let mut own: Vec<u8> = self.table.iter().map(|line| CHOICES[line.0].default).collect();
        for (key, choice) in line.split(BETWEEN.trim()).filter_map(|part| part.trim().split_once(' ')) {
            let Some(at) = self.table.iter().position(|line| CHOICES[line.0].key == key) else { continue };
            if let Some(v) = CHOICES[self.table[at].0].choices.iter().position(|&c| c == choice.trim()) {
                own[at] = v as u8;
            }
        }
        (self.entry(&own) == self.last()).then_some(own)
    }
}

/// The selected entries, for the log.
pub(crate) fn summary() -> String {
    let overall = CHOICES[s::OVERALL].choices[usize::from(s::value(s::OVERALL))];
    format!("preset: {}, overall strength: {overall}, trigger specials: {}", GROUPS[PRESET].shown().0, GROUPS[SPECIALS].shown().0)
}

/// Discards the user's own values that are kept.
pub(crate) fn forget() {
    GROUPS.iter().for_each(|group| *group.own() = None);
}

/// The lines of the ini for the user's own values that are kept: those that differ from the defaults.
pub(crate) fn lines() -> String {
    let mut out = String::new();
    for group in &GROUPS {
        let Some(own) = group.own().clone() else { continue };
        let differ = group.table.iter().zip(own).map(|(line, v)| (&CHOICES[line.0], v)).filter(|(c, v)| *v != c.default);
        let all: Vec<String> = differ.map(|(c, v)| format!("{} {}", c.key, c.choices[usize::from(v)])).collect();
        out.push_str(&format!("{} = {}\r\n", group.key, all.join(BETWEEN)));
    }
    out
}

/// Reads the lines written by [`lines`] from the text of an ini whose options have been applied, and sets options that
/// are missing in it as the selected entry has them. That requires more than half of the options of the group, as an
/// ini from before the presets (0.3.0) contains fewer.
pub(crate) fn read(text: &str) {
    let lines = text.lines().map(str::trim).filter(|line| !line.starts_with([';', '#'])).filter_map(|line| line.split_once('='));
    let lines: Vec<(&str, &str)> = lines.map(|(key, value)| (key.trim(), value.trim())).collect();
    for group in &GROUPS {
        *group.own() = lines.iter().find(|line| line.0 == group.key).and_then(|line| group.parse(line.1));
        let (there, missing): (Vec<&Line>, Vec<&Line>) = group.table.iter().partition(|line| lines.iter().any(|l| l.0 == CHOICES[line.0].key));
        if there.len() > missing.len()
            && let Some(n) = (0..group.last()).find(|&n| there.iter().all(|line| line.1[n] == s::value(line.0)))
        {
            missing.iter().for_each(|line| s::set(line.0, line.1[n]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{as_if_loaded, mark, read_for_tests, reset, text};

    /// Options of the haptics that no preset sets: the switch, the total strength, the output, the priorities, sounds of no known
    /// kind, the camera condition for rain and snow, and the kinds of guns.
    const APART: [usize; 24] = [
        s::HAPTICS, s::HAPTICS_STRENGTH, s::HAPTICS_STRAIGHT, s::HAPTICS_PRIORITY, s::FELT_1, s::FELT_2, s::FELT_3, s::FELT_4, s::FELT_5, s::FELT_6, s::FELT_7, s::FELT_8, s::FELT_9,
        s::HAPTICS_OTHER, s::HAPTICS_SKY, s::HAPTICS_SHOTS_EACH, s::HAPTICS_SHOTS_PISTOLS, s::HAPTICS_SHOTS_REVOLVERS, s::HAPTICS_SHOTS_SMGS, s::HAPTICS_SHOTS_RIFLES,
        s::HAPTICS_SHOTS_MACHINE_GUNS, s::HAPTICS_SHOTS_SHOTGUNS, s::HAPTICS_SHOTS_SNIPERS, s::HAPTICS_SHOTS_LAUNCHERS,
    ];
    const NAMES: [&str; 6] = ["balanced", "minimal", "immersive", "action", "driver", "your own"];
    const BALANCED: usize = 0;
    const MINIMAL: usize = 1;
    const IMMERSIVE: usize = 2;
    const ACTION: usize = 3;
    const DRIVER: usize = 4;
    /// In the row for the specials.
    const NORMAL: usize = 2;

    fn presets() -> &'static Group {
        &GROUPS[PRESET]
    }

    fn choose(i: usize, name: &str) {
        s::set(i, CHOICES[i].choices.iter().position(|&c| c == name).unwrap() as u8);
    }

    fn name(i: usize, v: u8) -> &'static str {
        CHOICES[i].choices[usize::from(v)]
    }

    /// Applies a saved ini to the state of a first start.
    fn restarted(ini: &str) {
        reset();
        as_if_loaded(Some(ini));
    }

    #[test]
    fn every_haptics_option_has_one_line() {
        let listed = |i: usize| PRESETS.iter().filter(|line| line.0 == i).count() + APART.iter().filter(|&&a| a == i).count();
        for (i, c) in CHOICES.iter().enumerate() {
            let haptics = c.key.starts_with("haptics");
            assert!(listed(i) == 1 || !haptics && listed(i) == 0, "{}: every option of the haptics needs one line in PRESETS (presets.rs)", c.key);
        }
        // All special effects of the triggers are part of a preset, and nothing that sets a colour, a strength or an order.
        assert!(special_options().all(|i| listed(i) == 1));
        assert!(PRESETS.iter().all(|&(i, _)| !CHOICES[i].key.ends_with("_colour") && !CHOICES[i].key.ends_with("_strength") && s::place(i).is_none()));
        for (i, names) in PRESETS {
            assert!(names.iter().all(|name| *name == SAME || CHOICES[*i].choices.contains(name)), "{}: {names:?}", CHOICES[*i].key);
        }
        // The key in the line of the ini ends at the first space, and a choice at the separator.
        for line in GROUPS.iter().flat_map(|group| group.table.iter()) {
            assert!(!CHOICES[line.0].key.contains(' ') && !CHOICES[line.0].choices.iter().any(|c| c.contains(BETWEEN.trim())), "{}", CHOICES[line.0].key);
        }
    }

    /// Each entry sets the options of its group to its values and no others, and leaves all marks.
    #[test]
    fn an_entry_sets_the_options_of_its_group_only() {
        as_if_loaded(Some("version = 0.3.0\r\n"));
        reset();
        for (group, default) in GROUPS.iter().zip([BALANCED, NORMAL]) {
            let others = || (0..CHOICES.len()).filter(|&i| group.table.iter().all(|line| line.0 != i)).map(|i| (i, s::value(i))).collect::<Vec<_>>();
            let marks = || (0..CHOICES.len()).filter(|&i| mark(i).is_some()).collect::<Vec<_>>();
            let before = (others(), marks());
            assert!(!group.changed());
            for n in (1..=group.last()).map(|n| (default + n) % group.last()) {
                group.step(1);
                assert_eq!((group.shown(), group.changed()), (group.entries[n], n != default));
                assert!(group.table.iter().all(|line| s::value(line.0) == line.1[n]) && (others(), marks()) == before, "{}", group.entries[n].0);
            }
            group.step(-1);
            assert_eq!(group.shown(), group.entries[(default + group.last() - 1) % group.last()]);
            assert_eq!((group.to_default(), group.to_default(), group.shown()), (true, false, group.entries[default]));
            // None of them turns another option off.
            assert!(group.table.iter().all(|line| (0..CHOICES[line.0].choices.len()).all(|_| s::step(line.0, 1).is_empty())));
        }
        reset();
    }

    /// "Immersive" contains everything in "balanced"; "action" and "driver" contain everything in "minimal".
    #[test]
    fn the_presets_build_on_each_other() {
        let effects = || presets().table.iter().filter(|line| line.0 != s::LIGHT_SHOWS);
        let on = |n: usize| effects().filter(move |line| name(line.0, line.1[n]) != "off").map(|line| line.0).collect::<Vec<_>>();
        for (more, less) in [(IMMERSIVE, BALANCED), (ACTION, MINIMAL), (DRIVER, MINIMAL)] {
            let (all, part) = (on(more), on(less));
            let without: Vec<&str> = part.iter().filter(|i| !all.contains(i)).map(|&i| CHOICES[i].key).collect();
            assert!(without.is_empty() && all.len() > part.len(), "{} without {without:?}", NAMES[more]);
        }
        assert!(on(MINIMAL).len() < on(BALANCED).len());
        assert!(presets().table.iter().all(|line| line.1[BALANCED] == CHOICES[line.0].default));
        assert!(GROUPS[SPECIALS].table.iter().all(|line| line.1[NORMAL] == CHOICES[line.0].default));
    }

    /// The choices of an option go from less to more: no option is stronger in "minimal" than in "balanced", or in
    /// "balanced" than in "immersive". "Action" and "driver" are nowhere below "minimal".
    #[test]
    fn no_option_is_stronger_in_the_smaller_preset() {
        for (more, less) in [(BALANCED, MINIMAL), (IMMERSIVE, BALANCED), (ACTION, MINIMAL), (DRIVER, MINIMAL)] {
            // The sets of the light bar's effects are not in this order, and more balance is less to feel.
            for (i, values) in presets().table.iter().filter(|line| ![s::LIGHT_SHOWS, s::HAPTICS_BALANCE].contains(&line.0)) {
                let [of_more, of_less] = [more, less].map(|n| values[n]);
                assert!(of_more >= of_less, "{}: {} {}, {} {}", CHOICES[*i].key, NAMES[more], name(*i, of_more), NAMES[less], name(*i, of_less));
            }
        }
    }

    /// The triggers and the light bar: "minimal" has only the resistance and what matters, "action" weapons in full and vehicles
    /// lighter, "driver" the other way round. The resistance itself and the colours are the same in all of them.
    #[test]
    fn a_preset_sets_the_triggers_and_the_light_bar_too() {
        reset();
        choose(s::GAS, "light");
        choose(s::LIGHT_LOW, "coral");
        let of = || {
            let [gun, car, boat, plane] = [s::PISTOL_STORY, s::KERBS, s::BOAT_HUMP, s::PLANE_STALL].map(|i| name(i, s::value(i)));
            (presets().shown().0, [gun, car, boat, plane], name(s::HANDS, s::value(s::HANDS)), name(s::LIGHT_SHOWS, s::value(s::LIGHT_SHOWS)), GROUPS[SPECIALS].shown().0)
        };
        let (off, normal, light) = ("off", "normal", "light");
        let hands = "light, from 90%";
        assert_eq!(of(), ("balanced", [normal; 4], hands, "all", normal));
        for expected in [
            ("minimal", [off; 4], off, "minimal", off),
            ("immersive", [normal; 4], hands, "all", normal),
            ("action", [normal, light, light, light], off, "action", "mixed"),
            ("driver", [light, normal, normal, normal], off, "driver", "mixed"),
            ("balanced", [normal; 4], hands, "all", normal),
        ] {
            presets().step(1);
            assert_eq!(of(), expected);
            assert_eq!([s::GAS, s::LIGHT_LOW, s::OVERALL, s::PULL].map(|i| name(i, s::value(i))), ["light", "coral", normal, "at the shot"]);
        }
        reset();
    }

    /// No entry switches something on that has no effect with the other values of the entry.
    #[test]
    fn what_an_entry_switches_on_has_an_effect() {
        reset();
        choose(s::HAPTICS, "on");
        choose(s::HAPTICS_FEEL, "clear");
        for group in &GROUPS {
            for n in 0..group.last() {
                for line in group.table.iter().filter(|line| line.1[n] != CHOICES[line.0].default && name(line.0, line.1[n]) != "off") {
                    assert!(s::needs(line.0).is_none() && !s::folded(line.0), "{}: {}", group.entries[n].0, CHOICES[line.0].key);
                }
                group.step(1);
            }
        }
        reset();
    }

    /// The user's own values are an entry of the row, survive a restart, and are restored exactly.
    #[test]
    fn own_values_are_kept_and_restored() {
        reset();
        assert_eq!((presets().shown().0, summary().as_str()), ("balanced", "preset: balanced, overall strength: normal, trigger specials: normal"), "first start");
        let row = |by: i32, n: usize| (0..n).map(|_| { presets().step(by); presets().shown().0 }).collect::<Vec<_>>();
        assert_eq!(row(1, 6), ["minimal", "immersive", "action", "driver", "balanced", "minimal"], "no own values, no entry for them");
        assert_eq!(row(-1, 2), ["balanced", "driver"]);
        reset();
        for (i, name) in [(s::HAPTICS, "on"), (s::HAPTICS_ENGINES, "25%"), (s::HAPTICS_CLOSED, "off"), (s::HAPTICS_WHILE, "jogging too"), (s::PISTOL_STORY, "strong"), (s::LIGHT_SHOWS, "driver"), (s::BRAKE, "light")] {
            choose(i, name);
        }
        let mine = text();
        assert!(presets().shown().0 == "your own" && !presets().keeps() && !mine.contains("\npreset_own"), "{mine}");
        const LINE: &str = "\r\npreset_own = haptics_engines 25% | haptics_rain_closed off | haptics_weather_while jogging too | pistol_special strong | light_bar_shows driver\r\n";
        for (by, order) in [(1, [0, 1, 2, 3, 4, 5]), (-1, [4, 3, 2, 1, 0, 5])] {
            for n in order {
                presets().step(by);
                assert_eq!((presets().shown().0, presets().keeps()), (NAMES[n], n != 5));
                let ini = text();
                let sorted = |line: &str| { let mut all: Vec<String> = line.trim().split(['|', '=']).map(|part| part.trim().to_owned()).collect(); all.sort(); all };
                let line = ini.lines().find(|line| line.starts_with("preset_own"));
                assert_eq!(line.map(sorted), (n != 5).then(|| sorted(LINE)), "{ini}");
                restarted(&ini);
                assert_eq!(text(), ini);
            }
            assert_eq!(text(), mine);
        }
        // Back to the defaults keeps them too. A reset of everything does not.
        assert!(presets().to_default() && presets().keeps() && presets().shown().0 == "balanced");
        reset();
        assert!(!presets().keeps());
    }

    /// The mixture of a preset does not replace the user's own special effects, which the row for all of them keeps.
    #[test]
    fn a_preset_does_not_replace_the_own_specials() {
        reset();
        let specials = &GROUPS[SPECIALS];
        choose(s::PISTOL_STORY, "strong");
        choose(s::KERBS, "off");
        let mine = specials.values();
        specials.step(1);
        assert_eq!((specials.shown().0, specials.keeps()), ("off", true));
        for name in ["action", "driver"] {
            while presets().shown().0 != name {
                presets().step(1);
            }
            assert_eq!(specials.shown().0, "mixed");
            specials.step(1);
            assert_eq!((specials.shown().0, specials.keeps()), ("off", true));
        }
        specials.step(-1);
        assert_eq!((specials.shown().0, specials.values()), ("mixed", mine));
        reset();
    }

    /// A changed option turns an entry into own values, which replace the kept ones when the row is changed. A change
    /// that is undone does not.
    #[test]
    fn a_changed_option_makes_the_values_the_users_own() {
        reset();
        choose(s::HAPTICS_ENGINES, "25%");
        presets().step(2);
        assert_eq!((presets().shown().0, presets().keeps()), ("minimal", true));
        choose(s::HAPTICS_RAIN, "60%");
        assert_eq!((presets().shown().0, presets().keeps()), ("your own", false));
        choose(s::HAPTICS_RAIN, "off");
        assert_eq!((presets().shown().0, presets().keeps()), ("minimal", true));
        choose(s::HAPTICS_RAIN, "60%");
        let mine = text();
        presets().step(1);
        presets().step(-1);
        let without = |ini: &str| ini.lines().filter(|line| !line.starts_with("preset_own")).map(str::to_owned).collect::<Vec<_>>();
        assert_eq!((presets().shown().0, without(&text())), ("your own", without(&mine)));
        assert_eq!((s::value(s::HAPTICS_ENGINES), name(s::HAPTICS_RAIN, s::value(s::HAPTICS_RAIN))), (0, "60%"));
        // Everything off is not an entry.
        presets().table.iter().for_each(|line| if let Some(off) = CHOICES[line.0].choices.iter().position(|&c| c == "off") { s::set(line.0, off as u8) });
        assert_eq!(presets().shown().0, "your own");
        reset();
    }

    /// An ini from before the presets keeps all its values, also if they are those of an entry as far as it goes.
    #[test]
    fn an_older_ini_is_not_changed() {
        // The options of 0.3.0. One of 1.0.0 has the place of an option that was removed.
        let old: Vec<usize> = PRESETS.iter().map(|line| line.0).filter(|&i| i <= s::HAPTICS_HANDS && i != s::HAPTICS_FUEL).collect();
        assert_eq!(old.len(), 46);
        let ini = |values: &dyn Fn(usize) -> &'static str| {
            old.iter().fold("version = 0.3.0\r\nhaptics = on\r\n".to_owned(), |ini, &i| ini + &format!("{} = {}\r\n", CHOICES[i].key, values(i)))
        };
        for n in 0..=presets().last() {
            // The values of each entry, and different ones.
            let of = |i: usize| presets().table.iter().find(|line| line.0 == i).unwrap().1.get(n).map_or(if i == s::HAPTICS_ENGINES { "25%" } else { name(i, CHOICES[i].default) }, |v| name(i, *v));
            restarted(&ini(&of));
            assert!(old.iter().all(|&i| name(i, s::value(i)) == of(i)), "{n}");
            // The recoil, the special effects of the triggers and the strokes are defaults, but are not switched on by an update.
            let off = |i: usize| [s::HAPTICS_RECOIL, s::BICYCLE_STROKES, s::KAYAK_STROKES, s::RUBBER].contains(&i) || special_options().any(|j| j == i);
            let expected = |i: usize| if off(i) { 0 } else { CHOICES[i].default };
            assert!(presets().table.iter().filter(|line| !old.contains(&line.0)).all(|line| s::value(line.0) == expected(line.0)), "{n}");
            assert_eq!((presets().shown().0, presets().keeps(), GROUPS[SPECIALS].shown().0), ("your own", false, "off"));
        }
        reset();
    }

    /// Options that a later version adds follow the selected entry; next to own values they have their default.
    #[test]
    fn a_missing_option_follows_the_selected_entry() {
        let added = [s::HAPTICS_RAIN, s::HAPTICS_HURT, s::HAPTICS_SCRAPING];
        let without = |ini: String| ini.split_inclusive("\r\n").filter(|line| !added.iter().any(|&i| line.starts_with(&format!("{} = ", CHOICES[i].key)))).collect::<String>();
        for n in 0..presets().last() {
            reset();
            presets().step(n as i32);
            let ini = without(text());
            restarted(&ini);
            assert_eq!(presets().shown().0, NAMES[n]);
        }
        reset();
        presets().step(1);
        choose(s::HAPTICS_ENGINES, "25%");
        let ini = without(text());
        restarted(&ini);
        assert!(presets().shown().0 == "your own" && added.iter().all(|&i| s::value(i) == CHOICES[i].default));
        // A few lines of a file say nothing about the others.
        reset();
        read_for_tests("haptics_steps = 100%\r\nhaptics_rain = off\r\n");
        assert_eq!((name(s::HAPTICS_RAIN, s::value(s::HAPTICS_RAIN)), s::value(s::HAPTICS_SNOW)), ("off", CHOICES[s::HAPTICS_SNOW].default));
        reset();
    }

    #[test]
    fn a_line_edited_by_hand_is_read_as_far_as_it_is_valid() {
        let of = |line: &str| {
            reset();
            read_for_tests(&format!("preset_own = {line}\r\n"));
            presets().keeps().then(|| text().lines().find_map(|line| line.strip_prefix("preset_own = ").map(str::to_owned)).unwrap())
        };
        assert_eq!(of("haptics_rain 5%").as_deref(), Some("haptics_rain 5%"));
        let more = " haptics_rain   5% || hold_hands light, from 80%|haptics_rain_open until you drive off|junk| haptics_snow 7%| brake off | haptics_strength 5%";
        assert_eq!(of(more).as_deref(), Some("haptics_rain 5% | haptics_rain_open until you drive off | hold_hands light, from 80%"));
        for nothing in ["", "junk", "haptics_rain 100%", "haptics_rain"] {
            assert_eq!(of(nothing), None, "{nothing}");
        }
        reset();
    }

    /// One row sets all special trigger effects to a level, or on if they have no levels.
    #[test]
    fn all_specials_have_one_level() {
        reset();
        let row = &GROUPS[SPECIALS];
        assert_eq!((row.shown().0, row.changed()), ("normal", false));
        for (level, name) in [(3, "strong"), (0, "off"), (1, "light"), (2, "normal")] {
            row.step(1);
            assert_eq!((row.shown().0, s::value(s::SNIPER_STORY), s::value(s::EDGE), s::value(s::NITRO)), (name, level, level, 0));
        }
        choose(s::HELI_ROTOR, "light");
        assert_eq!((row.shown().0, row.changed(), s::value(s::HAPTICS_FLASHBANG), s::value(s::FLASHBANG_LIGHT)), ("mixed", true, CHOICES[s::HAPTICS_FLASHBANG].default, CHOICES[s::FLASHBANG_LIGHT].default));
        let mine = text();
        let through: Vec<_> = (0..5).map(|_| { row.step(-1); row.shown().0 }).collect();
        assert_eq!((through, text()), (vec!["strong", "normal", "light", "off", "mixed"], mine));
        row.step(1);
        assert!(text().contains("\r\ntrigger_specials_own = helicopter_rotor light\r\n"));
        reset();
    }
}
