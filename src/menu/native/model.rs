//! Reuse the plugin's effect model, including every "More options" group.
//! Lists have explicit indices because some swipe assignments are conditional.
use super::super::{Page, Row, capital, shown};
use crate::{inputs, presets, profiles, settings as s, swipe};
use s::CHOICES;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Choice(usize),
    SearchFade,
    Group(usize),
    Key,
    Pad,
    Overlay,
    Profile,
    Load,
    Save,
    Delete,
    Reset,
    Keep,
    Upgrade,
}

pub struct Section {
    pub name: &'static str,
    pub items: Vec<Item>,
}

pub struct Tab {
    pub name: &'static str,
    pub sections: Vec<Section>,
}

pub fn tabs() -> Vec<Tab> {
    use Item::*;
    use Page::*;
    let mut result = Vec::new();
    let mut tab = |name, pages: &[Page]| {
        let mut sections = Vec::new();
        for &page in pages {
            let mut add = |name, rows: &[Row]| {
                let mut items: Vec<_> = rows
                    .iter()
                    .filter_map(|row| match *row {
                        Row::Choice(i) => Some(Choice(i)),
                        Row::Group(i) => Some(Group(i)),
                        Row::Key => Some(Key),
                        Row::Pad => Some(Pad),
                        _ => None,
                    })
                    .collect();
                if let Some(at) = items.iter().position(|item| *item == Choice(s::SEARCH_EDGE)) {
                    // This setting distinguishes no fading from fading to total darkness.
                    items.insert(at, SearchFade);
                }
                if !items.is_empty() {
                    sections.push(Section { name, items });
                }
            };
            let (title, _, _, rows) = page.table();
            add(
                match page {
                    Menu => "Optional overlay",
                    Look => "Overlay appearance",
                    Aircraft => "Aircraft and parachute",
                    CarGas => "Car accelerator",
                    CarBrake => "Car brake",
                    BikeGas => "Motorcycle throttle",
                    BikeBrake => "Motorcycle brake",
                    Activities => "Activities",
                    _ => title,
                },
                rows,
            );
            for &(heading, rows) in page.more() {
                add(if heading == "Both" { "Aircraft engines" } else { heading }, rows);
            }
        }
        result.push(Tab { name, sections });
    };
    tab("General", &[Presets]);
    tab("Triggers", &[Triggers, Weapons, Activities]);
    tab("Driving", &[Cars, CarGas, CarBrake, Bikes, BikeGas, BikeBrake, Boats, Aircraft]);
    tab("Haptics", &[Haptics, HapticWeapons, HapticVehicles, HapticPriority]);
    tab("World", &[HapticSteps, HapticHands, HapticWeather, HapticRest]);
    tab("Light bar", &[Light, LightDriving, LightCraft, LightOwn, LightPriority]);
    tab("Signals", &[LightPolice, LightHealth, LightStory, LightProfile, LightWorld]);
    tab("Controls", &[Touchpad, Menu, Look]);
    let general = &mut result[0].sections;
    general.push(Section { name: "Profiles", items: vec![Profile, Load, Save, Delete] });
    if s::asks() {
        general.push(Section { name: "Updated effects", items: vec![Keep, Upgrade] });
    }
    general.push(Section { name: "Plugin", items: vec![Choice(s::CHECK_UPDATES), Reset] });
    for section in &mut result.last_mut().unwrap().sections {
        section.items.retain(|i| *i != Choice(s::CHECK_UPDATES));
        if section.items.contains(&Key) {
            section.items.insert(0, Overlay);
        }
    }
    result
}

pub struct Options {
    pub names: Vec<String>,
    pub values: Vec<u8>,
    pub default: i32,
    pub slider: Option<Slider>,
}

/// Display real units in VISE and keep the original discrete INI choices.
pub struct Slider {
    pub unit: &'static str,
    pub stops: Vec<i32>,
    pub step: i32,
}

impl Slider {
    fn new(i: usize, values: &mut Vec<u8>) -> Option<Self> {
        let names = CHOICES[i].choices;
        let unit = match i {
            s::OWN_HUE | s::HAPTICS_DRIFT => "°",
            s::HAPTICS_ENGINE_UNTIL => "km/h",
            s::WATER_DEPTH => "m",
            _ => "%",
        };
        let stops = match i {
            s::HAPTICS_DRIFT => vec![3, 5, 8, 10, 12, 15, 20, 25, 30],
            s::HAPTICS_ENGINE_UNTIL => vec![2, 4, 6, 8, 10, 15, 20, 30, 50],
            s::WATER_DEPTH => vec![0, 20, 40, 60],
            s::WEAK_LIGHT => vec![0, 20, 30, 40],
            s::MENU_SLOW => {
                values.reverse();
                vec![10, 25, 50, 75, 100]
            }
            _ => {
                if i == s::SEARCH_EDGE {
                    values.remove(0);
                }
                values
                    .iter()
                    .map(|&v| {
                        let name = names[v as usize];
                        match (v, name) {
                            (0, "off") => Some(0),
                            _ if i == s::OWN_HUE => name.parse().ok(),
                            _ => name.strip_suffix('%')?.parse().ok(),
                        }
                    })
                    .collect::<Option<Vec<i32>>>()?
            }
        };
        if stops.len() < 2 || stops.len() != values.len() || stops.windows(2).any(|p| p[0] >= p[1]) {
            return None;
        }
        let first = stops[1] - stops[0];
        let step = if stops.windows(2).all(|p| p[1] - p[0] == first) { first } else { 1 };
        Some(Self { unit, stops, step })
    }

    // On uneven scales a single press should always reach the next supported
    // stop. A drag across several stops should land on the nearest one.
    pub fn index(&self, from: i32, to: i32) -> i32 {
        let at = self.stops.partition_point(|&n| n < to);
        let high = at.min(self.stops.len() - 1);
        let low = at.saturating_sub(1);
        if self.stops[high] == to || self.stops[low] == from {
            high as i32
        } else if self.stops[high] == from || to - self.stops[low] <= self.stops[high] - to {
            low as i32
        } else {
            high as i32
        }
    }
}

impl Options {
    fn list(names: impl IntoIterator<Item = String>, default: u8) -> Self {
        let names: Vec<_> = names.into_iter().collect();
        Self { values: (0..names.len() as u8).collect(), names, default: default.into(), slider: None }
    }

    pub fn display(&self, index: i32) -> i32 {
        self.slider.as_ref().map_or(index, |s| s.stops[index as usize])
    }

    pub fn index(&self, item: Item, selected: usize) -> i32 {
        let pos = match item {
            Item::Choice(s::SEARCH_EDGE) if s::value(s::SEARCH_EDGE) == 0 => Some(self.default as usize),
            Item::Choice(i) => self.values.iter().position(|&v| v == s::value(i)),
            Item::SearchFade => Some(usize::from(s::value(s::SEARCH_EDGE) != 0)),
            Item::Overlay => Some(s::VISE_OVERLAY.load(std::sync::atomic::Ordering::Relaxed) as usize),
            Item::Group(g) => {
                let group = &presets::GROUPS[g];
                let name = group.shown().0;
                group.names().position(|n| n == name)
            }
            Item::Key => self.names.iter().position(|name| *name == inputs::key().0),
            Item::Pad => self.names.iter().position(|name| *name == inputs::pad().0),
            Item::Profile => Some(selected),
            _ => None,
        };
        pos.unwrap_or(0) as i32
    }

    pub fn change(&self, item: Item, index: i32) {
        let Some(&v) = self.values.get(index as usize) else { return };
        match item {
            Item::Choice(i) => {
                if let Some((order, at)) = s::place(i) {
                    let mut entries = s::order(order);
                    if let Some(old) = entries.iter().position(|&e| e == v) {
                        entries.swap(at, old);
                        s::set_order(order, entries);
                    }
                } else {
                    s::step(i, i32::from(v) - i32::from(s::value(i)));
                    if i == s::HAPTICS_STYLE {
                        crate::haptics::recoil::sample();
                    }
                }
            }
            Item::Group(g) => {
                let group = &presets::GROUPS[g];
                let current = self.index(item, 0);
                let last = self.names.len() as i32 - 1;
                // "Your own" only exists after a custom set was saved by the group.
                if index == last && !group.keeps() && current != last {
                    group.step(if current == 0 { -1 } else { 1 });
                } else {
                    group.step(index - current);
                }
            }
            Item::SearchFade => {
                let i = s::SEARCH_EDGE;
                if v == 0 {
                    s::set(i, 0)
                } else if s::value(i) == 0 {
                    s::set(i, CHOICES[i].default)
                }
            }
            Item::Key => {
                inputs::set_key(&self.names[v as usize]);
            }
            Item::Overlay => s::VISE_OVERLAY.store(v != 0, std::sync::atomic::Ordering::Relaxed),
            Item::Pad => {
                inputs::set_pad(&self.names[v as usize]);
            }
            _ => {}
        }
    }
}

impl Item {
    pub fn options(self, files: &[profiles::Profile]) -> Options {
        use Item::*;
        match self {
            Choice(i) => {
                let c = &CHOICES[i];
                let mut options = Options::list([], c.default);
                for n in 0..c.choices.len() {
                    let v = n as u8;
                    if let Some(dir) = s::swipe_of(i) {
                        if n == swipe::OFFERED.len() && swipe::own(dir) == swipe::Act::Off {
                            continue;
                        }
                        if swipe::OFFERED.get(n).is_some_and(|o| o.1.is_berserks())
                            && !crate::fire::runs()
                            && s::value(i) != v
                        {
                            continue;
                        }
                    }
                    options.names.push(capital(&shown(i, v)));
                    options.values.push(v);
                }
                options.slider = Slider::new(i, &mut options.values);
                if options.slider.is_some() {
                    options.names = options.values.iter().map(|&v| capital(&shown(i, v))).collect();
                }
                options.default = options.values.iter().position(|&v| v == c.default).unwrap_or(0) as i32;
                options
            }
            Group(g) => {
                Options::list(presets::GROUPS[g].names().map(capital), if g == presets::SPECIALS { 2 } else { 0 })
            }
            SearchFade => Options::list(["Off".into(), "On".into()], 1),
            Overlay => Options::list(["Off".into(), "On".into()], 0),
            Key | Pad => {
                let (offered, current): (&[&str], _) =
                    if self == Key { (&inputs::KEYS, inputs::key().0) } else { (&inputs::PADS, inputs::pad().0) };
                let mut names: Vec<_> = offered.iter().map(|s| s.to_string()).collect();
                if self == Key {
                    names.push("off".into());
                }
                if !names.contains(&current) {
                    names.push(current);
                }
                Options::list(names, 0)
            }
            Profile if files.is_empty() => Options::list(["None".into()], 0),
            Profile => Options::list(files.iter().map(|f| f.name.clone()), 0),
            _ => Options::list([], 0),
        }
    }

    pub fn label(self) -> &'static str {
        use Item::*;
        match self {
            SearchFade => "Search: fade near the edge",
            Choice(s::SEARCH_EDGE) => "Search: edge brightness",
            Choice(s::MENU_SLOW) => "Overlay game speed",
            Choice(s::WEAK_LIGHT) => "Low health: pulse below",
            Choice(s::WATER_DEPTH) => "Underwater: darkest at",
            Choice(i) => CHOICES[i].label,
            Group(g) => presets::GROUPS[g].label,
            Key => "Overlay key",
            Pad => "Overlay shortcut",
            Overlay => "Enable overlay",
            Profile => "Saved profile",
            Save => "Save new profile",
            Load => "Load profile",
            Delete => "Delete profile",
            Reset => "Reset all settings",
            Keep => "Keep my settings",
            Upgrade => "Use new defaults",
        }
    }

    pub fn help(self) -> String {
        use Item::*;
        if let Choice(i) = self
            && let Some(help) = super::descriptions::selected(i)
        {
            return help.to_owned();
        }
        match self {
            Choice(i) if s::place(i).is_some() => if s::on_the_bar(i) {
                "The highest active effect controls the light bar. Choose an effect to swap its position with this one."
            } else {
                "Higher groups take priority when several effects play together. Choosing a group swaps its position with this one."
            },
            Choice(i) if s::swipe_of(i).is_some() => "Hold the assigned button by keeping your finger down after the swipe. Custom key combinations can also be set in EnhancedTriggers.ini.",
            Choice(s::KETTLEBELL) => "Feel the weight of the kettlebell in both triggers. Resistance is highest at the bottom of the swing and eases as you lift.",
            Choice(s::SIZE) => "Scale the optional overlay without changing the native pause menu.",
            Choice(s::PLACE) => "Choose where the optional overlay appears on screen.",
            Choice(s::OPACITY) => "Increase opacity to make the background of the optional overlay easier to read.",
            Choice(s::PICTURE) => "Show the illustration on the left side of the optional overlay.",
            Choice(s::FONT) => "Choose a typeface for the optional overlay. The pause menu always uses the game's own font.",
            Choice(s::HAPTICS_HABIT) => "Repeated small bumps, skids and waves feel softer until you get a break. Kerbs, potholes and speed bumps keep their strength.",
            SearchFade => "Fade the light bar as you approach the edge of a police search area. Turn this off for the same brightness everywhere.",
            Choice(s::SEARCH_EDGE) => "Set the brightness at the edge of a police search area. Moving this slider enables fading. At 0% the light goes dark at the edge.",
            Choice(s::WATER_DEPTH) => "Set the depth in metres where the underwater light stops getting darker. Set to 0 to disable dimming.",
            Choice(s::WEAK_LIGHT) => "The light bar pulses faster as your health falls below this percentage. Set to 0 to disable the warning.",
            Choice(s::MENU_SLOW) => "Set game speed while the optional overlay is open. 100% disables slow motion. The native page keeps the game paused.",
            Choice(s::OWN_TOUCH) => "While editing a custom colour, slide across the touchpad to change hue and up or down to change saturation.",
            Choice(s::HAPTICS_OTHER) => "Scale the game's vibration for events that have no separate haptic control.",
            Choice(s::HAPTICS_STRENGTH) => "Adjust the combined strength of the vibrations in both grips. Individual effects retain their relative strength.",
            Choice(s::CHECK_UPDATES) => "Check the original Enhanced DualSense project for updates on startup. It does not install updates or check this fork.",
            Overlay => "Allow the in-game overlay and its shortcuts alongside the native pause menu. Leave this off to free the shortcuts for other mods.",
            Choice(i) => CHOICES[i].help,
            Group(presets::PRESET) => return format!("{} Haptic feedback is switched on separately.", presets::GROUPS[presets::PRESET].shown().1),
            Group(_) => "Set trigger effects for all guns and vehicles together. Individual settings are in Triggers and Driving. Mixed restores your own combination when available.",
            Key => "Keyboard shortcut for the optional overlay. Choose Off to use only the pause menu and any controller shortcut.",
            Pad => "Hold the first button and press the second to open the optional overlay. Off frees the combination for other uses.",
            Profile => "Select a file from EnhancedTriggers profiles. Use Load profile to apply it. Reopen this page to refresh the list.",
            Save => "Save all current options, colours and shortcuts to a new file. Reopen the page to see the new profile.",
            Load => "Apply the selected profile, including its shortcuts. Unsaved settings are backed up first. Press twice to confirm.",
            Delete => "Permanently remove the selected profile file. Your live settings stay the same. Press twice to confirm.",
            Reset => "Restore every plugin setting, including colours and shortcuts. Saved profiles are kept. Press twice to confirm.",
            Keep => "Keep the current effects after this update and dismiss the update question.",
            Upgrade => "Back up your current settings before applying the new effect defaults. Haptic activation and menu preferences are kept. Press twice to confirm.",
        }.to_owned()
    }
}
