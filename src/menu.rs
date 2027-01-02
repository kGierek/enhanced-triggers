//! The menu: its pages and rows, and what the keyboard and the controller do there. [`crate::panel`] draws it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::berserk::{self, Line};
use crate::lang::{self, tr};
use crate::panel::{self, Graph, Kind, Sample, Section, Stand, Star, Tone, Use, View};
use crate::settings::{self, CHOICES, Mark};
use crate::swipe::Act;
use crate::vh::Api;
use crate::Problem;
use crate::profiles::{self, Loaded, Profile};
use crate::{device, inputs, pad, presets, settings as s};

mod native;

pub(crate) fn startup_hint() -> String {
    if native::registered() { "Pause menu".into() } else { opened_by() }
}

/// Shown when enabling an option has disabled options that conflict with it, and when these are enabled again; followed
/// by their names.
const NOT_TOGETHER: &str = "These do not work together. Off now: {}";
const ON_AGAIN: &str = "On again: {}";
/// Shown for an option that has no effect without another one: below its help text, and when it is selected.
const NEEDS: &str = "Does nothing until this is on: {}";
/// The same where the other option requires a certain value; followed by that value.
const NEEDS_AS: &str = "Does nothing until a row above is set to: {}";
/// The same where that option is not on this page, but is the first one of the parent page.
const NEEDS_BACK: &str = "Does nothing until the first row of the previous page is set to: {}";
/// The same where that option is on neither of them: the value, and the page that it is the first row of. Several pages if
/// the option works with the switch of each.
const NEEDS_THERE: &str = "Only with \"{}\" in the first row of: {}";
/// The same for the feel of the haptics, whose row is on the parent page.
const NEEDS_FEEL: &str = "Only with this feel of the haptics: {}";
/// The same for an effect of the light bar that is not among those shown: the row that selects them, and its first choice.
const NEEDS_SHOWN: &str = "Not among the effects shown now. Light bar > {}: {}";
/// Shown for an order that is to be saved: the places with the same item.
const TWICE: &str = "Not saved, the same effect: {}. Missing: {}. Enter or X again: put in what is missing.";
const PUT_IN: &str = "Saved. What was missing is in: {}";
const SAVED: &str = "Saved.";
/// Below the help text while the displayed order differs from the one in use.
const NOT_YET: &str = "Not saved yet.";
const MISSING: &str = "Not saved yet. Missing: {}";
/// Below the help text of an option marked as changed, while it is selected.
const NEW_DEFAULT: &str = "New default: {}";
/// While a swipe waits for the input to assign.
const PRESS_IT: &str = "Now press a button, several together, or a key. In {} s it stays as it was.";
/// Below the help text of a preset, while the user's own values are kept.
const OWN_KEPT: &str = "Your own values are kept: they are the last choice here.";
/// Below the help text of the presets, while the haptics are left to the launcher: the switch of the haptics is not changed by them.
const NO_HAPTICS: &str = "This mod's haptics are off. To turn them on: Haptics > Haptic feedback.";
/// The value of the row that opens the further options of a page, while some of them have values of the user's own.
const CHANGED: &str = "{} changed";
/// Below the help text of a swipe whose buttons cannot be pressed with this launcher.
const NOT_PRESSED: &str = "Your launcher reads the controller where this mod cannot press buttons.";
/// The same for the map under a finger.
const NOT_STEERED: &str = "Your launcher reads the controller where this mod cannot move its sticks.";
/// Below the help text of the position of the speed limiter's notch, with a layer that has a limiter but does not receive R2 through this mod.
const LIMITED: &str = "Your launcher has a speed limiter: the notch is at 70% now.";
/// Below the help text of an option that is on but has no effect because of another one ([`settings::rests`]); followed by its name.
const RESTS: &str = "Does nothing while this is on: {}";

/// The value of a profile's row after Enter or Delete, which act only when pressed again.
const LOAD_IT: &str = "press again to load";
const DELETE_IT: &str = "press again to delete";
/// The value of a row whose action has failed; the reason is below the list.
const NO_CHANGE: &str = "nothing changed";
const NOT_SAVED: &str = "not saved";
/// The reasons: of a profile that is to be loaded or deleted, and where the current settings have to be saved first.
const UNREADABLE: &str = "This file is gone or cannot be read.";
const NOT_DELETED: &str = "This file cannot be deleted. It may be write-protected, or in use by another program.";
const NOT_KEPT: &str = "Your settings could not be saved first, so nothing was changed. The folder \"{}\" is not writable.";
/// The same for a new profile.
const NOT_WRITTEN: &str = "The folder \"{}\" is not writable.";
const NO_PLACE: &str = "There can be {} profiles. Delete one first.";
/// After loading, saving and deleting, with the name of a profile. If loading has changed the key or the pad buttons of
/// the menu, the message states the new ones.
const LOADED: &str = "Loaded.";
const LOADED_KEPT: &str = "Loaded. Your settings from before are kept as the profile \"{}\".";
const LOADED_KEYS: &str = "Loaded. {}";
const SAVED_AS: &str = "Saved as \"{}\".";
const DELETED: &str = "Deleted: {}";

/// The question after an update to a version with other defaults, with the name of the profile; and the messages after
/// the answers, the last one if the profile could not be saved.
const QUESTION: [&str; 2] = ["This version was retuned, and the new default settings are made for it.", "Your own settings are kept in any case, as the profile \"{}\"."];
const NOW_NEW: &str = "The new defaults are in use. Your settings from before are in Settings, Presets, Profiles.";
const NOW_SAME: &str = "Your settings stay as they are. There is a copy of them in Settings, Presets, Profiles.";
const NOW_SAME_ONLY: &str = "Your settings stay as they are.";

const VK_BACK: u32 = 0x08;
const VK_RETURN: u32 = 0x0D;
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;
const VK_DELETE: u32 = 0x2E;
const VK_Q: u32 = crate::keys::Q as u32;
const VK_E: u32 = crate::keys::E as u32;
const VK_S: u32 = crate::keys::S as u32;

/// The pages; name, parent and rows of each are in [`Page::table`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    /// The sections at the left, whose pages are its rows. The page of the selected one is shown beside them.
    Main,
    Triggers,
    Weapons,
    Cars,
    CarGas,
    CarBrake,
    Bikes,
    BikeGas,
    BikeBrake,
    Boats,
    Aircraft,
    Activities,
    Haptics,
    HapticWeapons,
    HapticVehicles,
    HapticSteps,
    HapticHands,
    HapticWeather,
    HapticRest,
    HapticPriority,
    Light,
    LightDriving,
    LightCraft,
    LightPolice,
    LightHealth,
    LightStory,
    LightProfile,
    LightWorld,
    LightPriority,
    LightOwn,
    Menu,
    Presets,
    Look,
    Touchpad,
    /// Copies of the settings file (profiles.rs).
    Profiles,
    /// The further options of a page, in groups ([`Page::more`]). The last row of that page opens it.
    More(&'static Page),
    /// The options of the mod Berserk, as it lists them; available while it provides a list.
    Berserk,
    /// Whether to use the new defaults ([`settings::ask`]): shown when the menu is opened, not opened by a row.
    NewDefaults,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Choice(usize),
    /// The name of a group of rows, above them. It cannot be selected.
    Head(&'static str),
    /// A group of options that are set together: an index into [`presets::GROUPS`].
    Group(usize),
    Key,
    Pad,
    Open(Page),
    Reset,
    /// A profile, by its place in the list; and the row that saves a new one.
    Profile(usize),
    SaveProfile,
    /// The answers to the question about the new defaults.
    UseDefaults,
    KeepSettings,
    /// A line of Berserk's list.
    Its(usize),
    /// Diagnostic builds only: the test tones of the haptics (haptics/measure.rs).
    Measure,
}

impl Row {
    /// The option whose requirement ([`settings::needs`]) applies to this row; None: the row always has an effect.
    fn option(self) -> Option<usize> {
        match self {
            Row::Choice(i) => Some(i),
            _ => None,
        }
    }
}

/// The name of the page with the further options of another one, and of the row that opens it.
const MORE: &str = "More options";

impl Page {
    /// The name, the parent page, the help text of the row there that opens this one, and the rows: the main options of the subject. The others are in
    /// [`Page::more`]. An option that depends on another one is directly below it ([`settings::under`]). Rows that depend on the build or on another mod
    /// are added in [`Menu::rows`].
    fn table(self) -> (&'static str, Page, &'static str, &'static [Row]) {
        use Row::{Choice, Open};
        match self {
            Page::Main => ("", Page::Main, "", &[Open(Page::Triggers), Open(Page::Haptics), Open(Page::Light), Open(Page::Menu)]),

            // The subjects have the same names and the same order in all sections.
            Page::Triggers => ("Triggers", Page::Main, "What L2 and R2 do as you fire, drive, fly, lift weights or fish.", &[
                Choice(s::STYLE), Row::Group(presets::SPECIALS), Open(Page::Weapons), Open(Page::Cars), Open(Page::Bikes), Open(Page::Boats),
                Open(Page::Aircraft), Open(Page::Activities),
            ]),
            Page::Weapons => ("Weapons", Page::Triggers, "How R2 pulls, breaks and kicks with each gun, and what L2 does while you aim.", &[
                Choice(s::GUNS), Choice(s::WEAPON_STRENGTH), Choice(s::PULL), Choice(s::FIRE), Choice(s::AIM), Choice(s::AIM_FOCUS), Choice(s::AIM_FOCUS_AT),
                Choice(s::AIM_FOCUS_WALL),
            ]),
            Page::Cars => ("Cars", Page::Triggers, "The pedals: gas on R2, brake on L2, the speed limiter, gears and kerbs.", &[
                Choice(s::CARS), Choice(s::CAR_STRENGTH), Open(Page::CarGas), Open(Page::CarBrake), Choice(s::GEAR_SHIFT), Choice(s::KERBS), Choice(s::LANDING),
                Choice(s::START_CAR),
            ]),
            // The speed limiter and hot brakes are one option each for cars and motorcycles, with a row on the pages of both.
            Page::CarGas => ("Gas", Page::Cars, "How R2 pushes back, and the notch of the speed limiter.", &[
                // For L2, the gas is processed in reverse.
                Choice(s::GAS), Choice(s::LIMITER), Choice(s::LIMITER_AT), Choice(s::REVERSE),
            ]),
            Page::CarBrake => ("Brake", Page::Cars, "How L2 pushes back, and the pulse of the ABS.", &[
                Choice(s::BRAKE), Choice(s::BRAKE_FROM), Choice(s::HEAVY_BRAKE), Choice(s::ABS), Choice(s::BRAKE_FADE),
            ]),
            Page::Bikes => ("Motorcycles and bicycles", Page::Triggers, "The throttle on R2, the brake on L2, and the pedals of a bicycle.", &[
                Choice(s::BIKES), Choice(s::BIKE_STRENGTH), Open(Page::BikeGas), Open(Page::BikeBrake), Choice(s::BIKE_GEAR_SHIFT), Choice(s::START_BIKE),
                Choice(s::PEDALS), Choice(s::BICYCLE_STROKES),
            ]),
            Page::BikeGas => ("Gas", Page::Bikes, "How R2 pushes back, and the notch of the speed limiter.", &[Choice(s::GRIP), Choice(s::LIMITER), Choice(s::LIMITER_AT)]),
            Page::BikeBrake => ("Brake", Page::Bikes, "How L2 pushes back, and the pulse of the ABS.", &[
                Choice(s::BIKE_BRAKE), Choice(s::BIKE_BRAKE_FROM), Choice(s::BIKE_ABS), Choice(s::BRAKE_FADE),
            ]),
            Page::Boats => ("Boats", Page::Triggers, "Motorboats, jet skis, kayaks and inflatables.", &[
                Choice(s::BOATS), Choice(s::BOAT_GAS), Choice(s::BOAT_HUMP), Choice(s::BOAT_WAVES), Choice(s::BOAT_GEAR), Choice(s::BOAT_AGROUND),
                Choice(s::BOAT_ENGINE), Choice(s::KAYAK), Choice(s::KAYAK_STROKES), Choice(s::INFLATABLE), Choice(s::RUBBER),
            ]),
            Page::Aircraft => ("Planes, helicopters, parachute", Page::Triggers, "The levers of a plane or a helicopter, and the lines of a parachute.", &[
                Choice(s::AIRCRAFT), Choice(s::LEVERS), Choice(s::HELI_UP), Choice(s::HELI_DOWN), Choice(s::CHUTE),
            ]),
            Page::Activities => ("Gym, fishing, holding hands", Page::Triggers, "Weights, the fishing rod, and a hand in yours.", &[
                Choice(s::GYM_STRENGTH), Choice(s::GYM), Choice(s::KETTLEBELL), Choice(s::GYM_BUZZ), Choice(s::GYM_HIT), Choice(s::GYM_LEGS), Choice(s::ROD),
                Choice(s::BITE), Choice(s::LINE_CUT), Choice(s::HANDS), Choice(s::HANDS_BEAT),
            ]),

            Page::Haptics => ("Haptics", Page::Main, "What you feel in the grips: shots, engines, crashes, steps, rain, your phone.", &[
                // Most effects need the feel "clear": it is on this page, although it rarely has to be changed.
                Choice(s::HAPTICS), Choice(s::HAPTICS_STRENGTH), Choice(s::HAPTICS_FEEL), Open(Page::HapticWeapons), Open(Page::HapticVehicles),
                Open(Page::HapticSteps), Open(Page::HapticHands), Open(Page::HapticWeather), Open(Page::HapticRest),
            ]),
            Page::HapticWeapons => ("Weapons and fights", Page::Haptics, "Shots and their recoil, blows that you land or take, explosions, your heart.", &[
                Choice(s::HAPTICS_SHOTS), Choice(s::HAPTICS_RECOIL), Choice(s::HAPTICS_STYLE), Choice(s::HAPTICS_HANDLING), Choice(s::HAPTICS_FISTS), Choice(s::HAPTICS_HURT),
                Choice(s::HAPTICS_EXPLOSIONS), Choice(s::HAPTICS_HEART), Choice(s::HAPTICS_FOCUS),
            ]),
            Page::HapticVehicles => ("Vehicles", Page::Haptics, "The engine, the road, skids, the ABS, crashes, passing vehicles, doors.", &[
                Choice(s::HAPTICS_ENGINES), Choice(s::HAPTICS_ROAD), Choice(s::HAPTICS_SLIDES), Choice(s::HAPTICS_LONG), Choice(s::HAPTICS_ABS), Choice(s::HAPTICS_CRASHES),
                Choice(s::HAPTICS_PASSING), Choice(s::HAPTICS_DOORS), Choice(s::HAPTICS_HANDBRAKE), Choice(s::HANDBRAKE_WHEN),
            ]),
            Page::HapticSteps => ("On foot", Page::Haptics, "Your steps, jumps, landings and falls.", &[
                Choice(s::HAPTICS_FOOTSTEPS), Choice(s::HAPTICS_JOG), Choice(s::HAPTICS_SPRINT), Choice(s::HAPTICS_CRUNCH), Choice(s::HAPTICS_STAIRS),
                Choice(s::HAPTICS_JUMPS), Choice(s::HAPTICS_STEPS), Choice(s::HAPTICS_FALLS), Choice(s::HAPTICS_FOOTING), Choice(s::HAPTICS_GRASS),
            ]),
            Page::HapticHands => ("Hands and activities", Page::Haptics, "What you hold or use, holding hands, animals, gym, fishing.", &[
                Choice(s::HAPTICS_THINGS), Choice(s::HAPTICS_HANDS), Choice(s::HAPTICS_ANIMALS), Choice(s::HAPTICS_GYM), Choice(s::HAPTICS_FISHING),
                Choice(s::HAPTICS_LIGHTER), Choice(s::HAPTICS_BINOCULARS), Choice(s::HAPTICS_DETECTOR), Choice(s::HAPTICS_TORCH),
            ]),
            Page::HapticWeather => ("Weather, water and air", Page::Haptics, "Rain, snow, thunder, water, boats on waves, the parachute.", &[
                Choice(s::HAPTICS_RAIN), Choice(s::HAPTICS_SNOW), Choice(s::HAPTICS_WHILE), Choice(s::HAPTICS_SKY), Choice(s::HAPTICS_CLOSED), Choice(s::HAPTICS_OPEN),
                Choice(s::HAPTICS_WEATHER), Choice(s::HAPTICS_WATER), Choice(s::HAPTICS_HULL), Choice(s::HAPTICS_SWELL), Choice(s::HAPTICS_PARACHUTE),
            ]),
            Page::HapticRest => ("Phone and the rest", Page::Haptics, "Phone, menus, cutscenes, music in clubs, and the classic rumble.", &[
                Choice(s::HAPTICS_PHONE), Choice(s::HAPTICS_CALLS), Choice(s::HAPTICS_MENUS), Choice(s::HAPTICS_SCENES), Choice(s::HAPTICS_CLUBS),
                Choice(s::HAPTICS_OTHER), Choice(s::HAPTICS_RUMBLE),
            ]),
            Page::HapticPriority => ("Haptic priority", Page::More(&Page::Haptics), "What gives way to what when several are felt at once.", &[
                Choice(s::FELT_1), Choice(s::FELT_2), Choice(s::FELT_3), Choice(s::FELT_4), Choice(s::FELT_5), Choice(s::FELT_6), Choice(s::FELT_7),
                Choice(s::FELT_8), Choice(s::FELT_9),
            ]),

            Page::Light => ("Light bar", Page::Main, "What the light bar shows: engine speed, police, health, Focus, weather.", &[
                Choice(s::LIGHT_BAR), Choice(s::LIGHT_SHOWS), Choice(s::LIGHT_LEVEL), Choice(s::LIGHT_BASE), Open(Page::LightDriving), Open(Page::LightCraft),
                Open(Page::LightPolice), Open(Page::LightHealth), Open(Page::LightStory), Open(Page::LightWorld),
            ]),
            Page::LightDriving => ("Cars and motorcycles", Page::Light, "Engine speed, brakes, gears and the handbrake.", &[
                Choice(s::RPM_LIGHT), Choice(s::LIGHT_SHIFT), Choice(s::LIGHT_LOW), Choice(s::LIGHT_MIDDLE), Choice(s::LIGHT_HIGH), Choice(s::PEDAL_LIGHT),
                Choice(s::LIGHT_GAS), Choice(s::LIGHT_BRAKE), Choice(s::BRAKE_DIMS), Choice(s::HANDBRAKE_LIGHT), Choice(s::GEAR_LIGHT),
            ]),
            Page::LightCraft => ("Boats, planes, helicopters", Page::Light, "Engine speed, speed, throttle or a beacon.", &[
                Choice(s::BOAT_LIGHT), Choice(s::PLANE_LIGHT), Choice(s::HELI_LIGHT), Choice(s::THROTTLE_R2), Choice(s::THROTTLE_L2), Choice(s::BEACON),
            ]),
            Page::LightPolice => ("Police chase", Page::Light, "Red and blue while you are chased, your own siren, the wanted stars.", &[
                Choice(s::POLICE_LIGHT), Choice(s::POLICE_FIRST), Choice(s::POLICE_SECOND), Choice(s::SEARCH_EDGE), Choice(s::SIREN), Choice(s::KNOWN_CAR),
                Choice(s::STARS),
            ]),
            Page::LightHealth => ("Health", Page::Light, "Low health, healing, adrenaline, drugs, a flashbang, a stun gun, no air, death.", &[
                Choice(s::WEAK_LIGHT), Choice(s::WEAK_COLOUR), Choice(s::HEALED), Choice(s::ADRENALINE), Choice(s::JOINT), Choice(s::COCAINE),
                Choice(s::FLASHBANG_LIGHT), Choice(s::STUN_COLOUR), Choice(s::AIR_LIGHT), Choice(s::DEATH),
            ]),
            Page::LightStory => ("Hits, story, Focus", Page::Light, "Somebody downed or killed, relationships, the criminal profile, Jason and Lucia, Focus.", &[
                Choice(s::DOWNED), Choice(s::KILLED), Choice(s::LOVE_UP), Choice(s::LOVE_DOWN), Open(Page::LightProfile), Choice(s::JASON), Choice(s::LUCIA),
                Choice(s::STAYS), Choice(s::FOCUS_COLOUR),
            ]),
            Page::LightProfile => ("Criminal profile", Page::LightStory, "A flash as your criminal profile rises or falls.", &[
                Choice(s::UP_DOWN), Choice(s::PROFILE_UP), Choice(s::PROFILE_DOWN), Choice(s::EACH_PROFILE), Choice(s::PROFESSIONAL),
                Choice(s::HARDENED), Choice(s::VIOLENT), Choice(s::PSYCHO), Choice(s::IRREDEEMABLE),
            ]),
            Page::LightWorld => ("Flashlight, fire, water, weather", Page::Light, "The flashlight, a Molotov, diving, holding hands, lightning and storms.", &[
                Choice(s::TORCH_LIGHT), Choice(s::TORCH_COLOUR), Choice(s::DETECTOR_LIGHT), Choice(s::MOLOTOV_LIGHT), Choice(s::MOLOTOV_COLOUR),
                Choice(s::WATER_LIGHT), Choice(s::WATER_COLOUR), Choice(s::WATER_DEPTH), Choice(s::HANDS_LIGHT), Choice(s::BOLT), Choice(s::STORM_DARK),
            ]),
            Page::LightPriority => ("Priority", Page::More(&Page::Light), "Which effect the bar shows when several are active.", &[
                Choice(s::PLACE_1), Choice(s::PLACE_2), Choice(s::PLACE_3), Choice(s::PLACE_4), Choice(s::PLACE_5), Choice(s::PLACE_6),
                Choice(s::PLACE_7), Choice(s::PLACE_8), Choice(s::PLACE_9), Choice(s::PLACE_10), Choice(s::PLACE_11), Choice(s::PLACE_12),
                Choice(s::PLACE_13), Choice(s::PLACE_14), Choice(s::PLACE_15),
            ]),
            Page::LightOwn => ("Own colours", Page::More(&Page::Light), "Custom 1 to custom 4, the last ones of every list of colours. The bar shows them live.", &[
                Choice(s::OWN_COLOUR), Choice(s::OWN_HUE), Choice(s::OWN_SATURATION), Choice(s::OWN_BRIGHTNESS), Choice(s::OWN_TOUCH),
            ]),

            Page::Menu => ("Settings", Page::Main, "Presets, profiles, this menu, its keys, the touchpad, updates, reset.", &[
                Open(Page::Presets), Open(Page::Look), Choice(s::MENU_SLOW), Row::Key, Row::Pad, Open(Page::Touchpad), Choice(s::CHECK_UPDATES), Row::Reset,
            ]),
            Page::Look => ("Look", Page::Menu, "The letters, the size, the place and the picture of this menu.", &[
                Choice(s::FONT), Choice(s::SIZE), Choice(s::PLACE), Choice(s::OPACITY), Choice(s::PICTURE),
            ]),
            // What applies to the triggers, the haptics and the light bar at once.
            Page::Presets => ("Presets", Page::Menu, "One choice for all of it: what you feel and see, how strong, and your own settings as files.", &[
                Row::Group(presets::PRESET), Choice(s::OVERALL), Open(Page::Profiles),
            ]),
            Page::Touchpad => ("Touchpad", Page::Menu, "What a swipe over the touchpad presses, and the phone and the map under your finger.", &[
                Choice(s::SWIPE_UP), Choice(s::SWIPE_DOWN), Choice(s::SWIPE_LEFT), Choice(s::SWIPE_RIGHT), Choice(s::SWIPE_FAR), Choice(s::SWIPE_FELT),
                Choice(s::PHONE_FINGER), Choice(s::MAP_FINGER), Choice(s::MAP_PINCH), Choice(s::MAP_GLIDE),
            ]),
            Page::Profiles => ("Profiles", Page::Presets, "All your settings as files: save, load and share them.", &[Row::SaveProfile]),

            // The help text of its row lists its groups ([`Menu::label`]).
            Page::More(of) => (MORE, *of, "", &[]),

            Page::Berserk => ("Berserk", Page::Menu, "The options of the mod Berserk.", &[]),
            Page::NewDefaults => ("New default settings", Page::Main, "", &[Row::UseDefaults, Row::KeepSettings]),
        }
    }

    /// The further options of this page, in groups with a name. They have a page of their own ([`Page::More`]).
    fn more(self) -> &'static [(&'static str, &'static [Row])] {
        use Row::{Choice, Open};
        match self {
            Page::Weapons => &[
                ("Each kind of gun", &[Choice(s::PISTOL_STORY), Choice(s::AUTO_STORY), Choice(s::SHOTGUN_STORY), Choice(s::SNIPER_STORY), Choice(s::SCOPE_HEART), Choice(s::LAUNCHER_STORY)]),
                ("While you aim", &[Choice(s::AIM_JERK), Choice(s::BARREL)]),
                ("Magazine and silencer", &[Choice(s::MAGAZINE_END), Choice(s::EMPTY), Choice(s::RELOAD), Choice(s::SOFT_SHOTS)]),
                ("Hits and your state", &[Choice(s::HIT_TICKS), Choice(s::WEAK_HANDS), Choice(s::ADRENALINE_TRIGGERS)]),
                ("Grenades and bombs", &[Choice(s::GRENADE), Choice(s::STICKY)]),
            ],
            Page::Cars => &[
                ("Tyres and crashes", &[Choice(s::EDGE), Choice(s::BURNOUT), Choice(s::FLAT_TYRE), Choice(s::CRASH_JOLT)]),
                ("Engine and gears", &[Choice(s::REV_GEARS), Choice(s::REV_LIMIT), Choice(s::LIMIT), Choice(s::GEAR_BRAKE), Choice(s::NITRO), Choice(s::COUGH)]),
                ("Pedals", &[Choice(s::PEDAL_REST), Choice(s::HANDBRAKE), Choice(s::AIR_BRAKES), Choice(s::REFUEL)]),
            ],
            Page::Bikes => &[
                // The edge of the grip, wheelspin and the engine on R2 are one option each for cars and motorcycles, with a row on the pages of both.
                ("On the road", &[Choice(s::EDGE), Choice(s::BURNOUT), Choice(s::BIKE_LIFTS)]),
                ("Engine and gears", &[Choice(s::BIKE_IDLE), Choice(s::REV_GEARS), Choice(s::BIKE_REV_LIMIT), Choice(s::BIKE_GEAR_BRAKE)]),
            ],
            Page::Aircraft => &[
                ("Both", &[Choice(s::AIR_START), Choice(s::PLANE_LOAD)]),
                ("Planes", &[Choice(s::PLANE_ENGINE), Choice(s::PLANE_SPOOL), Choice(s::PLANE_WHEELS), Choice(s::PLANE_STALL)]),
                ("Helicopters", &[Choice(s::HELI_ROTOR), Choice(s::HELI_SHUDDER), Choice(s::HELI_SKIDS), Choice(s::HELI_LOST)]),
                ("Parachute", &[Choice(s::CHUTE_JOLT)]),
            ],

            Page::Haptics => &[
                ("Several at once", &[Choice(s::HAPTICS_BALANCE), Choice(s::HAPTICS_PRIORITY), Open(Page::HapticPriority)]),
                ("Output", &[Choice(s::HAPTICS_STRAIGHT)]),
            ],
            Page::HapticWeapons => &[
                ("Recoil, fights, explosions", &[
                    Choice(s::HAPTICS_PUNCH), Choice(s::HAPTICS_FIGHTS), Choice(s::HAPTICS_THROWS), Choice(s::EXPLOSIONS_FROM), Choice(s::HAPTICS_FLASHBANG),
                ]),
                ("Gunshots, by kind", &[
                    Choice(s::HAPTICS_SHOTS_EACH), Choice(s::HAPTICS_SHOTS_PISTOLS), Choice(s::HAPTICS_SHOTS_REVOLVERS), Choice(s::HAPTICS_SHOTS_SMGS),
                    Choice(s::HAPTICS_SHOTS_RIFLES), Choice(s::HAPTICS_SHOTS_MACHINE_GUNS), Choice(s::HAPTICS_SHOTS_SHOTGUNS), Choice(s::HAPTICS_SHOTS_SNIPERS),
                    Choice(s::HAPTICS_SHOTS_LAUNCHERS),
                ]),
            ],
            Page::HapticVehicles => &[
                ("Engine", &[
                    // The coughing engine on R2, which the one in the grips needs, has a row here too.
                    Choice(s::HAPTICS_ENGINE_UNTIL), Choice(s::HAPTICS_ENGINE_CLOSE), Choice(s::HAPTICS_START), Choice(s::HAPTICS_EXHAUST), Choice(s::HAPTICS_NITRO),
                    Choice(s::HAPTICS_ROAR), Choice(s::COUGH), Choice(s::HAPTICS_COUGH),
                ]),
                ("Road and tyres", &[Choice(s::HAPTICS_HABIT), Choice(s::HAPTICS_DRIFT), Choice(s::HAPTICS_GROUND), Choice(s::HAPTICS_TYRES)]),
                ("Seat, crashes, fuel, bicycle", &[Choice(s::HAPTICS_SEAT), Choice(s::HAPTICS_SCRAPING), Choice(s::HAPTICS_FUEL), Choice(s::HAPTICS_BICYCLE)]),
            ],

            Page::Light => &[("Colours", &[Open(Page::LightOwn)]), ("Several at once", &[Open(Page::LightPriority)])],
            Page::LightDriving => &[
                ("Engine and signals", &[Choice(s::LOW_LEVEL), Choice(s::GAUGES), Choice(s::SIGNAL_LIGHT), Choice(s::FLASHED_AT), Choice(s::SINK_LIGHT)]),
                ("Small lights", &[Choice(s::FUEL_LIGHTS), Choice(s::FUEL_FILLS), Choice(s::LOADING_LIGHT)]),
            ],
            _ => &[],
        }
    }

    /// The rows of this page, whatever is on: its main options and the row that opens the others; or those others, below the names of their groups.
    fn rows(self) -> Vec<Row> {
        if let Page::More(of) = self {
            return of.more().iter().flat_map(|(name, rows)| [Row::Head(name)].into_iter().chain(rows.iter().copied())).collect();
        }
        let mut rows = self.table().3.to_vec();
        rows.extend(self.door().map(Row::Open));
        rows
    }

    /// The page with the further options of this one, if there are any.
    fn door(self) -> Option<Page> {
        static WITH: [Page; 9] = [
            Page::Weapons, Page::Cars, Page::Bikes, Page::Aircraft, Page::Haptics, Page::HapticWeapons, Page::HapticVehicles, Page::Light, Page::LightDriving,
        ];
        WITH.iter().find(|&&page| page == self).map(Page::More)
    }

    /// The parent page.
    fn up(self) -> Page {
        self.table().1
    }

    /// The section that this page belongs to: a page that a row of the main page opens. The question about the new defaults
    /// is in none and returns itself.
    fn section(self) -> Page {
        let mut page = self;
        while page.up() != Page::Main {
            page = page.up();
        }
        page
    }

    /// Whether each row of this page has its help text below its label, and not only the selected one below the rows: pages with
    /// few rows that matter for all others.
    fn explains(self) -> bool {
        matches!(self, Page::Presets | Page::NewDefaults)
    }

    /// The names of the pages above this one, from its section on.
    fn path(self) -> String {
        let (mut names, mut page) = (Vec::new(), self.up());
        while page != Page::Main {
            names.insert(0, tr(page.table().0));
            page = page.up();
        }
        names.join(" / ")
    }

    /// The picture on the wall at the left, for each section another one.
    fn scene(self) -> &'static str {
        let section = self.section();
        crate::art::SCENES[sections().position(|of| of == section).unwrap_or(crate::art::SCENES.len() - 1)]
    }
}

/// The last row of the menu's own settings, while Berserk is present.
const ITS_ROW: Row = Row::Open(Page::Berserk);
/// Interval at which Berserk's list is requested again while it is displayed, as its keys and its ini change it too.
const AGAIN: Duration = Duration::from_millis(500);

/// A marked option counts as seen after being selected for this long.
const READ: Duration = Duration::from_millis(1000);
/// Delay between a change and saving it, since the menu may stay open while the player is driving.
const KEPT: Duration = Duration::from_millis(2000);
/// How long the key that has closed the menu is kept from the title at most.
const SHUT: Duration = Duration::from_secs(2);
/// Time without input after which a swipe keeps its previous assignment.
const WAITS: Duration = Duration::from_millis(5000);
/// The greatest width of a profile's name, in units of its height ([`lang::width`]); the rest is left out.
const NAME: f32 = 18.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Do {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    Default,
    Toggle,
    /// To the previous section (-1) or the next one (1).
    Section(i32),
    /// The menu's slow motion on or off.
    Slow,
}

/// A swipe waiting for the input to assign: one or several pad buttons pressed together, or a key.
#[derive(Clone, Copy)]
struct Listen {
    /// The option of this swipe.
    i: usize,
    since: Instant,
    /// The press that started the wait has been released.
    ready: bool,
    /// The buttons that were pressed together, and those that were added last.
    held: u32,
    last: u32,
}

struct Menu {
    open: bool,
    page: Page,
    sel: usize,
    top: usize,
    dirty: bool,
    /// Time of the first unsaved change, while the menu is open.
    dirty_at: Option<Instant>,
    problem: Option<Problem>,
    /// The message below the list until the next press, and the options that it names, or another name in it.
    said: &'static str,
    said_of: Vec<usize>,
    said_name: String,
    /// The value that a row has instead of its own until the next press.
    tells: Option<(Row, &'static str)>,
    /// The profiles, and the name of the next one, as of the last time that their page was opened or used.
    profiles: Vec<Profile>,
    next_profile: Option<String>,
    /// The options that the selected option has disabled, with their previous values: restored when it is disabled
    /// again, so that stepping through its values does not change the others.
    lent: Option<(usize, settings::Off)>,
    /// Reset was pressed once; the next press performs it.
    sure: bool,
    /// The unsaved order of the light bar or the haptics, as displayed on its page; None: no unsaved change.
    draft: Option<settings::Order>,
    listen: Option<Listen>,
    /// A held pad direction, and the time of its next repeat.
    repeat: Option<(u32, Instant)>,
    /// A held arrow key, like `repeat`; None if ViceHook reports the repeats itself.
    key_repeat: Option<(u32, Instant)>,
    /// L1 or R1 has been pressed, and when: a tap changes the section.
    tap: Option<(u32, Instant)>,
    /// The key of the title's pause menu that has closed this one, and when: it is kept from the title until it is released.
    shut: Option<(u32, Instant)>,
    /// Frames of the script with the menu closed.
    frames: u32,
    /// The selected option, the time of its selection, and whether it was changed since.
    on: Option<(usize, Instant, bool)>,
    /// Marked options seen since the start of the game: their help text names the new default, and their row keeps the
    /// space of the mark, so that it does not move.
    noted: [bool; CHOICES.len()],
    /// Options that were on the screen since the start of the game: the rows of the pages above them are no longer marked
    /// because of them.
    drawn: [bool; CHOICES.len()],
    /// Berserk's list, and when it was requested; whether its page is to be opened; the values to be chosen there.
    /// Berserk is queried in [`frame`] only.
    its: Vec<Line>,
    its_at: Option<Instant>,
    its_wanted: bool,
    its_asks: Vec<(String, String)>,
    /// The width of the values' column ([`Menu::column`]), and the rows, the language and the font that it was measured for.
    column: (Vec<Row>, (u8, Option<usize>), f32),
}

static MENU: Mutex<Menu> = Mutex::new(CLOSED);
/// The menu before it is opened for the first time.
const CLOSED: Menu = Menu {
    open: false,
    page: Page::Main,
    sel: 0,
    top: 0,
    dirty: false,
    dirty_at: None,
    problem: None,
    said: "",
    said_of: Vec::new(),
    said_name: String::new(),
    tells: None,
    profiles: Vec::new(),
    next_profile: None,
    lent: None,
    sure: false,
    draft: None,
    listen: None,
    repeat: None,
    key_repeat: None,
    tap: None,
    shut: None,
    frames: 0,
    on: None,
    noted: [false; CHOICES.len()],
    drawn: [false; CHOICES.len()],
    its: Vec::new(),
    its_at: None,
    its_wanted: false,
    its_asks: Vec::new(),
    column: (Vec::new(), (0, None), 0.0),
};

/// The sections, in the order of the rows of the main page.
fn sections() -> impl Iterator<Item = Page> {
    Page::Main.table().3.iter().filter_map(|row| if let Row::Open(page) = row { Some(*page) } else { None })
}

impl Menu {
    /// The rows of the current page.
    fn rows(&self) -> Vec<Row> {
        self.rows_of(self.page)
    }

    /// The rows of `page` that are shown now. An option below the one that it depends on is there only while it has an effect.
    fn rows_of(&self, page: Page) -> Vec<Row> {
        let all = page.rows();
        let idle = |row: &Row| matches!(*row, Row::Choice(i) if settings::needs(i).is_some() && settings::under(i).is_some_and(|other| all.contains(&Row::Choice(other))));
        let mut rows: Vec<Row> = all.iter().copied().filter(|row| !idle(row)).collect();
        match page {
            Page::Menu => rows.extend(crate::fire::lends().map(|_| ITS_ROW)),
            Page::Haptics if crate::haptics::measure::ON => {
                rows.push(Row::Measure);
            }
            Page::Berserk => rows.extend((0..self.its.len()).map(Row::Its)),
            Page::Profiles => _ = rows.splice(0..0, (0..self.profiles.len()).map(Row::Profile)),
            _ => {}
        }
        rows
    }

    /// Whether a section is selected, and not a row of its page.
    fn chooses(&self) -> bool {
        self.page == Page::Main
    }

    /// The page whose rows are on the screen: the current one, or that of the selected section.
    fn seen(&self) -> Page {
        if self.chooses() { sections().nth(self.sel).unwrap_or(Page::Triggers) } else { self.page }
    }

    fn go(&mut self, page: Page) {
        self.draft = None;
        let from = std::mem::replace(&mut self.page, page);
        self.top = 0;
        if page == Page::Profiles {
            self.look();
        }
        // A direction still held from opening the page does not count as a press on its first row.
        (self.repeat, self.key_repeat) = (None, None);
        // After returning to a page: the row of the subpage that was left. Otherwise the first one that is no heading.
        let rows = self.rows();
        let first = || rows.iter().position(|&r| !self.heads(r));
        self.sel = rows.iter().position(|&r| r == Row::Open(from)).or_else(first).unwrap_or(0);
    }

    /// Goes to the section `by` places further, round the end of the list: to its page, or only to its name while the sections
    /// are being chosen from.
    fn turn(&mut self, by: i32) {
        let all: Vec<Page> = sections().collect();
        let Some(at) = all.iter().position(|&page| page == self.seen().section()) else { return };
        let to = (at as i32 + by).rem_euclid(all.len() as i32) as usize;
        if self.chooses() { self.sel = to } else { self.go(all[to]) }
    }

    /// Berserk page: applies the selections and refreshes the list. If absent or empty, returns to the main page.
    fn its(&mut self, now: Instant) {
        let asks = std::mem::take(&mut self.its_asks);
        let chose = !asks.is_empty();
        for (name, value) in asks {
            let took = berserk::choose(&name, &value);
            tracing::info!("berserk: {name} = {value}{}", if took { "" } else { ", which it does not take" });
        }
        let wanted = std::mem::take(&mut self.its_wanted) && self.open;
        let here = self.open && self.page == Page::Berserk;
        if !wanted && !(here && (chose || self.its_at.is_none_or(|at| now.saturating_duration_since(at) >= AGAIN))) {
            return;
        }
        // One option may appear or disappear with another one: the selection stays on the current option.
        let on = if here { self.its.get(self.sel).and_then(Line::name).map(str::to_owned) } else { None };
        (self.its, self.its_at) = (berserk::list().unwrap_or_default(), Some(now));
        if wanted {
            tracing::info!("berserk: its page, {} lines", self.its.len());
        }
        match (self.its.is_empty(), here) {
            (true, true) => self.go(Page::Menu),
            (true, false) => {}
            (false, false) => self.go(Page::Berserk),
            (false, true) => {
                let of = |is: &dyn Fn(&Line) -> bool| self.its.iter().position(is);
                self.sel = of(&|l| on.is_some() && l.name() == on.as_deref()).or_else(|| of(&|l| l.name().is_some())).unwrap_or(0);
            }
        }
    }

    /// Opens the menu on the page on which it was closed, or on the question about the new defaults.
    fn open(&mut self) {
        self.open = true;
        self.tells = None;
        if settings::ask() {
            self.dirty = true;
            self.go(Page::NewDefaults);
            self.say("", &[]);
        } else if self.page == Page::NewDefaults {
            self.go(Page::Main);
        } else if self.page == Page::Profiles {
            self.look();
        }
    }

    fn close(&mut self) {
        self.open = false;
        self.draft = None;
        self.listen = None;
        (self.repeat, self.key_repeat, self.tap) = (None, None, None);
        settings::pick(None);
        self.land(Instant::now());
        if std::mem::take(&mut self.dirty) {
            settings::save();
        }
    }

    fn act(&mut self, what: Do) {
        if what == Do::Toggle {
            if !self.open && !native::overlay() { return }
            if self.open { self.close() } else { self.open() }
            return;
        }
        if !self.open {
            return;
        }
        if what == Do::Slow {
            self.say(if settings::switch_menu_speed() { "Slow motion: on." } else { "Slow motion: off." }, &[]);
            self.dirty = true;
            return;
        }
        crate::swipe::again();
        let told = self.said == TWICE;
        self.say("", &[]);
        let sure = std::mem::take(&mut self.sure);
        let tells = self.tells.take();
        let lent = self.lent.take();
        let rows = self.rows();
        self.sel = self.sel.min(rows.len() - 1);
        let by = if what == Do::Left { -1 } else { 1 };
        // No change of an option that has no effect.
        if matches!(what, Do::Left | Do::Right | Do::Ok | Do::Default)
            && let Some(other) = rows[self.sel].option().and_then(settings::needs)
        {
            self.say(NEEDS, &[other]);
            self.land(Instant::now());
            return;
        }
        if let (Do::Left | Do::Right | Do::Ok | Do::Default, Row::Choice(i)) = (what, rows[self.sel])
            && let Some(place) = settings::place(i)
        {
            self.order(place, i, what, told);
            self.touched(rows[self.sel]);
            return;
        }
        if let (Do::Ok | Do::Default, Row::Profile(n)) = (what, rows[self.sel]) {
            self.profile(n, what, tells);
            return;
        }
        match what {
            Do::Up | Do::Down => {
                let by = if what == Do::Up { rows.len() - 1 } else { 1 };
                // Skips the headings.
                let next = (1..=rows.len()).map(|n| (self.sel + n * by) % rows.len()).find(|&i| !self.heads(rows[i]));
                self.sel = next.unwrap_or(self.sel);
            }
            Do::Section(by) => self.turn(by),
            Do::Slow => {}
            Do::Back if self.chooses() => self.close(),
            Do::Back => self.go(self.page.up()),
            Do::Default => {
                self.say("Back to the default.", &[]);
                let changed = match rows[self.sel] {
                    Row::Choice(i) => {
                        let (changed, off) = settings::to_default(i);
                        self.others(i, off, lent) || changed
                    }
                    Row::Group(g) => presets::GROUPS[g].to_default(),
                    Row::Key => inputs::set_key(inputs::defaults().0),
                    Row::Pad => inputs::set_pad(inputs::defaults().1),
                    _ => {
                        self.say("", &[]);
                        return;
                    }
                };
                self.dirty |= changed;
                self.touched(rows[self.sel]);
            }
            Do::Left | Do::Right | Do::Ok => match rows[self.sel] {
                Row::Choice(i) if what == Do::Ok && settings::swipe_of(i).is_some() => {
                    self.listen = Some(Listen { i, since: Instant::now(), ready: false, held: 0, last: 0 });
                    (self.repeat, self.key_repeat) = (None, None);
                    self.say(PRESS_IT, &[]);
                }
                Row::Choice(i) => {
                    let off = settings::step(i, by);
                    self.others(i, off, lent);
                    if i == settings::HAPTICS_STYLE {
                        crate::haptics::recoil::sample();
                    }
                    self.dirty = true;
                    self.touched(rows[self.sel]);
                }
                Row::Group(g) => {
                    presets::GROUPS[g].step(by);
                    self.dirty = true;
                }
                Row::Key | Row::Pad => {
                    if rows[self.sel] == Row::Key { inputs::step_key(by) } else { inputs::step_pad(by) }
                    self.dirty = true;
                }
                ITS_ROW if what != Do::Left => self.its_wanted = true,
                Row::Open(page) if what != Do::Left => self.go(page),
                Row::Its(i) => {
                    let line = &mut self.its[i];
                    let to = line.beside(what != Do::Left).map(str::to_owned);
                    if let (Some(to), Line::Option { name, now, .. }) = (to, line) {
                        now.clone_from(&to);
                        self.its_asks.retain(|a| a.0 != *name);
                        self.its_asks.push((name.clone(), to));
                    }
                }
                Row::Measure if what == Do::Ok => {
                    crate::haptics::measure::ask();
                    self.said = "Tones and clicks for a minute. Hold the controller as you always do.";
                }
                Row::SaveProfile if what == Do::Ok => self.save_profile(),
                Row::UseDefaults | Row::KeepSettings if what == Do::Ok => self.answer(rows[self.sel]),
                Row::Reset if what == Do::Ok => {
                    if sure {
                        settings::reset();
                        self.dirty = true;
                        self.say("Everything is as on the first start.", &[]);
                    } else {
                        self.sure = true;
                        self.say("Press again to reset all settings of this mod.", &[]);
                    }
                }
                _ => {}
            },
            Do::Toggle => {}
        }
        self.land(Instant::now());
    }

    /// An order is edited as a whole: until confirmed, any item can be in any place, any number of times. Confirming
    /// saves it if each item occurs once, otherwise the places with the same item are reported; leaving without
    /// confirming keeps the previous order. Confirming again directly after that report (`told`) fills in the missing
    /// items. `n`: the selected place of the order `list`, which is option `i`.
    fn order(&mut self, (list, n): (usize, usize), i: usize, what: Do, told: bool) {
        let used = settings::order(list);
        let mut order = self.draft.unwrap_or(used);
        let of = CHOICES[i].choices.len() as u8;
        match what {
            Do::Left => order[n] = (order[n] + of - 1) % of,
            Do::Right => order[n] = (order[n] + 1) % of,
            Do::Default => order[n] = CHOICES[i].default,
            _ => {
                let twice = settings::twice(list, &order);
                if !twice.is_empty() && told {
                    let edited = order;
                    order = settings::complete(&edited, &used);
                    settings::set_order(list, order);
                    settings::save();
                    let put: Vec<usize> = self.rows().iter().filter_map(|r| if let Row::Choice(i) = r { Some(*i) } else { None }).filter(|&i| settings::place(i).is_some_and(|(_, n)| edited[n] != order[n])).collect();
                    self.say(PUT_IN, &put[..put.len().min(4)]);
                    self.draft = None;
                    return;
                }
                if !twice.is_empty() {
                    // Limited to the number that fits.
                    self.say(TWICE, &twice[..twice.len().min(4)]);
                    return;
                }
                if order != used {
                    settings::set_order(list, order);
                    settings::save();
                }
                self.say(SAVED, &[]);
            }
        }
        self.draft = (order != settings::order(list)).then_some(order);
    }

    fn say(&mut self, what: &'static str, of: &[usize]) {
        self.said = what;
        self.said_of = of.to_vec();
        self.said_name.clear();
    }

    /// The same with a name that is not translated.
    fn say_name(&mut self, what: &'static str, name: &str) {
        self.say(what, &[]);
        self.said_name = name.to_owned();
    }

    /// Reads the folder of the profiles.
    fn look(&mut self) {
        self.profiles = profiles::list();
        self.next_profile = profiles::next(&self.profiles);
    }

    /// Reads the folder and selects the profile `name`; if there is none, the row stays. Returns whether there is one.
    fn look_for(&mut self, name: &str) -> bool {
        self.look();
        let at = self.profiles.iter().position(|p| p.name == name);
        self.sel = at.unwrap_or(self.sel.min(self.rows().len() - 1));
        at.is_some()
    }

    /// Enter on profile `n` loads it, Delete deletes its file, both when pressed again directly afterwards: `told` is
    /// what the row said before this press.
    fn profile(&mut self, n: usize, what: Do, told: Option<(Row, &'static str)>) {
        let row = Row::Profile(n);
        let ask = if what == Do::Default { DELETE_IT } else { LOAD_IT };
        if told != Some((row, ask)) {
            self.tells = Some((row, ask));
            return;
        }
        let name = self.profiles[n].name.clone();
        let done = if what == Do::Default {
            let deleted = profiles::delete(&name);
            if deleted { self.say_name(DELETED, &short(&name)) } else { self.say(NOT_DELETED, &[]) }
            deleted
        } else {
            let keys = opened_by();
            let loaded = profiles::load(&name);
            match &loaded {
                Loaded::Yes(_) if opened_by() != keys => self.say_name(LOADED_KEYS, &opened_by()),
                Loaded::Yes(Some(kept)) => self.say_name(LOADED_KEPT, &short(kept)),
                Loaded::Yes(None) => self.say(LOADED, &[]),
                Loaded::Unreadable => self.say(UNREADABLE, &[]),
                Loaded::NotKept => self.say_name(NOT_KEPT, profiles::FOLDER),
            }
            let done = matches!(loaded, Loaded::Yes(_));
            self.dirty |= done;
            done
        };
        if self.look_for(&name) && !done {
            self.tells = Some((Row::Profile(self.sel), NO_CHANGE));
        }
    }

    /// Saves the current settings as a new profile. Its row stays selected.
    fn save_profile(&mut self) {
        self.look();
        match self.next_profile.clone() {
            Some(name) if profiles::save(&name) => {
                self.say_name(SAVED_AS, &name);
                self.look();
            }
            Some(_) => {
                self.say_name(NOT_WRITTEN, profiles::FOLDER);
                self.tells = Some((Row::SaveProfile, NOT_SAVED));
            }
            None => {
                self.say_name(NO_PLACE, &profiles::MOST.to_string());
                self.tells = Some((Row::SaveProfile, NOT_SAVED));
            }
        }
        self.sel = self.rows().len() - 1;
    }

    /// The answer to the question about the new defaults. Either way, the current settings are saved as a profile first;
    /// without this copy the new defaults are not applied, and the question stays.
    fn answer(&mut self, row: Row) {
        let kept = profiles::save(profiles::PREVIOUS);
        let new = row == Row::UseDefaults;
        if new && !kept {
            self.say_name(NOT_KEPT, profiles::FOLDER);
            self.tells = Some((row, NO_CHANGE));
            return;
        }
        settings::answer(new);
        // At once, so that the question does not come again if the game ends now.
        settings::save();
        self.dirty = false;
        self.go(Page::Main);
        self.say(if new { NOW_NEW } else if kept { NOW_SAME } else { NOW_SAME_ONLY }, &[]);
    }

    /// After a change of `i` that has disabled the options in `off`, which conflict with it: reports them. When `i`
    /// itself is disabled again, restores what it has disabled since it was selected (`lent`). Returns whether it did.
    fn others(&mut self, i: usize, off: settings::Off, lent: Option<(usize, settings::Off)>) -> bool {
        let names = |off: &settings::Off| off.iter().map(|o| o.0).collect::<Vec<_>>();
        let lent = lent.filter(|l| l.0 == i).map(|l| l.1).unwrap_or_default();
        if !off.is_empty() {
            self.say(NOT_TOGETHER, &names(&off));
            self.lent = Some((i, off));
        } else if lent.is_empty() {
        } else if settings::is_on(i) {
            self.lent = Some((i, lent));
        } else {
            settings::give_back(&lent);
            self.say(ON_AGAIN, &names(&lent));
            return true;
        }
        false
    }

    /// Pad input while a swipe waits: `held` contains the buttons that are down now or were pressed since the last
    /// frame. The assignment is complete when all of them are released.
    fn hear(&mut self, held: u32, now: Instant) {
        let Some(l) = &mut self.listen else { return };
        if !l.ready {
            l.ready = held == 0;
            return;
        }
        let new = held & !l.held;
        if new != 0 {
            (l.held, l.last) = (l.held | new, new);
        }
        if held != 0 {
            return;
        }
        if l.held != 0 {
            let name = crate::swipe::name_of(l.held, l.last);
            self.heard(&name);
        } else if now.saturating_duration_since(l.since) >= WAITS {
            self.heard("");
        }
    }

    /// Assigns the input with this name to the waiting swipe; with an unknown name, the assignment stays unchanged.
    fn heard(&mut self, name: &str) {
        let Some(l) = self.listen.take() else { return };
        self.say("", &[]);
        if settings::set_swipe(l.i, name) {
            self.dirty = true;
            self.touched(Row::Choice(l.i));
        }
    }

    /// Tracks the selected option. A marked option keeps its mark while it is selected; after it was seen or changed,
    /// leaving it removes the mark, which is stored in the ini.
    fn land(&mut self, now: Instant) {
        let on = match self.rows().get(self.sel) {
            Some(&Row::Choice(i)) if self.open => Some(i),
            _ => None,
        };
        if self.on.map(|on| on.0) == on {
            return;
        }
        if let Some((i, since, changed)) = self.on
            && (changed || now.saturating_duration_since(since) >= READ)
            && settings::see(i)
        {
            self.noted[i] = true;
            self.dirty = true;
        }
        self.on = on.map(|i| (i, now, false));
    }

    /// The selected row was changed. If rows above it have appeared or disappeared, it stays selected and in its place on the
    /// screen.
    fn touched(&mut self, row: Row) {
        let at = self.rows().iter().position(|&r| r == row).unwrap_or(self.sel);
        self.top = (self.top + at).saturating_sub(self.sel);
        self.sel = at;
        self.land(Instant::now());
        if let Some(on) = &mut self.on {
            on.2 = true;
        }
    }

    /// A row's mark: that of an option until it is seen; that of a page while an option there or on its subpages has one
    /// and was not on the screen yet. Rows that are hidden there do not count.
    fn mark(&self, row: Row) -> Option<Mark> {
        match row {
            Row::Choice(i) => settings::mark(i),
            Row::Open(page) => self.rows_of(page)
                .into_iter()
                .filter(|r| !matches!(r, Row::Choice(i) if self.drawn[*i]))
                .filter_map(|r| self.mark(r))
                .min_by_key(|&m| m != Mark::New),
            _ => None,
        }
    }

    /// The option of which the light bar shows the colour: the selected one, and on the page of the own colours always the one that is
    /// changed there. None for an option that has no effect now.
    fn picks(&self) -> Option<usize> {
        if !self.open {
            return None;
        }
        let i = if self.page == Page::LightOwn {
            s::OWN_COLOUR
        } else {
            self.rows().get(self.sel).and_then(|row| if let Row::Choice(i) = *row { Some(i) } else { None })?
        };
        settings::needs(i).is_none().then_some(i)
    }

    /// On the page of the own colours a finger that slides over the touchpad mixes the selected one. `point`: queries its position.
    fn mixes(&mut self, point: impl FnOnce() -> Option<[f32; 2]>) {
        if self.open && self.page == Page::LightOwn && self.listen.is_none() && settings::own_touch() && let Some(at) = point() && settings::own_at(at) {
            self.dirty = true;
        }
    }

    /// A heading, which cannot be selected.
    fn heads(&self, row: Row) -> bool {
        match row {
            Row::Head(_) => true,
            Row::Its(i) => self.its.get(i).is_some_and(|l| l.name().is_none()),
            _ => false,
        }
    }

    /// Pad input: presses, and the repeats of a held direction.
    fn pad(&mut self, pressed: u32, held: u32, now: Instant) {
        // Options closes the menu instead of opening the title's pause menu, unless it is part of the combination.
        let (hold, press) = inputs::pad().1;
        if pressed & pad::TOGGLE != 0 || self.open && pressed & pad::OPTIONS & !(hold | press) != 0 {
            self.act(Do::Toggle);
            return;
        }
        const WHAT: [(u32, Do); 8] = [
            (pad::UP, Do::Up),
            (pad::DOWN, Do::Down),
            (pad::LEFT, Do::Left),
            (pad::RIGHT, Do::Right),
            (pad::A, Do::Ok),
            (pad::B, Do::Back),
            (pad::X, Do::Default),
            (pad::Y, Do::Slow),
        ];
        for (bit, what) in WHAT {
            if pressed & bit != 0 {
                if !matches!(what, Do::Ok | Do::Back | Do::Default | Do::Slow) {
                    self.repeat = Some((bit, now + Duration::from_millis(400)));
                }
                self.act(what);
            }
        }
        self.tapped(pressed, held, now);
        if let Some((bit, at)) = self.repeat {
            if held & bit == 0 || !self.open {
                self.repeat = None;
            } else if now >= at {
                self.repeat = Some((bit, now + Duration::from_millis(90)));
                self.again(WHAT.iter().find(|w| w.0 == bit).map_or(Do::Up, |w| w.1));
            }
        }
    }

    /// L1 and R1 change the section when they are released, if nothing else was pressed meanwhile: while held, they can be part of
    /// the combination that closes the menu.
    fn tapped(&mut self, pressed: u32, held: u32, now: Instant) {
        const TAP: Duration = Duration::from_millis(500);
        for (bit, by) in [(pad::L1, -1), (pad::R1, 1)] {
            if pressed == bit && self.open {
                self.tap = Some((bit, now));
            }
            match self.tap {
                Some((tap, _)) if !self.open || pressed & !tap != 0 => self.tap = None,
                Some((tap, since)) if tap == bit && held & bit == 0 => {
                    self.tap = None;
                    if now.saturating_duration_since(since) < TAP {
                        self.act(Do::Section(by));
                    }
                }
                _ => {}
            }
        }
    }

    /// A repeat of a held direction: does not wrap around at the end of the list, which requires a new press.
    fn again(&mut self, what: Do) {
        let rows = self.rows();
        let last = rows.len() - 1;
        let first = rows.iter().position(|&r| !self.heads(r)).unwrap_or(0);
        if !((what == Do::Up && self.sel <= first) || (what == Do::Down && self.sel >= last)) {
            self.act(what);
        }
    }

    /// A held arrow key, handled like a pad direction: ViceHook since 0.30.0 (VISE since 0.9.8) only reports that a key
    /// went down or up. `held`: whether it is down now, as its release is not always reported (when the window lost the
    /// focus meanwhile).
    fn held_key(&mut self, now: Instant, held: impl FnOnce(u32) -> bool) {
        let Some((key, at)) = self.key_repeat else { return };
        if !self.open || !held(key) {
            self.key_repeat = None;
        } else if now >= at {
            self.key_repeat = Some((key, now + Duration::from_millis(90)));
            if let Some(what) = arrow(key) {
                self.again(what);
            }
        }
    }

    /// Label, value and help text in the menu's language, and whether the value differs from the default.
    fn label(&self, row: Row) -> (String, String, String, bool) {
        let all = |label: &str, value: String, help: &str, changed| (tr(label).to_owned(), value, tr(help).to_owned(), changed);
        // A row that acts when it is pressed: its value, or what it tells instead.
        let acts = |label: &str, value: &str, help: &str| {
            let told = self.tells.filter(|t| t.0 == row).map(|t| tr(t.1));
            (label.to_owned(), told.unwrap_or(value).to_owned(), tr(help).to_owned(), told.is_some())
        };
        match row {
            Row::Choice(i) => {
                let c = &CHOICES[i];
                let used = settings::value(i);
                if let (Some((_, n)), Some(order)) = (settings::place(i), self.draft) {
                    let v = order[n];
                    return all(c.label, shown(i, v), c.help, v != c.default || v != used);
                }
                let (v, changed) = (used, settings::changed(i));
                if self.listen.is_some_and(|l| l.i == i) {
                    return all(c.label, "\u{2026}".to_owned(), c.help, true);
                }
                if settings::needs(i).is_some() {
                    // The effective value, while the stored one is kept for later. A colour keeps its value: off is one
                    // of the colours.
                    let off = c.choices.iter().position(|&c| c == "off").filter(|_| !c.key.ends_with("_colour"));
                    return all(c.label, shown(i, off.map_or(v, |off| off as u8)), c.help, false);
                }
                all(c.label, shown(i, v), c.help, changed)
            }
            Row::Group(g) => {
                let group = &presets::GROUPS[g];
                let (name, help) = group.shown();
                all(group.label, tr(name).to_owned(), help, group.changed())
            }
            Row::Key => {
                let now = inputs::key().0;
                let changed = now != inputs::defaults().0;
                all("Menu key", or_off(now), "Any other key: in EnhancedTriggers.ini.", changed)
            }
            Row::Pad => {
                let now = inputs::pad().0;
                let changed = now != inputs::defaults().1;
                all("Menu on the pad", or_off(now), "Hold, then press. Others: in EnhancedTriggers.ini.", changed)
            }
            Row::Measure => ("TEST: measure the controller".into(), "Enter".into(), "A minute of tones and clicks. What the controller itself feels of them goes into a file for the maker.".into(), false),
            Row::Reset => all("Reset everything", tr("reset").to_owned(), "All settings of this mod back to their defaults.", false),
            // The names of profiles are not translated.
            Row::Profile(n) => match self.profiles.get(n) {
                Some(p) => acts(
                    &short(&p.name),
                    if p.in_use { tr("in use") } else { "" },
                    "Loads all settings of this profile: effects, colours, keys. What you have now is saved first, if it is not a profile yet.",
                ),
                None => Default::default(),
            },
            Row::SaveProfile => acts(
                tr("Save my settings as a profile"),
                self.next_profile.as_deref().unwrap_or_default(),
                "Saves all your settings to a file in the folder \"EnhancedTriggers profiles\". Rename, copy or share it.",
            ),
            Row::UseDefaults => acts(
                tr("Use the new defaults (recommended)"),
                "",
                "Every effect gets its new default. Haptic feedback stays on or off as it is now, and the menu settings do not change.",
            ),
            Row::KeepSettings => acts(tr("Keep my settings"), "", "Nothing changes. New options and new defaults are marked in the menu."),
            Row::Head(name) => all(name, String::new(), "", false),
            // What is on that page, by the names of its groups; and how much of it the user has changed.
            Row::Open(Page::More(of)) => {
                let help = of.more().iter().map(|(name, _)| format!("{}.", tr(name))).collect::<Vec<_>>().join(" ");
                let own = Page::More(of).rows().into_iter().filter(|&row| tuned(row)).count();
                (tr(MORE).to_owned(), if own > 0 { lang::fill(CHANGED, &[&own.to_string()]) } else { String::new() }, help, own > 0)
            }
            Row::Open(page) => {
                let (name, _, help, _) = page.table();
                all(name, String::new(), help, false)
            }
            // Provided by Berserk, not translated.
            Row::Its(i) => match self.its.get(i) {
                Some(Line::Heading(title)) => (title.clone(), String::new(), String::new(), false),
                Some(line @ Line::Option { title, help, .. }) => (title.clone(), line.shown().to_owned(), help.clone(), false),
                None => Default::default(),
            },
        }
    }
}

/// `name`, or as much of it as fits into [`NAME`].
fn short(name: &str) -> String {
    if lang::width(name) <= NAME {
        return name.to_owned();
    }
    let mut width = lang::width("\u{2026}");
    let fits = name.chars().take_while(|c| {
        width += lang::width(c.encode_utf8(&mut [0; 4]));
        width <= NAME
    });
    fits.collect::<String>().trim_end().to_owned() + "\u{2026}"
}

/// The name of a key or a combination; "off" in the menu's language.
fn or_off(name: String) -> String {
    if name.eq_ignore_ascii_case("off") { tr("off").to_owned() } else { name }
}

/// Whether an option in this row, or on the page that it opens, has a value of the user's own.
fn tuned(row: Row) -> bool {
    match row {
        Row::Choice(i) => settings::own(i),
        Row::Open(page) => page.rows().into_iter().any(tuned),
        _ => false,
    }
}

/// The input that opens the menu, for the notice at the start: the key, the pad combination, or both.
pub(crate) fn opened_by() -> String {
    let (key, pad) = (inputs::key(), inputs::pad());
    match (key.1 != 0, pad.1 != (0, 0)) {
        (true, true) => lang::fill("Menu: {} or {}", &[&key.0, &pad.0]),
        (false, false) => String::new(),
        (by_key, _) => format!("{}: {}", tr("Menu"), if by_key { key.0 } else { pad.0 }),
    }
}

/// The reason why option `i` has no effect now; None if it has one. `rows`: those of `page`, on which it is shown.
fn waits(i: usize, page: Page, rows: &[Row]) -> Option<String> {
    let other = settings::needs(i)?;
    // The switch of cars or that of motorcycles, for an option of both.
    let any = settings::whose(i).filter(|of| of.contains(&other)).unwrap_or(std::slice::from_ref(&other));
    let back = page.up().rows().first().and_then(|row| row.option()).is_some_and(|first| any.contains(&first));
    Some(match settings::needs_as(i) {
        _ if other == s::LIGHT_SHOWS => lang::fill(NEEDS_SHOWN, &[tr(CHOICES[other].label), tr(CHOICES[other].choices[0])]),
        Some(value) if other == s::HAPTICS_FEEL => lang::fill(NEEDS_FEEL, &[tr(value)]),
        Some(value) if rows.contains(&Row::Choice(other)) => lang::fill(NEEDS_AS, &[tr(value)]),
        Some(value) if back => lang::fill(NEEDS_BACK, &[tr(value)]),
        Some(value) => {
            let pages: Vec<&str> = any.iter().filter_map(|&i| own_page(Page::Main, i)).map(|page| tr(page.table().0)).collect();
            lang::fill(NEEDS_THERE, &[tr(value), &pages.join(", ")])
        }
        None => lang::fill(NEEDS, &[tr(CHOICES[other].label)]),
    })
}

/// The page with the row of option `i`, the first one if there are two: `page` or one of its subpages.
fn own_page(page: Page, i: usize) -> Option<Page> {
    let rows = page.rows();
    if rows.contains(&Row::Choice(i)) {
        return Some(page);
    }
    rows.iter().find_map(|&row| if let Row::Open(below) = row { own_page(below, i) } else { None })
}

/// The reason why the swipe of option `i`, as it is assigned, or the map or the phone under a finger has no effect in this setup.
fn in_vain(i: usize) -> Option<&'static str> {
    if i == s::LIMITER_AT {
        return (settings::needs(i).is_none() && [false, true].into_iter().any(crate::title::limited) && !crate::limiter::can_shift()).then_some(LIMITED);
    }
    let elsewhere = || crate::out::pad().0 != 0 && !pad::layer_reads(2000);
    if i == s::MAP_FINGER {
        return (settings::map_follows().is_some() && elsewhere()).then_some(NOT_STEERED);
    }
    if i == s::PHONE_FINGER {
        return (settings::phone_finger().is_some() && elsewhere()).then_some(NOT_PRESSED);
    }
    match settings::swipe(settings::swipe_of(i)?) {
        act if act.is_berserks() && !crate::fire::runs() => Some(crate::swipe::NO_BERSERK),
        Act::Pad { .. } if elsewhere() => Some(NOT_PRESSED),
        _ => None,
    }
}

/// The state of the haptics: below the help text of their switch, while it is on.
fn doing(i: usize) -> Option<&'static str> {
    if i != s::HAPTICS || !settings::haptics() {
        return None;
    }
    #[cfg(test)]
    return *tests::NOTE.lock().unwrap();
    #[cfg(not(test))]
    crate::haptics::note()
}

/// Value `v` of option `i`, in the menu's language.
fn shown(i: usize, v: u8) -> String {
    let c = &CHOICES[i];
    // An assignment that only the ini contains, as written there.
    if let Some(dir) = settings::swipe_of(i).filter(|_| usize::from(v) == c.choices.len() - 1) {
        return crate::swipe::own_name(dir);
    }
    // In some languages, "strong" has a different translation for a vibration than for a strength.
    match c.choices[usize::from(v)] {
        _ if i == s::LANGUAGE => lang::name(v),
        // The names of keys and buttons are the same in all languages.
        "weak" if c.key.ends_with("_strength") => lang::strength("strength: weak"),
        "medium" if c.key.ends_with("_strength") => lang::strength("strength: medium"),
        "strong" if c.key.ends_with("_strength") => lang::strength("strength: strong"),
        other => tr(other).to_owned(),
    }
}

fn arrow(key: u32) -> Option<Do> {
    Some(match key {
        VK_UP => Do::Up,
        VK_DOWN => Do::Down,
        VK_LEFT => Do::Left,
        VK_RIGHT => Do::Right,
        _ => return None,
    })
}

/// Key input, on the script thread. `down`: the key was already down (repeat).
pub(crate) fn key(key: u32, down: bool, up: bool) {
    let mut menu = MENU.lock().unwrap_or_else(|e| e.into_inner());
    if up {
        menu.shut = menu.shut.filter(|shut| shut.0 != key);
        return;
    }
    if menu.listen.is_some() {
        // Some versions of ViceHook also report the pad's buttons as keys; these are taken from the pad instead.
        if !down && !matches!(key, 0..=6 | 0xC3..=0xDA) {
            menu.heard(&format!("key {}", inputs::key_name(key)));
        }
        return;
    }
    if key == inputs::key().1 {
        if !down {
            device::key();
            menu.act(Do::Toggle);
        }
        return;
    }
    if menu.open && !down && crate::keys::PAUSES.contains(&(key as u16)) {
        device::key();
        menu.act(Do::Toggle);
        menu.shut = Some((key, Instant::now()));
        return;
    }
    let what = match key {
        VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => {
            menu.key_repeat = if down { None } else { Some((key, Instant::now() + Duration::from_millis(400))) };
            let Some(what) = arrow(key) else { return };
            what
        }
        VK_RETURN if !down => Do::Ok,
        VK_BACK if !down => Do::Back,
        VK_DELETE if !down => Do::Default,
        VK_Q if !down => Do::Section(-1),
        VK_E if !down => Do::Section(1),
        VK_S if !down => Do::Slow,
        _ => return,
    };
    // Only for these keys: some versions of ViceHook also report the pad's buttons as keys.
    if menu.open {
        device::key();
    }
    menu.act(what);
}

pub(crate) fn set_problem(problem: Option<Problem>) {
    MENU.lock().unwrap_or_else(|e| e.into_inner()).problem = problem;
}

/// Closes the menu when the game's pause menu opens: that suspends the script, so this menu could neither be drawn nor
/// controlled with a pad, and it would block the pad's input to the pause menu. Can be called from any thread.
pub(crate) fn close_for_pause() {
    let mut menu = match MENU.try_lock() {
        Ok(menu) => menu,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    if menu.open {
        // Saved by the script's next frame instead of on this thread, which sends the controller's reports.
        menu.open = false;
        menu.draft = None;
        menu.listen = None;
        (menu.repeat, menu.key_repeat, menu.tap) = (None, None, None);
        // Ends the selection here, so that the time of the pause does not count as reading a mark.
        menu.land(Instant::now());
        pad::set(false, inputs::pad().1);
        pad::keep_all(false);
        settings::pick(None);
        tracing::info!("menu: closed, the game is paused");
    }
}

/// Called when the mod leaves the game (a reload): saves the changes, as when the menu is closed.
pub(crate) fn leave() {
    if let Ok(mut menu) = MENU.try_lock()
    {
        menu.open = false;
        menu.land(Instant::now());
        if std::mem::take(&mut menu.dirty) {
            settings::save();
        }
    }
    settings::finishes(Duration::from_secs(2));
}

/// Runs once per frame, on the script thread.
pub(crate) fn frame(api: &Api) {
    let mut menu = MENU.lock().unwrap_or_else(|e| e.into_inner());
    // After closing for the pause menu: the changes are saved here.
    if !menu.open {
        menu.land(Instant::now());
    }
    // Menu open while the player is driving: save shortly after a change, as the game may be closed with it open.
    let now = Instant::now();
    menu.dirty_at = if menu.dirty { menu.dirty_at.or(Some(now)) } else { None };
    let kept = menu.dirty_at.is_some_and(|at| now.saturating_duration_since(at) >= KEPT);
    if (!menu.open || kept) && std::mem::take(&mut menu.dirty) {
        settings::save();
        menu.dirty_at = None;
    }
    let overlay = native::overlay() || menu.open;
    let shortcut = if overlay { inputs::pad().1 } else { (0, 0) };
    pad::set(menu.open, shortcut);
    let (pressed, held) = pad::poll(api);
    if menu.listen.is_some() {
        // While a swipe waits, the menu's own combination can be assigned like any other.
        let combo = if pressed & pad::TOGGLE != 0 { inputs::pad().1.1 } else { 0 };
        menu.hear(held | pressed & !pad::TOGGLE | combo, Instant::now());
    } else {
        menu.pad(pressed, held, Instant::now());
    }
    menu.its(Instant::now());
    menu.mixes(crate::swipe::point);
    // SAFETY: only queries the state of a key.
    menu.held_key(Instant::now(), |key| unsafe { GetAsyncKeyState(key as i32) } < 0);
    pad::set(menu.open, if overlay { inputs::pad().1 } else { (0, 0) });
    pad::keep_all(menu.listen.is_some());
    settings::pick(menu.picks());
    crate::tempo::poll(api, if menu.open { settings::menu_speed() } else { None });
    crate::tempo::measures(api);
    if menu.open {
        api.block(&crate::keys::MENU.map(i32::from));
        let draws = panel::may_draw();
        if draws {
            let view = menu.view();
            panel::draw(api, stand(menu.page), device::last(), &view);
        }
        panel::drawn(draws);
    } else {
        panel::drawn(false);
        // Its release is not reported while another window is in front.
        menu.shut = menu.shut.filter(|shut| shut.1.elapsed() < SHUT);
        if let Some((key, _)) = menu.shut {
            api.block_one(key as i32);
        }
        if overlay { menu.prepare(api); }
    }
}

/// The controller and its connection.
fn controller() -> String {
    match crate::out::pad() {
        (0, _) => tr("No DualSense found yet").to_owned(),
        (pid, bluetooth) => format!("{}, {}", crate::out::name(pid), if bluetooth { "Bluetooth" } else { "USB" }),
    }
}

/// What the player is holding, or that there is a vehicle around the player.
fn situation(now: &crate::feel::Now) -> String {
    format!("{}: {}", tr("Now"), if now.in_vehicle { tr("in a vehicle") } else { tr(crate::title::group_name(now.group)) })
}

/// The position of the menu in the window: that of the question about the new defaults is always the middle.
fn stand(page: Page) -> Stand {
    let place = if page == Page::NewDefaults { 2 } else { settings::value(s::PLACE) };
    Stand { size: settings::menu_size(), place, alpha: settings::menu_alpha() }
}

/// `text` with a capital first letter.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| lang::upper(first) + chars.as_str())
}

/// Whether the device used last has buttons for "default" and for the sections. The keyboard always has them.
fn more_keys() -> bool {
    device::last() == device::Device::Keyboard || device::more_buttons()
}

/// On the pages of a throttle or a brake: its resistance as configured, and how far the trigger is pulled.
fn graph(page: Page, now: &crate::feel::Now) -> Option<Graph> {
    let (bike, slot) = match page {
        Page::CarBrake => (false, 0),
        Page::CarGas => (false, 1),
        Page::BikeBrake => (true, 0),
        Page::BikeGas => (true, 1),
        _ => return None,
    };
    let pulled = pad::pulls_fresh(500).then(|| f32::from(pad::for_triggers().1[slot]) / 255.0);
    let force = crate::feel::pedal(now, bike, slot, settings::style(), settings::options());
    Some(Graph { force, pulled, ends: [lang::fill("{} released", &[["L2", "R2"][slot]]), tr("pressed").to_owned()] })
}

impl Menu {
    /// The items that are not in any place of the order being edited, limited to the number that fits.
    fn missing(&self) -> String {
        let list = self.rows().iter().find_map(|r| if let Row::Choice(i) = r { settings::place(*i) } else { None });
        let all = self.draft.zip(list).map(|(d, (list, _))| settings::missing(list, &d)).unwrap_or_default();
        let more = if all.len() > 3 { ", \u{2026}" } else { "" };
        all.iter().take(3).map(|e| tr(e)).collect::<Vec<_>>().join(", ") + more
    }

    /// The text below the rows with its colour, and a note after it: the reason why the selected option has no effect, its new
    /// default, or its state. `rows`: those of the current page.
    fn told(&self, row: Row, rows: &[Row]) -> ((String, Option<Tone>), Option<(String, Tone)>) {
        let why = row.option().and_then(|i| waits(i, self.page, rows));
        if !self.said.is_empty() {
            let of = self.said_of.iter().map(|&i| tr(CHOICES[i].label)).collect::<Vec<_>>().join(", ");
            let text = match self.said {
                NEEDS if why.is_some() => why.unwrap_or_default(),
                PRESS_IT => {
                    let left = self.listen.map_or(0, |l| WAITS.saturating_sub(l.since.elapsed()).as_millis().div_ceil(1000));
                    lang::fill(PRESS_IT, &[&left.to_string()])
                }
                TWICE => lang::fill(TWICE, &[&of, &self.missing()]),
                _ if !self.said_name.is_empty() => lang::fill(self.said, &[&self.said_name]),
                _ => lang::fill(self.said, &[&of]),
            };
            return ((text, Some(Tone::Warn)), None);
        }
        let note = match row {
            Row::Choice(i) if self.draft.is_some() && settings::place(i).is_some() => Some(match self.missing() {
                none if none.is_empty() => tr(NOT_YET).to_owned(),
                some => lang::fill(MISSING, &[&some]),
            }),
            Row::Choice(_) if why.is_some() => why,
            Row::Choice(i) if (self.noted[i] || settings::mark(i).is_some()) && settings::marked(i) == Some(Mark::Changed) => {
                Some(lang::fill(NEW_DEFAULT, &[&capital(&shown(i, CHOICES[i].default))]))
            }
            Row::Choice(i) if settings::rests(i).is_some() => settings::rests(i).map(|other| lang::fill(RESTS, &[tr(CHOICES[other].label)])),
            Row::Choice(i) => in_vain(i).or_else(|| doing(i)).map(|is| tr(is).to_owned()),
            Row::Group(g) if presets::GROUPS[g].keeps() => Some(tr(OWN_KEPT).to_owned()),
            Row::Group(presets::PRESET) if !settings::haptics() => Some(tr(NO_HAPTICS).to_owned()),
            _ => None,
        };
        ((self.label(row).2, None), note.map(|note| (note, Tone::Cyan)))
    }

    /// What the buttons do in this row, besides going back.
    fn does(&self, row: Row) -> Vec<(Use, String)> {
        let (ok, del) = match row {
            Row::Choice(i) if settings::needs(i).is_some() => return Vec::new(),
            Row::Choice(i) if settings::place(i).is_some() => ("save", "default"),
            Row::Choice(i) if settings::swipe_of(i).is_some() => ("any button", "default"),
            Row::Choice(_) | Row::Group(_) | Row::Key | Row::Pad => ("change", "default"),
            // Berserk does not report its defaults.
            Row::Its(_) => ("change", ""),
            Row::Profile(_) => ("load", "delete"),
            Row::SaveProfile => ("save", ""),
            Row::Open(_) => ("open", ""),
            Row::Reset => ("reset", ""),
            _ => ("choose", ""),
        };
        let mut does = vec![(Use::Ok, capital(tr(ok)))];
        if !del.is_empty() && more_keys() {
            does.push((Use::Default, capital(tr(del))));
        }
        does
    }

    /// A row as the panel shows it. `rows`: all rows of its page.
    fn line(&self, row: Row, rows: &[Row]) -> panel::Line {
        let (label, value, help, changed) = self.label(row);
        // The same item is in another place of the order too; and an option below its switch.
        let again = |i: usize| self.draft.is_some_and(|d| settings::place(i).is_some_and(|(_, n)| settings::again(&d, n)));
        let below = |i: usize| settings::under(i).is_some_and(|switch| rows.contains(&Row::Choice(switch)));
        let kind = match row {
            Row::Open(_) => Kind::Opens,
            _ if self.heads(row) => Kind::Heading,
            Row::Choice(i) if again(i) => Kind::Clash,
            Row::Choice(i) if below(i) => Kind::Inset,
            Row::Choice(_) | Row::Group(_) | Row::Key | Row::Pad | Row::Its(_) => Kind::Choice,
            _ => Kind::Plain,
        };
        let sample = |rgb: [u8; 3]| match crate::light::on_screen(rgb) {
            _ if rgb == [0; 3] => Sample::Frame,
            [r, g, b] => Sample::Colour(u32::from_be_bytes([0, r, g, b])),
        };
        panel::Line {
            label,
            note: if matches!(row, Row::Choice(s::FUEL_LIGHTS | s::FUEL_FILLS)) { tr("work in progress").to_owned() } else { String::new() },
            star: self.mark(row).map(|m| if m == Mark::New { Star::New } else { Star::Changed }),
            under: if self.seen().explains() { help } else { String::new() },
            value: capital(&value),
            kind,
            changed,
            asleep: row.option().and_then(settings::needs).is_some(),
            scale: match row {
                Row::Choice(i) if self.draft.is_none() => settings::scale(i),
                Row::Group(g) => presets::GROUPS[g].level(),
                _ => None,
            },
            sample: if let Row::Choice(i) = row { settings::colour_of(i).map(sample) } else { None },
        }
    }

    /// The width of the values' column on a page with these rows: that of the widest value which they can have, within limits. It
    /// does not change with the values.
    fn column(&mut self, rows: &[Row]) -> f32 {
        const LIMITS: (f32, f32) = (142.0, 236.0);
        /// For the places of an order: the names of effects are long, and the labels short.
        const ORDER: f32 = 280.0;
        /// The size of a value, and the room of the sample beside a colour.
        const TEXT: f32 = 24.0;
        const SAMPLE: f32 = 34.0;
        let letters = (settings::value(s::LANGUAGE), crate::art::rows_there());
        if (self.column.0.as_slice(), self.column.1) == (rows, letters) {
            return self.column.2;
        }
        let wide = |text: &str| panel::wide(&capital(text)) * TEXT;
        let most = |all: &mut dyn Iterator<Item = f32>| all.fold(0.0, f32::max);
        let widest = |row: &Row| match *row {
            Row::Choice(i) if settings::place(i).is_some() => ORDER,
            Row::Choice(i) => {
                let c = &CHOICES[i];
                // Numbers are narrower than the least width.
                let number = |text: &str| text.trim_end_matches('%').bytes().all(|b| b.is_ascii_digit());
                let sample = if c.key.ends_with("_colour") { SAMPLE } else { 0.0 };
                most(&mut (0..c.choices.len()).filter(|&v| !number(c.choices[v])).map(|v| wide(&shown(i, v as u8)))) + sample
            }
            Row::Group(g) => most(&mut presets::GROUPS[g].names().map(|name| wide(tr(name)))),
            Row::Profile(_) | Row::SaveProfile => most(&mut [LOAD_IT, DELETE_IT, NO_CHANGE].into_iter().map(|text| wide(tr(text)))),
            Row::Its(i) => match self.its.get(i) {
                Some(Line::Option { values, .. }) => most(&mut values.iter().map(|value| wide(&value.1))),
                _ => 0.0,
            },
            _ => wide(&self.label(*row).1),
        };
        let all = most(&mut rows.iter().map(widest));
        self.column = (rows.to_vec(), letters, if all >= ORDER { ORDER } else { all.clamp(LIMITS.0, LIMITS.1) });
        self.column.2
    }

    /// Everything that the panel shows now.
    fn view(&mut self) -> View {
        let (asks, choosing) = (self.page == Page::NewDefaults, self.chooses());
        let own = self.rows();
        self.sel = self.sel.min(own.len() - 1);
        self.land(Instant::now());
        let (page, row) = (self.seen(), own[self.sel]);
        let rows = if choosing { self.rows_of(page) } else { own.clone() };
        let now = crate::now();
        let said = match self.problem {
            _ if asks => Some((QUESTION.map(|text| lang::fill(text, &[profiles::PREVIOUS])).join("|"), Tone::Dim)),
            Some(Problem::OtherBuild) => Some((tr("Not running: this is not game build 1.0.2.1,|the only one this mod knows.").to_owned(), Tone::Warn)),
            Some(Problem::Failed) => Some((tr("Not running: see EnhancedTriggers.log|next to EnhancedTriggers.asi.").to_owned(), Tone::Warn)),
            None => None,
        };
        let graph = graph(page, &now);
        let fits = if asks { rows.len() } else { panel::fits(rows.len(), said.is_some(), graph.is_some()) };
        let sel = if choosing { 0 } else { self.sel };
        // If the row above is a heading, it stays visible together with its first option.
        let from = if sel > 0 && self.heads(rows[sel - 1]) { sel - 1 } else { sel };
        self.top = self.top.clamp(sel.saturating_sub(fits - 1), from).min(rows.len() - fits);
        let there = &rows[self.top..self.top + fits];
        if self.open && !choosing {
            there.iter().for_each(|row| if let Row::Choice(i) = row { self.drawn[*i] = true });
        }
        let (help, more) = self.told(row, &own);
        let mut hints = self.does(row);
        hints.push((Use::Back, capital(tr(if choosing { "close" } else { "back" }))));
        if !asks && more_keys() {
            hints.push((Use::Sections, capital(tr("section"))));
            hints.push((Use::Slow, capital(tr("slow motion"))));
        }
        // With the rows that are folded away now, so that nothing moves when they appear.
        let folded = self.page.rows().into_iter().filter(|row| !rows.contains(row));
        let column = self.column(&rows.iter().copied().chain(folded).collect::<Vec<_>>());
        View {
            name: "Enhanced DualSense",
            sections: if asks {
                Vec::new()
            } else {
                sections().map(|of| Section { name: tr(of.table().0).to_owned(), star: self.line(Row::Open(of), &own).star }).collect()
            },
            section: sections().position(|of| of == page.section()).unwrap_or(0),
            choosing,
            status: controller(),
            light: crate::out::bar().map(|rgb| {
                let [r, g, b] = crate::light::on_screen(rgb);
                u32::from_be_bytes([0, r, g, b])
            }),
            scene: (settings::value(s::PICTURE) != 0).then(|| page.scene()),
            crumb: match page.up() {
                _ if asks => format!("Enhanced DualSense {}", env!("CARGO_PKG_VERSION")),
                Page::Main => situation(&now),
                _ => page.path(),
            },
            title: tr(page.table().0).to_owned(),
            said,
            rows: there.iter().map(|&row| self.line(row, &rows)).collect(),
            sel: (!choosing).then(|| self.sel - self.top),
            place: (rows.len() > fits && !choosing).then_some((self.sel + 1, rows.len())),
            column,
            graph,
            help: if self.page.explains() && help.1.is_none() { Default::default() } else { help },
            more,
            hints,
        }
    }

    /// While the menu is closed: has the pictures made that it opens with, and those of the sections, from time to time.
    fn prepare(&mut self, api: &Api) {
        const EVERY: u32 = 64;
        self.frames = self.frames.wrapping_add(1);
        if self.frames % EVERY == 0 {
            let view = self.view();
            panel::prepare(api, stand(self.page), &view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::tests::AT_ONCE;
    use crate::device::Device;
    use crate::panel::tests::{WINDOW, faults};

    /// A view as text: a line for each part of it and for each of its rows. After the label of a row: a word in brackets and the
    /// star; after its value: `+` changed, `~` without effect, the bars, and the sample of a colour.
    fn text_of(view: &View) -> String {
        let star = |star: Option<Star>| match star { Some(Star::New) => " *new", Some(Star::Changed) => " *changed", None => "" };
        let mut out: Vec<String> = Vec::new();
        let sections = view.sections.iter().enumerate().map(|(i, of)| {
            let name = format!("{}{}", of.name, star(of.star));
            if i != view.section { name } else if view.choosing { format!("<{name}>") } else { format!("[{name}]") }
        });
        out.push(format!("sections: {}", sections.collect::<Vec<_>>().join(" | ")));
        out.push(format!("crumb: {}", view.crumb));
        out.push(format!("title: {}", view.title));
        out.extend(view.said.iter().map(|(text, _)| format!("said: {text}")));
        for (n, row) in view.rows.iter().enumerate() {
            let mut line = if view.sel == Some(n) { "row> " } else if row.kind == Kind::Heading { "row# " } else { "row: " }.to_owned();
            line += if row.kind == Kind::Inset { "  " } else { "" };
            line += &row.label;
            line += &if row.note.is_empty() { String::new() } else { format!(" ({})", row.note) };
            line += star(row.star);
            line += &if row.value.is_empty() { String::new() } else { format!(" = {}", row.value) };
            line += if row.kind == Kind::Clash { " !" } else { "" };
            line += if row.changed { " +" } else { "" };
            line += if row.asleep { " ~" } else { "" };
            line += &row.scale.map_or(String::new(), |(lit, many)| format!(" {lit}/{many}"));
            line += &row.sample.map_or(String::new(), |sample| match sample { Sample::Colour(rgb) => format!(" {rgb:06x}"), Sample::Frame => " frame".to_owned() });
            line += if row.kind == Kind::Opens { " >" } else { "" };
            out.push(line);
            out.extend((!row.under.is_empty()).then(|| format!("under: {}", row.under)));
        }
        out.extend(view.graph.iter().map(|g| format!("graph: {:?} {:?} {}, {}", g.force, g.pulled, g.ends[0], g.ends[1])));
        out.push(format!("help: {}", view.help.0));
        out.extend(view.more.iter().map(|(text, _)| format!("more: {text}")));
        out.push(format!("keys: {}", view.hints.iter().map(|hint| hint.1.as_str()).collect::<Vec<_>>().join(", ")));
        out.extend(view.place.iter().map(|(n, of)| format!("place: {n} of {of}")));
        out.push(format!("status: {}", view.status));
        out.join("\n") + "\n"
    }

    /// What the menu shows, as text. Drawn, no text may run into another one or leave the panel; what is drawn is also written to
    /// a file for pictures of the menu.
    fn shot_of(m: &mut Menu, name: &str) -> String {
        let api = crate::vh::fake::api();
        WINDOW.set(Some((1920.0, 1080.0)));
        AT_ONCE.set(true);
        let view = m.view();
        let wrong = faults(&api, stand(m.page), Device::PlayStation, &view);
        assert!(wrong.is_empty(), "{name}: {wrong:#?}\n{}", text_of(&view));
        crate::vh::fake::DRAWN.lock().unwrap().clear();
        panel::draw(&api, stand(m.page), Device::PlayStation, &view);
        let _ = std::fs::write(format!("shot_{name}.txt"), std::mem::take(&mut *crate::vh::fake::DRAWN.lock().unwrap()).join("\n"));
        text_of(&view)
    }

    /// One frame of the script, and what the menu shows then as text. Empty while it is closed, when nothing may be drawn.
    fn shot(api: &Api) -> String {
        crate::vh::fake::DRAWN.lock().unwrap().clear();
        frame(api);
        let drawn = !crate::vh::fake::DRAWN.lock().unwrap().is_empty();
        let mut m = MENU.lock().unwrap();
        assert_eq!(drawn, m.open);
        if m.open { text_of(&m.view()) } else { String::new() }
    }

    /// All pages that rows open, each after its parent page.
    fn all_pages() -> Vec<Page> {
        let mut all = vec![Page::Main];
        for at in 0.. {
            let Some(&page) = all.get(at) else { break };
            for row in page.rows() {
                let Row::Open(to) = row else { continue };
                assert!(!all.contains(&to), "{to:?} is opened from two rows");
                all.push(to);
            }
        }
        all
    }

    /// The options of a page.
    fn options_of(page: Page) -> impl Iterator<Item = usize> {
        page.rows().into_iter().filter_map(|r| if let Row::Choice(i) = r { Some(i) } else { None })
    }

    /// The position of a row on its page while nothing is folded away.
    fn row_of(page: Page, row: Row) -> usize {
        page.rows().iter().position(|r| *r == row).unwrap()
    }

    /// The rows of a page that was just opened.
    fn rows_of(page: Page) -> Vec<Row> {
        Menu { open: true, page, ..CLOSED }.rows()
    }

    /// The page with the further options of another one.
    const fn more(of: &'static Page) -> Page {
        Page::More(of)
    }

    /// What opens the title's pause menu closes this one instead, and does nothing here while it is closed.
    #[test]
    fn the_pause_menus_keys_close_the_menu() {
        let open = |is: bool| std::mem::replace(&mut MENU.lock().unwrap().open, is);
        let shut = || MENU.lock().unwrap().shut.map(|shut| shut.0);
        for k in crate::keys::PAUSES.map(u32::from) {
            open(false);
            key(k, false, false);
            assert_eq!((open(true), shut()), (false, None));
            key(k, true, false);
            assert!(open(true), "held since before it was opened");
            key(k, false, false);
            assert_eq!((open(false), shut()), (false, Some(k)));
            key(VK_BACK, false, true);
            assert_eq!(shut(), Some(k), "kept from the game until it is released");
            key(k, false, true);
            assert_eq!(shut(), None);
        }
        // Options, unless the combination that opens the menu contains it.
        let press = |bits| MENU.lock().unwrap().pad(bits, bits, Instant::now());
        press(pad::OPTIONS);
        assert!(!open(true));
        press(pad::OPTIONS);
        assert!(!open(true));
        assert!(inputs::set_pad("Options + Down"));
        press(pad::OPTIONS);
        assert!(open(false));
        inputs::set_pad(inputs::defaults().1);
    }

    /// In a build for players no row of the menu leads to a test.
    #[test]
    fn a_build_for_players_has_no_tests() {
        settings::reset();
        let mut all = vec![Page::Main];
        let mut tests = Vec::new();
        for at in 0.. {
            let Some(&page) = all.get(at) else { break };
            for row in rows_of(page) {
                match row {
                    Row::Open(to) if !all.contains(&to) => all.push(to),
                    Row::Measure => tests.push(row),
                    _ => {}
                }
            }
        }
        assert!(all.len() > 40);
        assert_eq!(tests.len(), if crate::haptics::measure::ON { 1 } else { 0 });
        settings::reset();
    }

    /// Berserk's options have a row at the end of the menu's own settings, while that mod is loaded and provides its list.
    #[test]
    fn berserk_has_a_page_while_it_is_there() {
        use crate::berserk::tests::{ASKED, HAS, choose_it, options};
        use crate::fire::tests::lent;
        settings::reset();
        let here = |ago| lent(Some((options as *const () as usize, choose_it as *const () as usize, ago)));
        let shot = |m: &mut Menu, name: &str| shot_of(m, &format!("berserk_{name}"));
        lent(None);
        let t0 = Instant::now();
        let mut m = Menu { open: true, page: Page::Menu, ..CLOSED };
        assert_eq!(m.rows(), Page::Menu.rows());
        *HAS.lock().unwrap() = ["on", "1", "7%"];
        ASKED.lock().unwrap().clear();
        here(0);
        assert_eq!((m.rows().len(), m.rows().last()), (Page::Menu.rows().len() + 1, Some(&ITS_ROW)));
        // Up from the first row selects the last one. The page opens with the next frame of the script, with the first
        // option selected.
        m.act(Do::Up);
        assert!(shot(&mut m, "menu").contains("row> Berserk >\n"));
        m.act(Do::Ok);
        assert_eq!(m.page, Page::Menu);
        m.its(t0);
        assert_eq!((m.page, m.sel, m.rows().len()), (Page::Berserk, 1, 5));
        let all = shot(&mut m, "page");
        assert!(["title: Berserk", "row# Modes", "= On (default)", "help: Kills make your guns faster.", " = 7%", "keys: Change, Back, Section"].iter().all(|t| all.contains(t)), "{all}");
        // Headings are skipped in both directions, also when wrapping around.
        m.act(Do::Up);
        assert_eq!(m.sel, 4);
        m.act(Do::Up);
        assert_eq!(m.sel, 2);
        // Two quick changes of the fire rate result in a single request to Berserk, which disables its main switch
        // here.
        m.act(Do::Right);
        m.act(Do::Right);
        m.act(Do::Left);
        assert!(ASKED.lock().unwrap().is_empty() && m.its[2].shown() == "x3 = chaos");
        m.its(t0);
        assert_eq!(*ASKED.lock().unwrap(), [("Rate".to_owned(), "3".to_owned())]);
        assert_eq!((m.its[1].shown(), m.its[2].shown(), m.sel), ("Off", "x3 = chaos", 2));
        // A value that Berserk rejects stays as it was.
        m.act(Do::Down);
        m.act(Do::Left);
        m.its(t0);
        assert_eq!((ASKED.lock().unwrap().last().unwrap().1.as_str(), m.its[4].shown()), ("bad", "7%"));
        // A change by Berserk's own key appears with the next refresh. Delete has no effect on this page.
        HAS.lock().unwrap()[0] = "on";
        m.its(t0 + Duration::from_millis(100));
        assert_eq!(m.its[1].shown(), "Off");
        m.act(Do::Default);
        m.its(t0 + Duration::from_millis(700));
        assert_eq!((m.its[1].shown(), m.sel, m.said, m.dirty), ("On (default)", 4, "", false));
        shot(&mut m, "end");
        // Back, and opened again; when Berserk is unloaded, the page and its row disappear.
        m.act(Do::Back);
        assert_eq!((m.page, m.sel), (Page::Menu, Page::Menu.rows().len()));
        m.act(Do::Ok);
        m.its(t0 + Duration::from_millis(800));
        assert_eq!(m.page, Page::Berserk);
        here(2100);
        m.act(Do::Right);
        m.its(t0 + Duration::from_millis(900));
        assert_eq!((m.page, ASKED.lock().unwrap().len()), (Page::Menu, 2));
        shot(&mut m, "gone");
        assert_eq!((m.rows().len(), m.sel), (Page::Menu.rows().len(), 0));
        // Closed before the page has opened: it does not open by itself later.
        here(0);
        m.sel = m.rows().len() - 1;
        m.act(Do::Ok);
        m.act(Do::Toggle);
        m.its(t0 + Duration::from_millis(1000));
        assert_eq!((m.page, m.open), (Page::Menu, false));
        lent(None);
        ASKED.lock().unwrap().clear();
    }

    /// Options below a switch are shown only while it is on, and their selected values are kept; only one of these two
    /// switches can be on.
    #[test]
    fn a_switch_folds_away_what_is_under_it() {
        use crate::light::Flash::*;
        settings::reset();
        let mut m = Menu { open: true, page: Page::LightProfile, ..CLOSED };
        let is = |m: &Menu| m.rows().iter().map(|r| if let Row::Choice(i) = r { *i } else { 0 }).collect::<Vec<_>>();
        // By default each profile has its own colour.
        let up_down = [s::UP_DOWN, s::PROFILE_UP, s::PROFILE_DOWN, s::EACH_PROFILE];
        let each = [s::UP_DOWN, s::EACH_PROFILE, s::PROFESSIONAL, s::HARDENED, s::VIOLENT, s::PSYCHO, s::IRREDEEMABLE];
        assert_eq!(is(&m), each);
        m.act(Do::Ok);
        assert_eq!((is(&m), &m.said_of[..]), (up_down.to_vec(), &[s::EACH_PROFILE][..]));
        m.act(Do::Down);
        m.act(Do::Right);
        let chosen = settings::value(s::PROFILE_UP);
        assert_ne!(chosen, CHOICES[s::PROFILE_UP].default);
        assert!(settings::flash_light(ProfileUp) && !settings::flash_light(Hardened));
        // Enabling the other switch disables this one and hides its options, which is reported.
        (m.sel, m.said) = (3, "");
        m.act(Do::Ok);
        assert_eq!((is(&m), m.sel, m.said, &m.said_of[..]), (each.to_vec(), 1, NOT_TOGETHER, &[s::UP_DOWN][..]));
        assert!(!settings::flash_light(ProfileUp) && !settings::flash_light(ProfileDown) && settings::flash_light(Hardened), "each profile, and neither direction");
        let all = shot_of(&mut m, "each_profile");
        assert_eq!(all.matches("row:   ").count(), 5, "indented below their switch: {all}");
        m.sel = 0;
        m.act(Do::Ok);
        assert_eq!((is(&m), settings::value(s::PROFILE_UP)), (up_down.to_vec(), chosen));
        m.act(Do::Ok);
        assert_eq!(is(&m), each, "at once off again: as it was");
        m.act(Do::Ok);
        m.act(Do::Down);
        m.act(Do::Up);
        m.act(Do::Ok);
        assert_eq!(is(&m), [s::UP_DOWN, s::EACH_PROFILE], "both switches off");
        settings::reset();
    }

    /// At the end of the further options for weapons: a switch, and below it a strength for each kind of gun while it is on.
    #[test]
    fn each_kind_of_gun_has_a_row_while_the_switch_is_on() {
        settings::reset();
        settings::step(s::HAPTICS, 1);
        let there = more(&Page::HapticWeapons);
        let at = row_of(there, Row::Choice(s::HAPTICS_SHOTS_EACH));
        let mut m = Menu { open: true, page: there, sel: at, ..CLOSED };
        let folded = m.rows();
        assert_eq!(folded[at - 1..], [Row::Head("Gunshots, by kind"), Row::Choice(s::HAPTICS_SHOTS_EACH)]);
        m.act(Do::Right);
        assert_eq!((m.rows(), m.sel), (there.rows(), at));
        let kinds = ["Pistols", "Revolvers", "Submachine guns", "Rifles", "Machine guns", "Shotguns", "Sniper rifles", "Launchers"];
        for (n, kind) in kinds.into_iter().enumerate() {
            m.act(Do::Down);
            let all = shot_of(&mut m, &format!("guns_{n}"));
            let (label, value, help, changed) = m.label(m.rows()[m.sel]);
            assert_eq!((label.as_str(), value.as_str(), changed), (kind, "100%", false));
            assert!(all.contains(&format!("row>   {kind} = 100% 4/12\n")) && lang::has(&label) && lang::has(&help), "{all}");
            m.act(Do::Left);
            assert_eq!(settings::haptics_gun(n), 0.95, "{kind}");
        }
        // Folded away: without an effect, and still there when the switch is on again.
        let kept = || (0..kinds.len()).map(settings::haptics_gun).collect::<Vec<_>>();
        m.sel = at;
        m.act(Do::Ok);
        assert_eq!((m.rows(), kept()), (folded.clone(), vec![1.0; 8]));
        m.act(Do::Ok);
        assert_eq!((m.rows().len(), kept()), (folded.len() + 8, vec![0.95; 8]));
        // They have an effect as long as the shots are on, whose strength applies to the recoil too. The rows of the recoil also need the recoil. Both
        // are on the page before.
        let rows = m.rows();
        let why = |i: usize| waits(i, there, &rows);
        settings::set(s::HAPTICS_RECOIL, 0);
        assert_eq!((why(s::HAPTICS_SHOTS_PISTOLS), why(s::HAPTICS_PUNCH).as_deref()), (None, Some("Does nothing until this is on: Recoil in the grips")));
        settings::to_default(s::HAPTICS_RECOIL);
        assert_eq!(why(s::HAPTICS_PUNCH), None);
        settings::set(s::HAPTICS_SHOTS, 0);
        for (i, shown) in [(s::HAPTICS_SHOTS_EACH, true), (s::HAPTICS_SHOTS_PISTOLS, false), (s::HAPTICS_PUNCH, true)] {
            assert_eq!((why(i).as_deref(), m.rows().contains(&Row::Choice(i))), (Some("Does nothing until this is on: Gunshots"), shown));
        }
        settings::to_default(s::HAPTICS_SHOTS);
        settings::set(s::HAPTICS, 0);
        assert_eq!(why(s::HAPTICS_SHOTS_PISTOLS).as_deref(), Some("Does nothing until this is on: Haptic feedback"));
        settings::reset();
    }

    #[test]
    fn every_page_works_and_is_in_every_language() {
        let api = crate::vh::fake::api();
        let shot = || shot(&api);
        let press = |keys: &[u32]| keys.iter().for_each(|&k| { key(k, false, false); key(k, true, true) });
        let to = |page: Page, sel: usize| { let mut m = MENU.lock().unwrap(); (m.page, m.sel) = (page, sel); };
        let is = || { let m = MENU.lock().unwrap(); (m.page, m.sel) };
        assert_eq!(shot(), "");
        to(Page::Main, 0);
        press(&[0x72]);
        // A section is selected, and its page is shown beside it.
        let all = shot();
        let parts = [
            "sections: <Triggers> | Haptics | Light bar | Settings\n", "title: Triggers\n", "row: Trigger specials: all = Normal 2/3\n", "row: Weapons >\n", "help: What L2 and R2 do", "keys: Open, Close, Section, Slow motion\n",
        ];
        assert!(parts.iter().all(|t| all.contains(t)) && !all.contains("row>") && !all.contains("place:"), "{all}");
        // The page of the presets has its help texts below the labels.
        to(Page::Presets, 0);
        let all = shot();
        let parts = [
            "sections: Triggers | Haptics | Light bar | [Settings]\n", "crumb: Settings\ntitle: Presets\n", "row> Preset = Balanced\nunder: The default: ",
            "row: Overall strength = Normal 2/3\nunder: How strong", "row: Profiles >\nunder: All your settings", "keys: Change, Default, Back, Section, Slow motion\n",
        ];
        assert!(parts.iter().all(|t| all.contains(t)) && !all.contains("place:"), "{all}");
        // Draws every page with each of its rows selected, and returns the options that have no row.
        let draw_all = |name: &str| {
            let mut unseen: Vec<usize> = (0..CHOICES.len()).filter(|&i| i != s::LANGUAGE).collect();
            for page in all_pages() {
                to(page, 0);
                let rows = MENU.lock().unwrap().rows();
                for (sel, row) in rows.iter().enumerate() {
                    to(page, sel);
                    shot_of(&mut MENU.lock().unwrap(), &format!("{name}_{page:?}_{sel}"));
                    unseen.retain(|&i| Row::Choice(i) != *row);
                }
            }
            unseen
        };
        // Those below a switch that is off by default.
        let folded = |i: &usize| settings::needs(*i).is_some() && settings::under(*i).is_some_and(|other| all_pages().into_iter().any(|page| [*i, other].iter().all(|j| options_of(page).any(|k| k == *j))));
        for lang in 0..lang::CODES.len() {
            assert_eq!(draw_all(&lang.to_string()), (0..CHOICES.len()).filter(folded).collect::<Vec<_>>());
            (0..CHOICES.len()).flat_map(|i| (0..CHOICES[i].choices.len()).map(move |v| (i, v))).for_each(|(i, v)| { shown(i, v as u8); });
            NOTES.iter().for_each(|n| { tr(n); });
            for said in [CHANGED, NOT_TOGETHER, ON_AGAIN, NEEDS, NEEDS_AS, NEEDS_BACK, NEEDS_FEEL, NEEDS_SHOWN, NO_HAPTICS, RESTS, TWICE, PUT_IN, SAVED, NOT_YET, MISSING, PRESS_IT, NOT_PRESSED, NOT_STEERED, LIMITED, crate::swipe::NO_BERSERK, "any button", "save", LOAD_IT, DELETE_IT, NO_CHANGE, NOT_SAVED, UNREADABLE, NOT_DELETED, NOT_KEPT, NOT_WRITTEN, NO_PLACE, LOADED, LOADED_KEPT, LOADED_KEYS, SAVED_AS, DELETED, QUESTION[0], QUESTION[1], NOW_NEW, NOW_SAME, NOW_SAME_ONLY, "in use", "load", "delete", "Back to the default.", "Everything is as on the first start.", "Press again to reset all settings of this mod."] {
                tr(said);
            }
            lang::fill(crate::update::NOTICE, &["1.0.0", "0.1.0"]);
            for word in ["work in progress", "No DualSense found yet", "{} released", "pressed", "open", "reset", "close", "back", "choose", "change", "default", "section", "Now"] {
                tr(word);
            }
            lang::fill(NEW_DEFAULT, &["on"]);
            for g in ["unarmed", "pistol", "revolver", "SMG", "rifle", "repeater", "machine gun", "shotgun", "sniper rifle", "launcher", "thrown weapon", "melee weapon", "other weapon", "in a vehicle"] {
                tr(g);
            }
            settings::step(s::LANGUAGE, 1);
        }
        let missing = lang::MISSING.lock().unwrap().clone();
        let known = |t: &str| t.bytes().all(|c| c.is_ascii_digit()) || lang::CODES.contains(&t) || t.ends_with('%') || t.ends_with(" ms") || lang::LATER.contains(&t);
        assert!(missing.iter().all(|t| known(t)), "{:?}", missing.iter().filter(|t| !known(t)).collect::<Vec<_>>());
        // The selected option reaches the triggers; Delete restores the default.
        to(Page::CarBrake, 0);
        let default = settings::options();
        press(&[VK_LEFT]);
        assert_eq!((settings::options().brake, settings::options().drive.own, default.drive.own), (3, [false, true], [true; 2]));
        press(&[VK_DELETE]);
        assert_eq!(settings::options(), default);
        // Every page opens from its row, with its first row selected; Back returns to the row that opened it.
        for page in all_pages().into_iter().filter(|&p| p != Page::Main) {
            let row = rows_of(page.up()).iter().position(|&r| r == Row::Open(page)).unwrap();
            to(page.up(), row);
            press(&[VK_RETURN]);
            assert_eq!(is(), (page, usize::from(matches!(page, Page::More(_)))));
            press(&[VK_BACK]);
            assert_eq!(is(), (page.up(), row));
        }
        // Down to the third level and back: each page has its row selected again.
        to(Page::Main, 0);
        let mut rows = vec![is()];
        for next in [Page::Triggers, Page::Bikes, Page::BikeBrake] {
            press(&vec![VK_DOWN; rows_of(rows.last().unwrap().0).iter().position(|&row| row == Row::Open(next)).unwrap()]);
            *rows.last_mut().unwrap() = is();
            press(&[VK_RETURN]);
            rows.push(is());
        }
        while let Some(row) = rows.pop() {
            assert_eq!(is(), row);
            if !rows.is_empty() {
                press(&[VK_BACK]);
            }
        }
        // The light bar's pages, whose effects exclude each other. The engine speed display is off.
        settings::step(s::RPM_LIGHT, 1);
        to(Page::Main, row_of(Page::Main, Row::Open(Page::Light)));
        press(&[VK_RETURN]);
        for i in [s::PEDAL_LIGHT, s::RPM_LIGHT] {
            to(Page::LightDriving, rows_of(Page::LightDriving).iter().position(|&row| row == Row::Choice(i)).unwrap());
            press(&[VK_RIGHT]);
            assert_eq!((settings::pedal_light(), settings::rpm_light()), if i == s::PEDAL_LIGHT { (1, 0) } else { (0, 1) });
            assert_eq!(MENU.lock().unwrap().said, if i == s::PEDAL_LIGHT { "" } else { NOT_TOGETHER });
        }
        settings::step(s::LIGHT_BAR, 1);
        let was = settings::value(s::RPM_LIGHT);
        press(&[VK_RIGHT]);
        { let m = MENU.lock().unwrap(); assert_eq!((m.said, m.said_of.as_slice(), settings::value(s::RPM_LIGHT)), (NEEDS, [s::LIGHT_BAR].as_slice(), was)); }
        settings::to_default(s::LIGHT_BAR);
        press(&[VK_BACK, VK_BACK]);
        settings::to_default(s::RPM_LIGHT);
        assert_eq!(is(), (Page::Main, row_of(Page::Main, Row::Open(Page::Light))));
        press(&[VK_BACK]);
        assert_eq!(shot(), "");
        MENU.lock().unwrap().sel = 0;
    }

    /// Every title and every name of a section is written as a sign in the languages with Latin letters. The others have the font of the game.
    #[test]
    fn every_title_can_be_a_sign() {
        settings::reset();
        let others = ["ar", "zh-CN", "ja", "ko", "hi", "ru", "uk"];
        for (n, code) in lang::CODES.iter().enumerate().skip(1).filter(|(_, code)| !others.contains(code)) {
            settings::set(s::LANGUAGE, n as u8);
            for title in all_pages().into_iter().chain([Page::NewDefaults, Page::Berserk]).map(|page| tr(page.table().0)).filter(|t| !t.is_empty()) {
                assert!(crate::art::writes(title), "{code}: {title}");
            }
        }
        settings::reset();
    }

    /// The column of the values is as wide as the widest one that the page can have, whatever it has now.
    #[test]
    fn the_values_column_has_room_for_every_value() {
        settings::reset();
        let of = |page: Page| Menu { open: true, page, ..CLOSED }.view().column.round();
        assert_eq!([Page::CarBrake, Page::LightStory, Page::HapticVehicles, Page::LightPriority].map(of), [152.0, 173.0, (24.0 * panel::wide("Only at a standstill")).round(), 280.0]);
        let mut m = Menu { open: true, page: Page::HapticVehicles, ..CLOSED };
        let first = m.view().column;
        settings::set(s::HANDBRAKE_WHEN, 0);
        assert_eq!((m.view().column, of(Page::HapticVehicles)), (first, first.round()));
        // Another page is measured anew, and so is the same one in another font and in another language.
        m.page = Page::CarBrake;
        assert_ne!(m.view().column, first);
        m.page = Page::HapticVehicles;
        settings::set(s::FONT, 1);
        assert_ne!(m.view().column, first);
        let mut each = || {
            let column = |page| { m.page = page; m.view().column };
            all_pages().into_iter().map(column).collect::<Vec<_>>()
        };
        let english = each();
        settings::set(s::LANGUAGE, lang::CODES.iter().position(|&code| code == "de").unwrap() as u8);
        assert_ne!(each(), english);
        settings::reset();
    }

    /// While the menu is closed, the pictures of the page that it opens with are made, and those of all sections; nothing is
    /// drawn. The first drawing then has them.
    #[test]
    fn the_first_pictures_are_made_ahead() {
        settings::reset();
        let api = crate::vh::fake::api();
        WINDOW.set(Some((1016.0, 762.0)));
        let mut m = Menu { page: Page::CarBrake, ..CLOSED };
        crate::vh::fake::DRAWN.lock().unwrap().clear();
        for _ in 0..3 {
            (0..64).for_each(|_| m.prepare(&api));
            crate::art::tests::settle();
        }
        assert!(crate::vh::fake::DRAWN.lock().unwrap().is_empty());
        for page in [Page::CarBrake].into_iter().chain(sections()) {
            let view = Menu { open: true, page, ..CLOSED }.view();
            panel::draw(&api, stand(page), Device::PlayStation, &view);
            let drawn = std::mem::take(&mut *crate::vh::fake::DRAWN.lock().unwrap());
            let title = drawn.iter().any(|line| line.starts_with('T') && line.ends_with(&format!(" {}", view.title)) && line.contains(" ff4fa6ff "));
            // The scene, the title and the names of the four sections.
            assert!(!title && drawn.iter().filter(|line| line.starts_with('I')).count() >= 6, "{page:?}: {drawn:#?}");
        }
        WINDOW.set(None);
    }

    /// Q and E, or a tap on L1 and R1, go to the next section and round the end of the list: from a page to a page, and among the
    /// sections to the name of another one. L1 and R1 held as a part of a combination do not, nor do they with another button.
    #[test]
    fn the_sections_go_round() {
        settings::reset();
        let all: Vec<Page> = sections().collect();
        assert_eq!(all, [Page::Triggers, Page::Haptics, Page::Light, Page::Menu]);
        let mut m = Menu { open: true, ..CLOSED };
        for n in [1, 2, 3, 0] {
            m.act(Do::Section(1));
            assert_eq!((m.page, m.sel, m.seen()), (Page::Main, n, all[n]));
        }
        m.act(Do::Section(-1));
        assert_eq!((m.page, m.sel), (Page::Main, 3));
        // From a page two levels down.
        (m.page, m.sel) = (Page::CarBrake, 3);
        for to in [Page::Haptics, Page::Light, Page::Menu, Page::Triggers] {
            m.act(Do::Section(1));
            assert_eq!((m.page, m.sel), (to, 0));
        }
        m.act(Do::Section(-1));
        assert_eq!(m.page, Page::Menu);
        // Back leads to the name of the section, and from there out of the menu.
        m.act(Do::Back);
        assert_eq!((m.page, m.sel, m.open), (Page::Main, 3, true));
        m.act(Do::Back);
        assert!(!m.open);
        // The pad.
        let mut m = Menu { open: true, page: Page::Light, ..CLOSED };
        let t0 = Instant::now();
        let ms = |ms| t0 + Duration::from_millis(ms);
        let mut play = |steps: &[(u64, u32, u32)]| { steps.iter().for_each(|&(at, pressed, held)| m.pad(pressed, held, ms(at))); m.page };
        use pad::{DOWN, L1, R1, TOGGLE};
        assert_eq!(play(&[(0, R1, R1), (50, 0, R1)]), Page::Light, "not before it is released");
        assert_eq!(play(&[(100, 0, 0)]), Page::Menu);
        assert_eq!(play(&[(200, L1, L1), (250, 0, 0)]), Page::Light);
        assert_eq!(play(&[(300, R1, R1), (900, 0, R1), (950, 0, 0)]), Page::Light, "held");
        assert_eq!(play(&[(1000, R1, R1), (1050, DOWN, R1 | DOWN), (1100, 0, 0)]), Page::Light, "with another button");
        assert_eq!(play(&[(1200, R1, R1), (1250, TOGGLE, R1 | DOWN), (1300, 0, 0)]), Page::Light, "it has closed the menu");
        assert!(!m.open && m.tap.is_none());
        // The question about the new defaults belongs to no section.
        let mut m = Menu { open: true, page: Page::NewDefaults, ..CLOSED };
        m.act(Do::Section(1));
        assert_eq!(m.page, Page::NewDefaults);
        settings::reset();
    }

    /// On the pages of the throttle and the brake there is a graph of the resistance as it is configured.
    #[test]
    fn a_pedal_has_a_graph_of_its_resistance() {
        settings::reset();
        let force = |page: Page| graph(page, &crate::feel::Now::default()).unwrap().force;
        let all = [Page::CarBrake, Page::CarGas, Page::BikeBrake, Page::BikeGas].map(force);
        println!("{all:?}");
        assert!(all.iter().all(|force| force[9] > 0 && force.windows(2).all(|two| two[0] <= two[1])), "{all:?}");
        let pages = all_pages().into_iter().filter(|&page| graph(page, &crate::feel::Now::default()).is_some()).count();
        assert_eq!(pages, 4);
        // Another choice changes it at once, and a switch that is off empties it.
        settings::set(s::BRAKE, CHOICES[s::BRAKE].choices.iter().position(|&c| c == "firm").unwrap() as u8);
        settings::set(s::BRAKE_FROM, 3);
        let firm = force(Page::CarBrake);
        assert!(firm[9] > all[0][9] && firm[..5] == [0; 5], "{firm:?}");
        settings::set(s::CARS, 0);
        assert_eq!([Page::CarBrake, Page::CarGas].map(force), [[0; 10]; 2]);
        settings::reset();
        let shown = shot_of(&mut Menu { open: true, page: Page::CarBrake, ..CLOSED }, "graph");
        assert!(shown.contains("L2 released, pressed\n") && shown.contains("crumb: Triggers / Cars\n") && shown.contains("sections: [Triggers] | "), "{shown}");
    }

    /// The main page has the sections; the first one has the rows that apply to all of them. Every other page is opened from one
    /// row, on its parent page, and every option has one row.
    #[test]
    fn every_page_and_every_option_has_one_row() {
        assert_eq!(Page::Main.rows(), [Page::Triggers, Page::Haptics, Page::Light, Page::Menu].map(Row::Open));
        assert_eq!((Page::Menu.rows()[0], Page::Presets.path()), (Row::Open(Page::Presets), "Settings".to_owned()));
        assert_eq!(Page::Presets.rows(), [Row::Group(presets::PRESET), Row::Choice(s::OVERALL), Row::Open(Page::Profiles)]);
        for page in all_pages() {
            let (name, up, help, _) = page.table();
            assert!(!page.rows().is_empty(), "{page:?}");
            assert!(page == Page::Main || !name.is_empty() && !help.is_empty() != matches!(page, Page::More(_)) && up.rows().contains(&Row::Open(page)), "{page:?}");
            // The row that opens the further options is there if there are any.
            assert_eq!(page.door().is_some(), !page.more().is_empty(), "{page:?}");
        }
        // Two pages are not opened by a row of the table: one has its rows from elsewhere, and one is a question.
        let others = [Page::Berserk, Page::NewDefaults];
        assert_eq!(others.map(|page| (page.up(), all_pages().contains(&page))), [(Page::Menu, false), (Page::Main, false)]);
        // Some options are shared by cars and motorcycles, or by the triggers and the haptics: they are on the pages of both.
        let mut all: Vec<usize> = all_pages().into_iter().flat_map(options_of).collect();
        all.sort();
        // The language has none, as the menu is in English only.
        let rows = |i| match i { s::LANGUAGE => 0, s::LIMITER | s::LIMITER_AT | s::EDGE | s::BURNOUT | s::REV_GEARS | s::COUGH | s::BRAKE_FADE => 2, _ => 1 };
        assert_eq!(all, (0..CHOICES.len()).flat_map(|i| std::iter::repeat_n(i, rows(i))).collect::<Vec<_>>());
        // The options on the light bar's pages depend on the light bar's switch, and no others do.
        let of_the_bar = |mut page: Page| loop {
            match page {
                Page::Light => return true,
                Page::Main => return false,
                _ => page = page.up(),
            }
        };
        for (page, i) in all_pages().into_iter().flat_map(|page| options_of(page).map(move |i| (page, i))) {
            assert_eq!(settings::on_the_bar(i), of_the_bar(page) && i != s::LIGHT_BAR, "{}", CHOICES[i].key);
        }
        assert_eq!(options_of(Page::Light).next(), Some(s::LIGHT_BAR));
        // An option that is on the page of the one that it depends on is below it, with nothing between them but others that depend on that one.
        let mut below = 0;
        for (page, i) in all_pages().into_iter().flat_map(|page| options_of(page).map(move |i| (page, i))) {
            let Some(other) = settings::under(i).filter(|&other| options_of(page).any(|j| j == other)) else { continue };
            let [from, to] = [other, i].map(|i| row_of(page, Row::Choice(i)));
            let depends = |row: &Row| { let mut on = row.option(); while on.is_some() && on != Some(other) { on = on.and_then(settings::under); } on.is_some() };
            assert!(from < to && page.rows()[from + 1..to].iter().all(depends), "{}", CHOICES[i].key);
            below += 1;
        }
        assert!(below > 30, "{below}");
    }

    /// The reason why an option has no effect states where the other option is: above it, first on the previous page, or first
    /// on a page that it names.
    #[test]
    fn the_menu_states_where_a_required_option_is() {
        settings::reset();
        [s::GUNS, s::CARS, s::BIKES, s::BOATS, s::AIRCRAFT].into_iter().for_each(|i| { settings::step(i, -1); });
        settings::set(s::RPM_LIGHT, 0);
        let mut said = [0; 3];
        for (page, i) in all_pages().into_iter().flat_map(|page| options_of(page).map(move |i| (page, i))) {
            let rows = page.rows();
            let Some(why) = waits(i, page, &rows).filter(|_| settings::needs_as(i).is_some_and(|value| value != "clear")) else { continue };
            let other = Row::Choice(settings::needs(i).unwrap());
            if why.starts_with("Does nothing until a row above is set to: ") {
                assert!(row_of(page, other) < row_of(page, Row::Choice(i)), "{}: {why}", CHOICES[i].key);
                said[0] += 1;
            } else if why.starts_with("Does nothing until the first row of the previous page is set to: ") {
                assert!(page.up().rows()[0].option().is_some_and(|first| Row::Choice(first) == other || settings::whose(i).is_some_and(|of| of.contains(&first))), "{}", CHOICES[i].key);
                said[1] += 1;
            } else {
                let of = settings::whose(i).map_or_else(|| vec![settings::needs(i).unwrap()], <[usize]>::to_vec);
                let there: Vec<Page> = of.iter().map(|&i| own_page(Page::Main, i).unwrap()).collect();
                let names: Vec<&str> = there.iter().map(|page| page.table().0).collect();
                assert!(why.starts_with("Only with \"") && why.ends_with(&format!("in the first row of: {}", names.join(", "))), "{}: {why}", CHOICES[i].key);
                assert!(there.iter().zip(&of).all(|(page, &i)| page.rows()[0] == Row::Choice(i)), "{}", CHOICES[i].key);
                said[2] += 1;
            }
        }
        assert!(said[0] > 25 && said[1] > 50 && said[2] > 0, "{said:?}");
        settings::reset();
    }

    /// The first look at a page shows as many options as there is room for without scrolling: all of them, or the main ones. The others are behind its
    /// last row then, in groups.
    #[test]
    fn a_page_shows_its_main_options_first() {
        settings::reset();
        settings::set(s::HAPTICS, 1);
        let tests = |page: Page| if crate::haptics::measure::ON { match page { Page::Haptics | Page::HapticSteps => 1, _ => 0 } } else { 0 };
        for page in all_pages() {
            let rows = rows_of(page);
            if let Page::More(of) = page {
                assert!(rows.len() > 1 && matches!(rows[0], Row::Head(_)) && page.up() == *of, "{page:?}");
                // Each group has rows, whatever is folded away.
                assert!(rows.windows(2).all(|two| two.iter().any(|row| !matches!(row, Row::Head(_)))) && !matches!(rows.last(), Some(Row::Head(_))), "{page:?}: {rows:?}");
                continue;
            }
            // The places of the order of the light bar are more than that.
            let room = panel::fits(100, false, graph(page, &crate::feel::Now::default()).is_some());
            assert!(rows.len() - tests(page) <= room || page == Page::LightPriority, "{page:?}: {} rows, room for {room}", rows.len());
            assert!(rows.iter().all(|row| !matches!(row, Row::Head(_))), "{page:?}");
            assert_eq!(rows.iter().position(|row| matches!(row, Row::Open(Page::More(_)))), page.door().map(|_| rows.len() - 1 - usize::from(page == Page::Haptics) * tests(page)), "{page:?}");
        }
        // Much fewer than all.
        let shown = all_pages().into_iter().filter(|page| !matches!(page, Page::More(_) | Page::HapticPriority | Page::LightPriority | Page::LightOwn)).flat_map(|page| rows_of(page).into_iter().filter_map(Row::option)).count();
        println!("{shown} of {}", CHOICES.len());
        assert!(shown < 2 * CHOICES.len() / 3, "{shown}");
        settings::reset();
    }

    /// The row that opens the further options names their groups, tells how many of them the user has changed, and has their mark. A preset is no change of
    /// the user's own.
    #[test]
    fn the_row_of_further_options_names_their_groups() {
        settings::as_if_loaded(Some("version = 0.3.0\r\n"));
        settings::reset();
        let there = more(&Page::Cars);
        let mut m = Menu { open: true, page: Page::Cars, sel: row_of(Page::Cars, Row::Open(there)), ..CLOSED };
        let is = |m: &Menu| m.label(Row::Open(there));
        let expected = |value: &str| ("More options".to_owned(), value.to_owned(), "Tyres and crashes. Engine and gears. Pedals.".to_owned(), !value.is_empty());
        let line = |m: &mut Menu, name: &str| shot_of(m, name).lines().find(|line| line.contains("More options")).unwrap().to_owned();
        assert_eq!((is(&m), line(&mut m, "more_none").as_str()), (expected(""), "row> More options *new >"));
        m.act(Do::Ok);
        assert_eq!((m.page, m.sel, m.rows()[0]), (there, 1, Row::Head("Tyres and crashes")));
        let all = shot_of(&mut m, "more_page");
        assert!(all.contains("crumb: Triggers / Cars\ntitle: More options\nrow# Tyres and crashes\nrow> Edge of the grip *new"), "{all}");
        // Two are changed, one of them with the menu.
        m.act(Do::Right);
        settings::set(s::BURNOUT, 2);
        m.sel = m.rows().len() - 1;
        shot_of(&mut m, "more_page_end");
        m.act(Do::Back);
        assert_eq!((m.page, m.rows()[m.sel], is(&m)), (Page::Cars, Row::Open(there), expected("2 changed")));
        // All of them were on the screen, so the row has no mark any more.
        assert_eq!(line(&mut m, "more_changed"), "row> More options = 2 changed + >");
        settings::reset();
        while presets::GROUPS[presets::SPECIALS].shown().0 != "strong" {
            presets::GROUPS[presets::SPECIALS].step(1);
        }
        assert_eq!((is(&m), settings::changed(s::EDGE)), (expected(""), true));
        settings::as_if_loaded(None);
        settings::reset();
    }

    /// An effect that is not among those that the light bar shows has no effect, and its options state which row selects them.
    #[test]
    fn an_effect_outside_the_set_names_the_row_that_selects_it() {
        settings::reset();
        let row = row_of(Page::LightDriving, Row::Choice(s::RPM_LIGHT));
        let shot = |m: &mut Menu| shot_of(m, "outside");
        const WHY: &str = "Not among the effects shown now. Light bar > Effects shown: all";
        for (set, shown) in [(0, true), (1, false), (2, false), (3, true)] {
            settings::set(s::LIGHT_SHOWS, set);
            let mut m = Menu { open: true, page: Page::LightDriving, sel: row, ..CLOSED };
            assert_eq!(!shot(&mut m).contains(WHY), shown, "{set}");
            let was = settings::value(s::RPM_LIGHT);
            m.act(Do::Right);
            assert_eq!((m.said == NEEDS, settings::value(s::RPM_LIGHT) == was), (!shown, !shown));
            // As the reply to the press it can take two lines.
            assert_eq!(shot(&mut m).contains("Not among the effects shown now."), !shown);
            settings::to_default(s::RPM_LIGHT);
        }
        settings::reset();
    }

    /// The style of a shot is below the recoil, and both are there only while the shots above them are on.
    #[test]
    fn the_style_of_a_shot_is_below_the_recoil() {
        settings::reset();
        settings::set(s::HAPTICS, 1);
        let mut m = Menu { open: true, page: Page::HapticWeapons, sel: 2, ..CLOSED };
        let first = |m: &Menu| m.rows().into_iter().filter_map(Row::option).take(3).collect::<Vec<_>>();
        assert_eq!(first(&m), [s::HAPTICS_SHOTS, s::HAPTICS_RECOIL, s::HAPTICS_STYLE]);
        for style in ["B: deep", "C: deepest", "A: dry"] {
            let all = shot_of(&mut m, "style");
            assert!(all.contains(&format!("row>   Recoil: style = {style}")), "{all}");
            m.act(Do::Right);
        }
        assert_eq!(settings::haptics_recoil_style(), 1);
        settings::set(s::HAPTICS_RECOIL, 0);
        assert_eq!(first(&m), [s::HAPTICS_SHOTS, s::HAPTICS_RECOIL, s::HAPTICS_HANDLING]);
        settings::set(s::HAPTICS_SHOTS, 0);
        assert_eq!(first(&m), [s::HAPTICS_SHOTS, s::HAPTICS_HANDLING, s::HAPTICS_FISTS]);
        settings::reset();
    }

    /// The place of the notch appears below the speed limiter when that is turned on, and the selected row stays selected.
    #[test]
    fn the_limiter_shows_its_options() {
        settings::reset();
        let mut m = Menu { open: true, page: Page::CarGas, sel: 1, ..CLOSED };
        let now = |m: &Menu| m.rows().into_iter().filter_map(Row::option).collect::<Vec<_>>();
        // As the launcher has it: without a limiter there is none.
        assert_eq!(now(&m), [s::GAS, s::LIMITER, s::REVERSE]);
        m.act(Do::Left);
        assert_eq!((now(&m), m.sel), (vec![s::GAS, s::LIMITER, s::LIMITER_AT, s::REVERSE], 1));
        let all = shot_of(&mut m, "limiter");
        assert!(all.contains("row> Speed limiter: R2 notch") && all.contains("row:   Speed limiter: notch at = 70%"), "{all}");
        settings::reset();
    }

    /// Back returns to the row of the page that was left, also if rows above it have appeared meanwhile.
    #[test]
    fn a_page_is_shown_after_coming_back_from_it() {
        settings::reset();
        let mut m = Menu { open: true, page: Page::Weapons, ..CLOSED };
        m.sel = m.rows().len() - 1;
        let at = m.sel;
        m.act(Do::Ok);
        assert_eq!(m.page, more(&Page::Weapons));
        settings::set(s::AIM_FOCUS, 1);
        m.act(Do::Back);
        assert_eq!((m.page, m.sel, m.rows()[m.sel]), (Page::Weapons, at + 2, Row::Open(more(&Page::Weapons))));
        settings::reset();
    }

    /// Two effects on L2 that exclude each other: the one that rests says which one is on. The others that exclude each other turn each other off.
    #[test]
    fn an_option_names_the_one_that_disables_it() {
        settings::reset();
        settings::set(s::AIM_FOCUS, 1);
        settings::set(s::BARREL, 2);
        let there = more(&Page::Weapons);
        let note = |i: usize| {
            let mut m = Menu { open: true, page: there, ..CLOSED };
            m.sel = m.rows().iter().position(|&row| row == Row::Choice(i)).unwrap();
            shot_of(&mut m, "rests").lines().find_map(|line| line.strip_prefix("more: ")).map(str::to_owned)
        };
        for i in [s::AIM_JERK, s::BARREL] {
            assert_eq!(note(i).as_deref(), Some("Does nothing while this is on: Aiming: Focus on L2"));
            let was = settings::value(i);
            settings::set(i, 0);
            assert_eq!(note(i), None, "it is off anyway");
            settings::set(i, was);
        }
        assert_eq!(note(s::HIT_TICKS), None);
        settings::set(s::AIM_FOCUS, 0);
        assert_eq!((note(s::AIM_JERK), note(s::BARREL)), (None, None));
        settings::reset();
    }

    /// Whatever is selected: a row is missing only if it depends on another one of the same page and has no effect. What a shown option needs is
    /// shown.
    #[test]
    fn what_a_shown_option_needs_is_shown() {
        settings::reset();
        let places: Vec<Page> = (0..CHOICES.len()).map(|i| own_page(Page::Main, i).unwrap_or(Page::Menu)).collect();
        assert!((0..CHOICES.len()).all(|i| options_of(places[i]).any(|j| j == i) == (i != s::LANGUAGE)));
        let mut said = 0;
        let mut check = |name: &str| {
            let shown: Vec<(Page, Vec<Row>)> = all_pages().into_iter().map(|page| (page, rows_of(page))).collect();
            for (page, rows) in &shown {
                let missing = page.rows().into_iter().filter(|row| !rows.contains(row));
                assert!(missing.into_iter().all(|row| row.option().is_some_and(|i| settings::needs(i).is_some() && page.rows().contains(&Row::Choice(settings::under(i).unwrap())))), "{name} {page:?}");
                for i in rows.iter().filter_map(|row| row.option()) {
                    let Some(why) = waits(i, *page, rows) else { continue };
                    let other = settings::needs(i).unwrap();
                    // On this page, or on its own one.
                    let there = if page.rows().contains(&Row::Choice(other)) { rows } else { &shown.iter().find(|(page, _)| *page == places[other]).unwrap().1 };
                    assert!(there.contains(&Row::Choice(other)), "{name}, {}: {why}", CHOICES[i].key);
                    assert!(!why.starts_with("Does nothing until a row above") || rows.iter().position(|&row| row == Row::Choice(other)) < rows.iter().position(|&row| row == Row::Choice(i)));
                    // The switches of the vehicles are the first rows of their pages.
                    let any = settings::whose(i).filter(|of| of.contains(&other)).unwrap_or(std::slice::from_ref(&other));
                    if why.starts_with("Does nothing until the first row of the previous page") {
                        assert!(any.iter().any(|&of| page.up().rows()[0] == Row::Choice(of)), "{name}, {}", CHOICES[i].key);
                    } else if let Some(pages) = why.strip_prefix("Only with \"enhanced\" in the first row of: ") {
                        assert_eq!(pages, any.iter().map(|&of| places[of].table().0).collect::<Vec<_>>().join(", "));
                        assert!(any.iter().all(|&of| places[of].rows()[0] == Row::Choice(of)), "{name}, {}", CHOICES[i].key);
                    }
                    said += 1;
                }
            }
        };
        let options = || (0..CHOICES.len()).filter(|&i| i != s::LANGUAGE);
        check("defaults");
        options().for_each(|i| settings::set(i, 0));
        check("first choices");
        options().for_each(|i| settings::set(i, CHOICES[i].choices.len() as u8 - 1));
        check("last choices");
        let mut dice = 0x9E37_79B9_7F4A_7C15u64;
        for n in 0..100 {
            for i in options() {
                dice ^= dice << 13;
                dice ^= dice >> 7;
                dice ^= dice << 17;
                // Half of them have their default.
                settings::set(i, if dice >> 60 & 1 == 0 { CHOICES[i].default } else { ((dice >> 20) % CHOICES[i].choices.len() as u64) as u8 });
            }
            check(&n.to_string());
        }
        assert!(said > 1000, "{said}");
        settings::reset();
    }

    /// After an update, a page is marked because of the rows that are shown there. An option that is folded away keeps its mark for when it is shown.
    #[test]
    fn a_hidden_row_marks_no_page() {
        settings::reset();
        let marked = |m: &Menu| all_pages().into_iter().filter(|&page| page != Page::Main && m.mark(Row::Open(page)).is_some()).collect::<Vec<_>>();
        settings::as_if_loaded(Some("version = 0.3.0\r\n"));
        let m = Menu { open: true, ..CLOSED };
        let expected: Vec<Page> = all_pages().into_iter().filter(|&page| page != Page::Main && rows_of(page).into_iter().any(|row| m.mark(row).is_some())).collect();
        assert_eq!((marked(&m), expected.contains(&Page::Light)), (expected, true));
        // One new option, whose switch is off.
        settings::as_if_loaded(Some(&format!("version = {}\r\nunseen = aim_focus_at\r\n", env!("CARGO_PKG_VERSION"))));
        let mut m = Menu { open: true, page: Page::Weapons, ..CLOSED };
        assert_eq!((marked(&m), settings::mark(s::AIM_FOCUS_AT)), (vec![], Some(Mark::New)));
        settings::set(s::AIM_FOCUS, 1);
        assert_eq!(marked(&m), [Page::Triggers, Page::Weapons]);
        assert!(shot_of(&mut m, "hidden").contains("Focus on L2: wall at *new"));
        settings::as_if_loaded(None);
        settings::reset();
    }

    /// A swipe can be assigned any input of the pad or the keyboard.
    #[test]
    fn a_swipe_takes_what_is_pressed() {
        use crate::pad::{A, DOWN, L3, LEFT, R1, R3, RIGHT, UP, X};
        use crate::swipe::Dir;
        settings::reset();
        crate::swipe::forget_own();
        settings::to_default(s::LANGUAGE);
        let shot = |m: &mut Menu, name: &str| shot_of(m, &format!("swipe_{name}"));
        let mut m = Menu { open: true, page: Page::Touchpad, ..CLOSED };
        let t0 = Instant::now();
        let ms = |ms| t0 + Duration::from_millis(ms);
        let of = |i: usize| settings::swipe_name(settings::swipe_of(i).unwrap());
        // The press of Cross that starts the assignment is not taken; then Right is held and R1 pressed.
        m.pad(A, A, ms(0));
        assert_eq!((m.said, m.listen.is_some()), (PRESS_IT, true));
        let all = shot(&mut m, "waits");
        assert!(all.contains("help: Now press a button") && all.contains(" = \u{2026} +\n") && all.contains("keys: Any button"), "{all}");
        for (at, held) in [(20, A), (40, 0), (60, 0), (80, RIGHT), (100, RIGHT), (120, RIGHT | R1), (140, RIGHT), (160, 0)] {
            assert!(m.listen.is_some(), "{at}");
            m.hear(held, ms(at));
        }
        assert_eq!((of(s::SWIPE_UP).as_str(), m.said, m.listen.is_none(), m.dirty), ("switch character", "", true, true));
        // An assignment that the menu does not offer is shown by its name, and remains one of the values.
        m.act(Do::Down);
        m.act(Do::Ok);
        for held in [0, R1, R1 | X, X, 0] {
            m.hear(held, ms(200));
        }
        assert_eq!(of(s::SWIPE_DOWN), "R1 + Square");
        assert!(shot(&mut m, "own").contains(" = R1 + Square +\n"));
        m.act(Do::Right);
        assert_eq!(of(s::SWIPE_DOWN), "off");
        m.act(Do::Left);
        assert_eq!(settings::swipe(Dir::Down), Act::Pad { hold: R1, press: X });
        // Buttons pressed in the same frame; and a single button that the menu itself uses.
        m.act(Do::Ok);
        [0, L3 | R3, 0].iter().for_each(|&held| m.hear(held, ms(300)));
        assert_eq!(of(s::SWIPE_DOWN), "Focus");
        m.act(Do::Ok);
        [0, UP, 0].iter().for_each(|&held| m.hear(held, ms(300)));
        assert_eq!(of(s::SWIPE_DOWN), "D-pad up");
        // Too many buttons, or no input for five seconds: the assignment stays unchanged.
        m.act(Do::Ok);
        [0, LEFT, LEFT | DOWN, 0x3FFF, 0].iter().for_each(|&held| m.hear(held, ms(300)));
        assert_eq!((of(s::SWIPE_DOWN).as_str(), m.listen.is_none()), ("D-pad up", true));
        m.act(Do::Ok);
        m.hear(0, ms(100));
        m.hear(0, ms(4900));
        assert!(m.listen.is_some());
        m.hear(0, ms(6000));
        assert_eq!((of(s::SWIPE_DOWN).as_str(), m.listen.is_none(), m.said), ("D-pad up", true, ""));
        // Closing the menu ends the assignment.
        m.act(Do::Ok);
        m.close();
        assert!(m.listen.is_none());
        // Through the menu's own input function: a key, including those of the menu, is taken once; a pad button
        // reported as a key is not taken.
        { let mut m = MENU.lock().unwrap(); (m.open, m.page, m.sel, m.said) = (true, Page::Touchpad, 2, ""); }
        let press = |k: u32| { key(k, false, false); key(k, true, false); key(k, true, true) };
        press(VK_RETURN);
        press(0xC3);
        assert!(MENU.lock().unwrap().listen.is_some());
        press(0x42);
        assert_eq!((of(s::SWIPE_LEFT).as_str(), settings::swipe(Dir::Left)), ("key B", Act::Key(0x42)));
        press(VK_RETURN);
        press(0x72);
        assert_eq!(of(s::SWIPE_LEFT), "key F3");
        { let m = MENU.lock().unwrap(); assert!(m.open && m.listen.is_none()); }
        press(VK_DELETE);
        assert_eq!(of(s::SWIPE_LEFT), "off");
        // Berserk is not loaded: it is not offered, and an existing assignment to it is reported.
        crate::fire::tests::lent(None);
        key(VK_RIGHT, false, false);
        key(VK_RIGHT, true, true);
        assert_eq!(of(s::SWIPE_LEFT), "switch character");
        assert!(settings::set_swipe(s::SWIPE_LEFT, "Berserk: on/off"));
        assert_eq!(settings::swipe(Dir::Left), Act::Berserk);
        { let mut m = MENU.lock().unwrap(); assert!(shot(&mut m, "nobody").contains(crate::swipe::NO_BERSERK)); }
        settings::reset();
        crate::swipe::forget_own();
        let mut m = MENU.lock().unwrap();
        (m.open, m.page, m.sel, m.on, m.said, m.dirty) = (false, Page::Main, 0, None, "", false);
    }

    #[test]
    fn a_held_arrow_key_repeats_once() {
        let mut m = Menu { open: true, page: Page::Weapons, ..CLOSED };
        let t0 = Instant::now();
        let ms = |ms| t0 + Duration::from_millis(ms);
        m.key_repeat = Some((VK_DOWN, ms(400)));
        (0..40).for_each(|i| m.held_key(ms(i * 10), |_| true));
        assert_eq!(m.sel, 0, "not in the first 400 ms");
        (40..=60).for_each(|i| m.held_key(ms(i * 10), |_| true));
        assert_eq!(m.sel, 3, "at 400, 490 and 580 ms");
        (100..1000).for_each(|i| m.held_key(ms(i * 10), |_| true));
        assert_eq!(m.sel, m.rows().len() - 1, "it stops at the end");
        m.key_repeat = Some((VK_UP, ms(0)));
        m.held_key(ms(500), |_| false);
        assert_eq!((m.sel, m.key_repeat), (m.rows().len() - 1, None), "let go, told or not");
        // Holding Right on the row of a page opens it, and does not change its first option.
        (m.page, m.sel) = (Page::Triggers, row_of(Page::Triggers, Row::Open(Page::Boats)));
        m.pad(pad::RIGHT, pad::RIGHT, ms(0));
        let was = settings::value(s::BOATS);
        (1..100).for_each(|i| m.pad(0, pad::RIGHT, ms(i * 10)));
        assert_eq!((m.page, m.sel, m.rows()[0], settings::value(s::BOATS)), (Page::Boats, 0, Row::Choice(s::BOATS), was));
    }

    /// The light bar shows either the pedals or the engine speed, not both. An option without effect cannot be changed, and keeps its
    /// own value for when it has one.
    #[test]
    fn what_does_not_go_together_and_what_does_nothing() {
        settings::reset();
        let row = |page, i| rows_of(page).iter().position(|&row| row == Row::Choice(i)).unwrap();
        let of = |m: &Menu, i: usize| { let (_, value, _, changed) = m.label(Row::Choice(i)); (value, changed) };
        // Without a colour to darken, the effect of a storm can be selected but not changed. Without the notch, its position is not there.
        let mut m = Menu { open: true, page: Page::LightWorld, sel: row(Page::LightWorld, s::STORM_DARK), ..CLOSED };
        for what in [Do::Left, Do::Right, Do::Ok, Do::Default] {
            m.act(what);
            assert_eq!((settings::value(s::STORM_DARK), m.said, m.said_of.as_slice(), m.dirty), (CHOICES[s::STORM_DARK].default, NEEDS, [s::LIGHT_BASE].as_slice(), false));
        }
        m.act(Do::Down);
        assert_eq!((m.said, m.said_of.len()), ("", 0));
        let mut m = Menu { open: true, page: Page::CarGas, ..CLOSED };
        assert!(!m.rows().contains(&Row::Choice(s::LIMITER_AT)) && settings::needs(s::LIMITER_AT) == Some(s::LIMITER));
        assert_eq!(of(&m, s::LIMITER_AT), ("70%".into(), false));
        // With the notch enabled, the resistance stays enabled and the position can be changed.
        m.sel = row(Page::CarGas, s::LIMITER);
        m.act(Do::Left);
        assert_eq!((settings::value(s::GAS), settings::value(s::LIMITER), m.said, m.dirty), (CHOICES[s::GAS].default, 4, "", true));
        m.act(Do::Down);
        assert_eq!((m.sel, settings::needs(s::LIMITER_AT)), (row(Page::CarGas, s::LIMITER_AT), None));
        m.act(Do::Right);
        assert_eq!((settings::options().notch_zone, of(&m, s::LIMITER_AT)), (8, ("80%".into(), true)));
        // Without any resistance in the gym, that of the weights is off, whatever is chosen for it.
        let mut m = Menu { open: true, page: Page::Activities, sel: row(Page::Activities, s::GYM), ..CLOSED };
        m.act(Do::Left);
        assert_eq!((settings::options().gym, of(&m, s::GYM)), (1, ("unchanged".into(), true)));
        m.sel = row(Page::Activities, s::GYM_STRENGTH);
        m.act(Do::Left);
        m.act(Do::Left);
        assert_eq!((settings::options().gym_strength, of(&m, s::GYM)), (crate::trigger::Intensity::Off, ("off".into(), false)), "it comes to that");
        m.act(Do::Right);
        assert_eq!(of(&m, s::GYM), ("unchanged".into(), true), "kept for when there is a resistance");
        // Enabling the blinking light bar disables the display of the engine speed, which is reported; disabling it again
        // restores that display.
        let both = || [s::RPM_LIGHT, s::PEDAL_LIGHT].map(settings::value);
        let at = |m: &mut Menu, i: usize| (m.page, m.sel) = (Page::LightDriving, rows_of(Page::LightDriving).iter().position(|&row| row == Row::Choice(i)).unwrap());
        at(&mut m, s::PEDAL_LIGHT);
        m.act(Do::Right);
        assert_eq!((both(), m.said, m.said_of.clone()), ([0, 1], NOT_TOGETHER, vec![s::RPM_LIGHT]));
        m.act(Do::Right);
        assert_eq!((both(), m.said), ([0, 2], ""));
        m.act(Do::Left);
        m.act(Do::Left);
        assert_eq!((both(), m.said, m.said_of.clone()), ([3, 0], ON_AGAIN, vec![s::RPM_LIGHT]));
        // After leaving the row while it is enabled, the display is not restored.
        m.act(Do::Right);
        m.act(Do::Down);
        m.act(Do::Up);
        m.act(Do::Left);
        assert_eq!((both(), m.said), ([0, 0], ""), "what was turned off before is not brought back");
        // Restoring a default that is on disables the other option; restoring one that is off gives it back.
        m.act(Do::Right);
        at(&mut m, s::RPM_LIGHT);
        m.act(Do::Default);
        assert_eq!((both(), m.said, m.said_of.clone()), ([3, 0], NOT_TOGETHER, vec![s::PEDAL_LIGHT]));
        m.act(Do::Default);
        assert_eq!((both(), m.said), ([3, 0], "Back to the default."));
        at(&mut m, s::PEDAL_LIGHT);
        m.act(Do::Right);
        m.act(Do::Default);
        assert_eq!((both(), m.said), ([3, 0], ON_AGAIN));
        // After a change of another option, nothing is restored.
        m.act(Do::Right);
        m.act(Do::Down);
        m.act(Do::Right);
        m.act(Do::Up);
        m.act(Do::Left);
        assert_eq!(both(), [0, 0]);
        settings::reset();
    }

    /// The light bar shows the own colour that is selected for as long as its page is open, on each of the rows; not in other places,
    /// and no longer when the menu is closed, also by the title's pause. With the bar off, the rows do nothing and say why.
    #[test]
    fn an_own_colour_is_shown_while_its_page_is_open() {
        let api = crate::vh::fake::api();
        settings::reset();
        let press = |keys: &[u32]| { keys.iter().for_each(|&k| { key(k, false, false); key(k, true, true) }); frame(&api); };
        let on = |page: Page, sel: usize| { let mut m = MENU.lock().unwrap(); (m.open, m.page, m.sel) = (true, page, sel); };
        let (rose, green) = (Some([255, 117, 89]), Some([15, 102, 37]));
        on(Page::More(&Page::Light), rows_of(Page::More(&Page::Light)).iter().position(|&row| row == Row::Open(Page::LightOwn)).unwrap());
        frame(&api);
        assert_eq!(settings::picked(), None);
        press(&[VK_RETURN]);
        assert_eq!((MENU.lock().unwrap().page, settings::picked()), (Page::LightOwn, rose));
        for _ in 0..rows_of(Page::LightOwn).len() {
            press(&[VK_DOWN]);
            assert_eq!(settings::picked(), rose);
        }
        press(&[VK_RIGHT]);
        assert_eq!(settings::picked(), green, "the second one");
        press(&[VK_DOWN, VK_RIGHT, VK_DOWN, VK_LEFT, VK_DOWN, VK_LEFT]);
        assert_eq!((settings::picked(), settings::own_colours()[1].as_str()), (Some([18, 89, 42]), "#12592A"), "each change at once");
        press(&[VK_DELETE, VK_UP, VK_DELETE, VK_UP, VK_DELETE]);
        assert_eq!(settings::picked(), green);
        press(&[VK_BACK]);
        assert_eq!((MENU.lock().unwrap().page, settings::picked()), (Page::More(&Page::Light), None));
        // Closed with its key, without a further frame; opened again on this page.
        press(&[VK_RETURN]);
        assert_eq!(settings::picked(), green);
        MENU.lock().unwrap().act(Do::Toggle);
        assert_eq!(settings::picked(), None);
        MENU.lock().unwrap().act(Do::Toggle);
        frame(&api);
        assert_eq!(settings::picked(), green);
        close_for_pause();
        assert_eq!((MENU.lock().unwrap().open, settings::picked()), (false, None));
        frame(&api);
        assert_eq!(settings::picked(), None);
        // With the launcher's colours it is shown as well, but not on a bar that is off.
        for (bar, shows) in [(1, true), (2, false)] {
            settings::set(s::LIGHT_BAR, bar);
            on(Page::LightOwn, 1);
            let drawn = shot(&api);
            assert_eq!((settings::picked().is_some(), !drawn.contains("Does nothing until this is on: Light bar")), (shows, shows), "{drawn}");
            let was = settings::value(s::OWN_HUE);
            press(&[VK_RIGHT]);
            assert_eq!(settings::value(s::OWN_HUE) != was, shows);
        }
        settings::reset();
        let mut m = MENU.lock().unwrap();
        m.close();
        (m.page, m.sel, m.said) = (Page::Main, 0, "");
    }

    /// On the page of the own colours a finger on the touchpad mixes the selected one: across for the hue, up for the pure colour, down
    /// for white. Its brightness stays. Not on other pages, nor with the option off.
    #[test]
    fn a_finger_mixes_an_own_colour() {
        settings::reset();
        let mut m = Menu { open: true, page: Page::LightOwn, ..CLOSED };
        let is = || [s::OWN_HUE, s::OWN_SATURATION, s::OWN_BRIGHTNESS].map(|i| CHOICES[i].choices[usize::from(settings::value(i))].to_owned());
        let bright = is()[2].clone();
        for (at, hue, saturation) in [([0.0, 0.0], "0", "100%"), ([0.5, 0.0], "180", "100%"), ([1.0, 0.5], "355", "50%"), ([0.334, 1.0], "120", "0%")] {
            m.dirty = false;
            m.mixes(|| Some(at));
            assert_eq!((is(), m.dirty), ([hue.to_owned(), saturation.to_owned(), bright.clone()], true));
            m.dirty = false;
            m.mixes(|| Some(at));
            m.mixes(|| None);
            assert!(!m.dirty, "nothing new to save");
        }
        // The second colour: the first one stays as it is.
        let first = settings::own_colours()[0].clone();
        settings::set(s::OWN_COLOUR, 1);
        m.mixes(|| Some([0.667, 0.0]));
        assert_eq!((settings::own_colours()[0].clone(), is()[0].as_str()), (first, "240"));
        let was = settings::own_colours();
        settings::set(s::OWN_TOUCH, 0);
        m.mixes(|| unreachable!("the touches are the game's"));
        settings::set(s::OWN_TOUCH, 1);
        for (open, page) in [(true, Page::Light), (false, Page::LightOwn)] {
            Menu { open, page, ..CLOSED }.mixes(|| unreachable!());
        }
        assert_eq!(settings::own_colours(), was);
        settings::reset();
    }

    /// The row of a colour has a sample of it, as it looks on the light bar: an empty frame for "off", and none for the
    /// launcher's, which is not known.
    #[test]
    fn a_colour_has_a_sample() {
        settings::reset();
        // The samples on a page, with their rows; `None`: a frame.
        let samples = |page: Page| {
            let rows = Menu { open: true, page, ..CLOSED }.view().rows;
            let sample = |(n, row): (usize, panel::Line)| row.sample.map(|is| (n, if let Sample::Colour(rgb) = is { Some(rgb) } else { None }));
            rows.into_iter().enumerate().filter_map(sample).collect::<Vec<_>>()
        };
        let of = |rgb: [u8; 3]| { let [r, g, b] = crate::light::on_screen(rgb); Some(u32::from_be_bytes([0, r, g, b])) };
        let palette = crate::light::PALETTE;
        settings::set(s::POLICE_LIGHT, 1);
        settings::read_for_tests("police_second_colour = custom 1\r\n");
        assert_eq!(samples(Page::LightPolice), [(1, of(palette[0])), (2, of([255, 117, 89]))]);
        // "Off", and the launcher's.
        assert_eq!(samples(Page::Light), [(row_of(Page::Light, Row::Choice(s::LIGHT_BASE)), None)]);
        settings::set(s::LIGHT_BASE, 0);
        assert_eq!(samples(Page::Light), []);
        settings::set(s::RPM_LIGHT, 0);
        settings::set(s::PEDAL_LIGHT, 1);
        assert_eq!(samples(Page::LightDriving)[..2], [(2, of(palette[0])), (3, of(palette[20]))]);
        settings::set(s::TORCH_LIGHT, 0);
        settings::set(s::MOLOTOV_LIGHT, 0);
        settings::set(s::WATER_LIGHT, 0);
        assert_eq!(samples(Page::LightWorld), [(row_of(Page::LightWorld, Row::Choice(s::BOLT)) - 3, of(palette[20]))]);
        // On the page of the own colours that of the selected one.
        settings::set(s::OWN_COLOUR, 1);
        assert_eq!(samples(Page::LightOwn), [(0, of([15, 102, 37]))]);
        settings::reset();
    }

    /// The light bar shows the colour of the option that is selected, also of one that only sets the brightness of an effect, as the
    /// effect has it; nothing for "off", for the launcher's colour, for other rows, and for an option without an effect.
    #[test]
    fn a_colour_is_shown_as_soon_as_its_row_is_selected() {
        let api = crate::vh::fake::api();
        settings::reset();
        let on = |page: Page, i: usize| {
            { let mut m = MENU.lock().unwrap(); (m.open, m.page) = (true, page); m.sel = m.rows().iter().position(|&row| row == Row::Choice(i)).unwrap(); }
            frame(&api);
            settings::picked()
        };
        let named = |i: usize, name: &str| settings::set(i, CHOICES[i].choices.iter().position(|c| *c == name).unwrap() as u8);
        let (blue, pink) = ([0, 0, 255], [255, 0, 140]);
        assert_eq!((on(Page::LightStory, s::LOVE_DOWN), on(Page::LightStory, s::LOVE_UP)), (Some([78, 32, 183]), Some(pink)));
        named(s::LOVE_DOWN, "blue");
        // Each other colour at once, and nothing for "off".
        let press = |key_is: u32| { key(key_is, false, false); key(key_is, true, true); frame(&api); settings::picked() };
        assert_eq!((on(Page::LightStory, s::LOVE_DOWN), press(VK_LEFT), press(VK_RIGHT)), (Some(blue), Some([0, 45, 255]), Some(blue)));
        named(s::LOVE_DOWN, "off");
        assert_eq!(on(Page::LightStory, s::LOVE_DOWN), None);
        named(s::LOVE_DOWN, "custom 1");
        assert_eq!(on(Page::LightStory, s::LOVE_DOWN), Some([255, 117, 89]));
        // As bright as the effect is: the low revs have a brightness of their own, whose row shows them as well; a flame has a third of that of
        // the bar.
        let look = settings::light_look();
        assert_eq!([s::LIGHT_LOW, s::LIGHT_MIDDLE].map(|i| on(Page::LightDriving, i)), [look.revs[0], look.revs[1]].map(Some));
        assert_eq!((on(more(&Page::LightDriving), s::LOW_LEVEL), look.revs[0]), (Some(look.revs[0]), crate::light::dim([220, 150, 0], 50)));
        settings::set(s::HAPTICS, 1);
        assert_eq!(on(Page::LightWorld, s::MOLOTOV_COLOUR), Some([82, 22, 0]));
        // Not the launcher's colour, not another option, and none that has no effect.
        assert_eq!((on(Page::Light, s::LIGHT_BASE), on(Page::LightHealth, s::WEAK_LIGHT)), (None, None));
        settings::set(s::RPM_LIGHT, 0);
        settings::set(s::PEDAL_LIGHT, 1);
        named(s::LIGHT_GAS, "launcher's");
        assert_eq!((on(Page::LightDriving, s::LIGHT_BRAKE).is_some(), on(Page::LightDriving, s::LIGHT_GAS)), (true, None));
        assert_eq!(on(more(&Page::LightDriving), s::LOW_LEVEL), None);
        // It ends with the menu.
        assert!(on(Page::LightStory, s::LOVE_UP).is_some());
        MENU.lock().unwrap().act(Do::Toggle);
        assert_eq!(settings::picked(), None);
        frame(&api);
        assert_eq!(settings::picked(), None);
        settings::reset();
        let mut m = MENU.lock().unwrap();
        m.close();
        (m.page, m.sel, m.said) = (Page::Main, 0, "");
    }

    /// As documented in the README, options that have no effect with the current values of the others are dimmed and
    /// indicate what they require. The light bar colours previously were not.
    #[test]
    fn a_colour_waits_for_its_effect() {
        let api = crate::vh::fake::api();
        settings::reset();
        { let mut m = MENU.lock().unwrap(); (m.open, m.said) = (true, ""); }
        // Selects the row of option `i` on its page and returns what is drawn, and whether a press changes the value.
        let look = |page: Page, i: usize| {
            { let mut m = MENU.lock().unwrap(); (m.page, m.said) = (page, ""); m.sel = m.rows().iter().position(|&row| row == Row::Choice(i)).unwrap(); }
            let drawn = shot(&api);
            let was = settings::value(i);
            MENU.lock().unwrap().act(Do::Right);
            let changed = settings::value(i) != was;
            settings::step(i, if changed { -1 } else { 0 });
            (drawn, changed)
        };
        let waits_for = |page, i, why: &str| {
            let (drawn, changed) = look(page, i);
            assert!(drawn.contains(why) && !changed, "{}: {drawn}", CHOICES[i].key);
            assert_eq!(MENU.lock().unwrap().said, NEEDS);
        };
        let works = |page, i| {
            let (drawn, changed) = look(page, i);
            assert!(!drawn.contains("Does nothing until") && changed, "{}: {drawn}", CHOICES[i].key);
        };
        // With the guns unchanged, the other options of their page have no effect.
        settings::step(s::GUNS, -1);
        for i in [s::WEAPON_STRENGTH, s::PULL, s::FIRE, s::AIM] {
            waits_for(Page::Weapons, i, "Does nothing until a row above is set to: enhanced");
        }
        for i in [s::EMPTY, s::GRENADE, s::STICKY] {
            waits_for(more(&Page::Weapons), i, "Does nothing until the first row of the previous page is set to: enhanced");
        }
        settings::to_default(s::GUNS);
        waits_for(more(&Page::Weapons), s::RELOAD, "Does nothing until this is on: Haptic feedback");
        works(Page::Weapons, s::PULL);
        // By default, the blinking by the pedals, the lights for boats and aircraft, and the default colour are off. The rows of their colours appear as
        // they are turned on.
        for (page, i) in [(Page::LightDriving, s::LIGHT_GAS), (Page::LightDriving, s::LIGHT_BRAKE), (Page::LightCraft, s::THROTTLE_R2), (Page::LightCraft, s::THROTTLE_L2), (Page::LightCraft, s::BEACON)] {
            assert!(settings::needs(i).is_some() && !rows_of(page).contains(&Row::Choice(i)), "{}", CHOICES[i].key);
        }
        waits_for(Page::LightWorld, s::STORM_DARK, "Does nothing until this is on: Default colour");
        // The character's colour replaces the default one, and a storm darkens it too. That requires one of the two
        // colours.
        settings::step(s::STAYS, 1);
        works(Page::LightWorld, s::STORM_DARK);
        works(Page::LightStory, s::STAYS);
        for i in [s::JASON, s::LUCIA] {
            while CHOICES[i].choices[usize::from(settings::value(i))] != "off" {
                settings::step(i, 1);
            }
        }
        assert_eq!((settings::needs(s::STAYS), rows_of(Page::LightStory).contains(&Row::Choice(s::STAYS))), (Some(s::JASON), false));
        settings::to_default(s::JASON);
        works(Page::LightStory, s::STAYS);
        [s::JASON, s::LUCIA, s::STAYS, s::STORM_DARK].iter().for_each(|&i| { settings::to_default(i); });
        for i in [s::LIGHT_SHIFT, s::LIGHT_LOW, s::LIGHT_MIDDLE, s::LIGHT_HIGH] {
            works(Page::LightDriving, i);
        }
        for (page, i) in [(Page::LightPolice, s::POLICE_FIRST), (Page::LightHealth, s::WEAK_COLOUR), (Page::LightWorld, s::TORCH_COLOUR), (Page::LightWorld, s::WATER_COLOUR), (Page::LightWorld, s::WATER_DEPTH), (Page::Light, s::LIGHT_LEVEL), (Page::LightPriority, s::PLACE_1)] {
            if i != s::PLACE_1 { works(page, i) } else { assert_eq!(settings::needs(i), None) }
        }
        // The selected colour stays visible; a switch shows its effective value, off.
        let of = |i: usize| { let m = MENU.lock().unwrap(); let (_, value, _, changed) = m.label(Row::Choice(i)); (value, changed) };
        assert_eq!((of(s::LIGHT_GAS), of(s::STORM_DARK)), (("red".into(), false), ("off".into(), false)));
        // With only one half of the engine speed display, the options of the other half have no effect, and state the
        // required value.
        let there = |i: usize| rows_of(Page::LightDriving).contains(&Row::Choice(i));
        settings::step(s::RPM_LIGHT, -1);
        assert!(!there(s::LIGHT_SHIFT));
        works(Page::LightDriving, s::LIGHT_LOW);
        settings::step(s::RPM_LIGHT, -1);
        works(Page::LightDriving, s::LIGHT_SHIFT);
        waits_for(more(&Page::LightDriving), s::LOW_LEVEL, "Does nothing until the first row of the previous page is set to: colours");
        assert!([s::LIGHT_LOW, s::LIGHT_MIDDLE, s::LIGHT_HIGH].into_iter().all(|i| !there(i)));
        // They also apply to boats if their light follows the engine or the speed.
        settings::step(s::BOAT_LIGHT, 2);
        works(Page::LightDriving, s::LIGHT_LOW);
        settings::step(s::BOAT_LIGHT, 1);
        assert!(!there(s::LIGHT_LOW));
        works(Page::LightCraft, s::THROTTLE_L2);
        settings::step(s::HELI_LIGHT, -1);
        works(Page::LightCraft, s::BEACON);
        // A storm needs a colour to darken.
        settings::step(s::LIGHT_BASE, 1);
        works(Page::LightWorld, s::STORM_DARK);
        // With the light bar unchanged, all of its options have no effect, regardless of the other values.
        settings::step(s::LIGHT_BAR, 1);
        for (page, i) in [(Page::Light, s::LIGHT_BASE), (Page::Light, s::LIGHT_LEVEL), (Page::LightDriving, s::PEDAL_LIGHT), (Page::LightDriving, s::RPM_LIGHT), (more(&Page::LightDriving), s::LOW_LEVEL), (Page::LightPolice, s::STARS), (Page::LightHealth, s::DEATH), (Page::LightPriority, s::PLACE_1), (Page::LightWorld, s::BOLT), (Page::LightWorld, s::WATER_LIGHT)] {
            waits_for(page, i, "Does nothing until this is on: Light bar");
        }
        settings::reset();
        let mut m = MENU.lock().unwrap();
        (m.open, m.page, m.sel, m.on, m.said, m.dirty) = (false, Page::Main, 0, None, "", false);
    }

    /// A disabled key or combination is shown as "off" in the menu's language, and omitted from the notice.
    #[test]
    fn off_opens_nothing() {
        let was = (inputs::key().0, inputs::pad().0);
        settings::reset();
        let all = || { let m = MENU.lock().unwrap(); (opened_by(), m.label(Row::Key).1, m.label(Row::Pad).1) };
        assert_eq!(all(), ("Menu: F3 or R1 + Down".into(), "F3".into(), "R1 + Down".into()));
        inputs::set_pad("off");
        assert_eq!((all().0, all().2), ("Menu: F3".into(), "off".into()));
        settings::step(s::LANGUAGE, 7);
        assert_eq!((lang::CODES[7], all().0, all().2), ("pl", "Menu: F3".into(), "wył.".into()));
        inputs::set_key("off");
        assert_eq!((all().0, all().1), (String::new(), "wył.".into()));
        inputs::set_pad("L1 + Left");
        assert_eq!(all().0, "Menu: L1 + Left");
        settings::reset();
        inputs::set_key(&was.0);
        inputs::set_pad(&was.1);
    }

    /// Triangle and the key S switch the menu's slow motion off, and on again with the speed that it had, on every page.
    #[test]
    fn slow_motion_is_switched_in_the_menu() {
        settings::reset();
        let press = |bits| MENU.lock().unwrap().pad(bits, bits, Instant::now());
        MENU.lock().unwrap().open = false;
        press(pad::Y);
        key(VK_S, false, false);
        assert_eq!(settings::menu_speed(), Some(0.1), "the menu is closed");
        settings::set(s::MENU_SLOW, 2);
        for page in [Page::Menu, Page::Haptics, Page::LightOwn] {
            { let mut m = MENU.lock().unwrap(); (m.open, m.page, m.sel) = (true, page, 1); }
            press(pad::Y);
            assert_eq!((settings::menu_speed(), MENU.lock().unwrap().said), (None, "Slow motion: off."));
            key(VK_S, false, false);
            let menu = MENU.lock().unwrap();
            assert_eq!((settings::menu_speed(), menu.said, menu.page, menu.sel), (Some(0.5), "Slow motion: on.", page, 1));
        }
        MENU.lock().unwrap().open = false;
        settings::reset();
    }

    /// The menu is left open while the player is driving: changes are still written to the ini.
    #[test]
    fn a_change_is_saved_with_the_menu_open() {
        let api = crate::vh::fake::api();
        settings::reset();
        { let mut m = MENU.lock().unwrap(); m.act(Do::Toggle); m.page = Page::CarBrake; m.sel = 0; }
        frame(&api);
        { let mut m = MENU.lock().unwrap(); assert!(m.open && !m.dirty && m.dirty_at.is_none()); m.act(Do::Right); }
        frame(&api);
        let at = { let m = MENU.lock().unwrap(); assert!(m.dirty); m.dirty_at.unwrap() };
        frame(&api);
        { let mut m = MENU.lock().unwrap(); assert_eq!((m.dirty, m.dirty_at), (true, Some(at)), "not at once"); m.dirty_at = at.checked_sub(KEPT); }
        frame(&api);
        { let m = MENU.lock().unwrap(); assert_eq!((m.open, m.dirty, m.dirty_at), (true, false, None)); }
        settings::reset();
        let mut m = MENU.lock().unwrap();
        m.act(Do::Toggle);
        (m.page, m.sel, m.on) = (Page::Main, 0, None);
    }

    #[test]
    fn the_order_is_saved_as_a_whole_when_it_is_confirmed() {
        let shot = |m: &mut Menu, name: &str| shot_of(m, &format!("order_{name}"));
        settings::reset();
        settings::step(s::LANGUAGE, 1);
        let mut m = Menu { open: true, page: Page::LightPriority, ..CLOSED };
        let first = settings::order(s::BY_LIGHT);
        assert_eq!(first, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        let but = |of: &[(usize, u8)]| {
            let mut order = first;
            of.iter().for_each(|&(n, v)| order[n] = v);
            order
        };
        let all = shot(&mut m, "as_it_is");
        assert!(all.contains("keys: Save, Default, Back, Section") && !all.contains(NOT_YET) && !all.contains(" !"), "{all}");
        // Any effect in any place, by any number of steps; cycling back to the existing value leaves nothing to save.
        (0..4).for_each(|_| m.act(Do::Right));
        assert_eq!((m.draft, m.said, settings::order(s::BY_LIGHT)), (Some(but(&[(0, 4)])), "", first));
        (0..11).for_each(|_| m.act(Do::Right));
        assert_eq!(m.draft, None);
        (0..11).for_each(|_| m.act(Do::Left));
        assert_eq!(m.draft, Some(but(&[(0, 4)])));
        // Selecting another row keeps the unsaved order.
        m.act(Do::Down);
        m.act(Do::Left);
        m.act(Do::Left);
        assert_eq!((m.sel, m.draft), (1, Some(but(&[(0, 4), (1, 14)]))));
        let all = shot(&mut m, "not_yet");
        assert!(all.contains(NOT_YET) && all.matches("Relationship !").count() == 2, "{all}");
        // Two effects occur twice: the places of the first one are reported, nothing is saved, and the unsaved order is
        // kept.
        m.act(Do::Ok);
        assert_eq!((m.said, &m.said_of[..]), (TWICE, &[s::PLACE_1, s::PLACE_5][..]));
        assert_eq!((m.draft, settings::order(s::BY_LIGHT)), (Some(but(&[(0, 4), (1, 14)])), first));
        let all = shot(&mut m, "twice");
        assert!(all.contains("1st place, 5th place") && all.contains("dying"), "{all}");
        m.act(Do::Default);
        assert_eq!((m.said, m.draft), ("", Some(but(&[(0, 4)]))), "that row's default");
        // The fifth place gets the effect that the first one had.
        (0..3).for_each(|_| m.act(Do::Down));
        (0..4).for_each(|_| m.act(Do::Left));
        m.act(Do::Ok);
        let saved = but(&[(0, 4), (4, 0)]);
        assert_eq!((m.sel, m.said, m.draft, settings::order(s::BY_LIGHT)), (4, SAVED, None, saved));
        assert!(shot(&mut m, "saved").contains(SAVED));
        // Leaving the page or closing the menu discards the unsaved order.
        for (what, page) in [(Do::Back, more(&Page::Light)), (Do::Toggle, Page::LightPriority)] {
            m.page = Page::LightPriority;
            m.act(Do::Right);
            assert!(m.draft.is_some());
            m.act(what);
            assert_eq!((m.page, m.draft, settings::order(s::BY_LIGHT)), (page, None, saved));
        }
        // All places are the same: the report names as many of them as fit.
        settings::reset();
        (m.open, m.page, m.sel, m.draft) = (true, Page::LightPriority, 12, Some([7; 15]));
        m.act(Do::Ok);
        assert_eq!((m.said, m.said_of.len()), (TWICE, 4));
        shot(&mut m, "all_the_same");
        // The last three places are the same. The missing effects are reported meanwhile, and filled in by confirming
        // again, but not after any other action.
        let three = but(&[(12, 11), (13, 11)]);
        (m.sel, m.draft, m.said) = (13, Some(three), "");
        let all = shot(&mut m, "three_yet");
        assert!(all.contains("Missing: lightning, flashlight"), "{all}");
        m.act(Do::Ok);
        let all = shot(&mut m, "three");
        assert!(all.contains("12th place, 13th place, 14th") && all.contains("lightning, flashlight"), "{all}");
        m.act(Do::Up);
        m.act(Do::Ok);
        assert_eq!((m.said, m.draft), (TWICE, Some(three)), "said anew first");
        m.act(Do::Ok);
        assert_eq!((m.said, m.draft, settings::order(s::BY_LIGHT)), (PUT_IN, None, but(&[(11, 12), (12, 11)])));
        assert!(shot(&mut m, "put_in").contains("12th place, 14th place"));
        // The order of the haptics works the same way, on its own page; it requires the haptics to be on.
        let felt = settings::order(s::BY_FEEL);
        (m.page, m.sel) = (Page::HapticPriority, 0);
        m.act(Do::Right);
        assert_eq!((m.said, &m.said_of[..], m.draft), (NEEDS, &[s::HAPTICS][..], None));
        settings::step(s::HAPTICS, 1);
        m.act(Do::Left);
        let all = shot(&mut m, "of_the_haptics");
        assert!(all.contains("title: Haptic priority") && all.contains("Missing: explosions and crashes") && all.matches("Rain and snow !").count() == 2, "{all}");
        m.act(Do::Ok);
        assert_eq!((m.said, &m.said_of[..]), (TWICE, &[s::FELT_1, s::FELT_9][..]));
        m.act(Do::Ok);
        assert_eq!((m.said, m.draft, &m.said_of[..], settings::haptics_order()), (PUT_IN, None, &[s::FELT_9][..], Some([8, 1, 2, 3, 4, 5, 6, 7, 0])));
        m.act(Do::Back);
        assert_eq!((m.page, settings::order(s::BY_FEEL) != felt, settings::order(s::BY_LIGHT)), (more(&Page::Haptics), true, but(&[(11, 12), (12, 11)])));
        settings::reset();
    }

    #[test]
    fn new_and_changed_are_marked_until_looked_at() {
        let api = crate::vh::fake::api();
        let shot = || shot(&api);
        let press = |keys: &[u32]| keys.iter().for_each(|&k| { key(k, false, false); key(k, true, true) });
        let at = |page: Page, sel: usize, top: usize| {
            let mut m = MENU.lock().unwrap();
            (m.page, m.sel, m.top, m.said) = (page, sel, top, "");
        };
        let afresh = |text: Option<&str>| {
            settings::as_if_loaded(text);
            let mut m = MENU.lock().unwrap();
            (m.on, m.noted, m.drawn, m.page, m.sel, m.top) = (None, [false; CHOICES.len()], [false; CHOICES.len()], Page::Main, 0, 0);
        };
        // Sets the time of the selection back by the time after which a mark counts as seen.
        let read = || {
            let mut m = MENU.lock().unwrap();
            let on = m.on.as_mut().unwrap();
            on.1 = on.1.checked_sub(READ).unwrap();
        };
        let marks_of = |rows: &[Row]| {
            let m = MENU.lock().unwrap();
            rows.iter().map(|&r| m.mark(r)).collect::<Vec<_>>()
        };
        let marks = |page: Page| marks_of(&page.rows());
        let (new, changed) = (Some(Mark::New), Some(Mark::Changed));
        let gas = row_of(Page::Boats, Row::Choice(s::BOAT_GAS));
        settings::to_default(s::LANGUAGE);
        press(&[0x72]);
        // First start: nothing is marked.
        afresh(None);
        assert_eq!(marks(Page::Main), [None; 4]);
        let all = shot();
        assert!(!all.contains(" *"), "{all}");
        // An ini of 0.2.4: marks on the pages with new options at every level, and on the new and changed options.
        afresh(Some("throttle = off\r\n"));
        assert_eq!((marks(Page::Main), marks(Page::Presets)), (vec![new; 4], vec![None, new, None]));
        assert_eq!(marks(Page::Triggers), [None, None, new, new, new, new, new, new]);
        assert_eq!(marks(Page::Boats), [new, changed, new, new, new, new, changed, new, new, new, new]);
        assert_eq!(marks(Page::Light), [new; 11]);
        assert_eq!(marks(Page::Menu).into_iter().flatten().collect::<Vec<_>>(), [Mark::New; 5], "the presets, the look, slow motion, the touchpad and the update check");
        let all = shot();
        assert!(all.contains("sections: <Triggers *new> | Haptics *new | Light bar *new | Settings *new\n") && all.contains("row: Weapons *new >\n"), "{all}");
        // While the sections are being chosen from, their rows do not count as seen.
        assert_eq!(MENU.lock().unwrap().drawn, [false; CHOICES.len()]);
        at(Page::Triggers, 0, 0);
        let all = shot();
        assert!(all.matches(" *new >\n").count() == 6 && !all.contains("place: "), "{all}");
        at(Page::LightPriority, 14, 4);
        let all = shot();
        assert!(all.contains("place: 15 of 15\n") && all.matches("row: ").count() == 10, "{all}");
        at(Page::Bikes, 0, 0);
        let all = shot();
        assert!(all.contains(" *changed") && !all.contains("New default"), "{all}");
        // A page opens with its first option selected; that of a changed option names the new default.
        at(Page::Triggers, row_of(Page::Triggers, Row::Open(Page::Boats)), 0);
        press(&[VK_RETURN]);
        assert_eq!(MENU.lock().unwrap().page, Page::Boats);
        press(&vec![VK_DOWN; gas]);
        let all = shot();
        assert!(all.contains("more: New default: Light, from half\n") && all.matches("row: ").count() == 10, "{all}");
        assert!(all.lines().filter(|l| l.starts_with("row") && l.contains(" *new")).count() == 9 && all.contains(" *changed"), "{all}");
        assert_eq!(marks(Page::Boats), [new, changed, new, new, new, new, changed, new, new, new, new]);
        press(&[VK_DOWN, VK_DOWN]);
        assert_eq!(marks(Page::Boats), [new, changed, new, new, new, new, changed, new, new, new, new], "only passed by");
        press(&[VK_UP, VK_UP]);
        read();
        press(&[VK_DOWN]);
        assert_eq!(marks(Page::Boats), [new, None, new, new, new, new, changed, new, new, new, new], "looked at and left");
        read();
        press(&[VK_DOWN]);
        assert!(shot().lines().any(|l| l.starts_with("row> ") && l.contains(" *new")), "selected: still there to be read");
        read();
        assert!(!shot().contains("New default"), "not on a new option");
        press(&[VK_UP, VK_UP]);
        assert_eq!(marks(Page::Boats), [new, None, None, None, new, new, changed, new, new, new, new]);
        assert!(shot().contains("New default: Light, from half"), "still, as long as the game runs");
        // The page keeps its mark while those on its subpage were not on the screen.
        let there = more(&Page::LightDriving);
        let way = [Page::Light, Page::LightDriving, there].map(Row::Open);
        let scrolls = |page: Page| for sel in 0..rows_of(page).len() { at(page, sel, sel.saturating_sub(9)); shot(); };
        scrolls(Page::LightDriving);
        assert_eq!(marks_of(&way), [new; 3]);
        at(Page::LightDriving, rows_of(Page::LightDriving).len() - 1, 0);
        press(&[VK_RETURN]);
        let page = MENU.lock().unwrap().page;
        assert_eq!((page, marks_of(&way)), (there, vec![new; 3]), "opened, not drawn yet");
        scrolls(there);
        assert_eq!(marks_of(&way), [new, None, None]);
        // After saving and loading, options that were seen stay unmarked.
        assert!(MENU.lock().unwrap().dirty);
        settings::as_if_saved_and_loaded();
        for i in [s::BOAT_GAS, s::BOAT_HUMP, s::BOAT_WAVES] {
            assert_eq!(settings::mark(i), None);
        }
        for i in [s::GRIP, s::REV_LIMIT, s::BIKE_REV_LIMIT, s::PEDAL_LIGHT, s::CHECK_UPDATES] {
            assert!(settings::mark(i).is_some());
        }
        // A changed option counts as seen immediately, also when the menu closes.
        afresh(Some("throttle = off\r\n"));
        at(Page::LightDriving, rows_of(Page::LightDriving).iter().position(|&row| row == Row::Choice(s::PEDAL_LIGHT)).unwrap(), 0);
        press(&[VK_RIGHT]);
        assert_eq!(settings::mark(s::PEDAL_LIGHT), new);
        press(&[0x72]);
        assert_eq!(settings::mark(s::PEDAL_LIGHT), None);
        settings::to_default(s::PEDAL_LIGHT);
        press(&[0x72]);
        // Next start: the pages above an option that is still marked are marked again.
        let unseen = |key: &str| afresh(Some(&format!("version = {}\r\nunseen = {key}\r\n", env!("CARGO_PKG_VERSION"))));
        unseen("throttle");
        assert_eq!(marks(Page::Main), [new, None, None, None]);
        assert_eq!(marks(Page::Triggers).iter().filter(|m| m.is_some()).count(), 1);
        assert_eq!(marks_of(&[Page::Cars, Page::CarGas].map(Row::Open)), [new; 2]);
        // The only new option is the last one of a page longer than the screen, two levels down: the marks remain until it
        // has been on the screen, its own one longer.
        unseen("haptics_bicycle");
        assert_eq!(options_of(more(&Page::HapticVehicles)).last(), Some(s::HAPTICS_BICYCLE));
        let way = [Page::Haptics, Page::HapticVehicles, more(&Page::HapticVehicles)].map(Row::Open);
        at(Page::Main, 0, 0);
        for (page, row) in [(Page::Main, way[0]), (Page::Haptics, way[1]), (Page::HapticVehicles, way[2])] {
            shot();
            press(&vec![VK_DOWN; rows_of(page).iter().position(|&there| there == row).unwrap()]);
            press(&[VK_RETURN]);
        }
        let all = shot();
        assert!(all.contains("place: 2 of ") && !all.contains("Bicycle: bell"), "{all}");
        press(&[VK_DOWN]);
        shot();
        assert_eq!((marks_of(&way), marks(Page::Main)), (vec![new; 3], vec![None, new, None, None]));
        press(&[VK_UP, VK_UP]);
        assert!(shot().contains("Bicycle: bell and freewheel *new"));
        assert_eq!((marks_of(&way), settings::mark(s::HAPTICS_BICYCLE)), (vec![None; 3], new));
        // All languages: the marks, and the line with the new default.
        for lang in 0..lang::CODES.len() {
            for (page, sel, top) in [
                (Page::Main, 0, 0), (Page::Triggers, 0, 0), (Page::Triggers, 7, 0), (Page::Haptics, 0, 0), (Page::Light, 0, 0), (Page::Cars, 0, 0), (Page::More(&Page::Cars), 3, 0),
                (Page::Bikes, 0, 0), (Page::Menu, 0, 0), (Page::Boats, gas, 0), (Page::Boats, 0, 0),
            ] {
                afresh(Some("throttle = off\r\n"));
                at(page, sel, top);
                let all = shot_of(&mut MENU.lock().unwrap(), &format!("marks_{lang}_{page:?}_{sel}"));
                let help = lang::fill(NEW_DEFAULT, &[&capital(&shown(s::BOAT_GAS, CHOICES[s::BOAT_GAS].default))]);
                assert!(all.contains(if (page, sel) == (Page::Boats, gas) { &help } else { " *" }), "{lang} {page:?}: {all}");
            }
            settings::step(s::LANGUAGE, 1);
        }
        settings::to_default(s::LANGUAGE);
        afresh(None);
        press(&[VK_BACK]);
        assert_eq!(shot(), "");
    }

    /// Enter on a profile loads it and Delete deletes it, both when pressed twice in a row. The last row saves a new one.
    #[test]
    fn profiles_are_loaded_saved_and_deleted_on_their_page() {
        let place = profiles::tests::place("menu");
        settings::reset();
        let mut m = Menu { open: true, page: Page::Presets, ..CLOSED };
        m.sel = m.rows().len() - 1;
        assert_eq!(m.rows()[m.sel], Row::Open(Page::Profiles));
        m.act(Do::Ok);
        let rows = |m: &Menu| m.rows().iter().map(|&row| { let (label, value, ..) = m.label(row); (label, value) }).collect::<Vec<_>>();
        let row = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        const LAST: &str = "Save my settings as a profile";
        assert_eq!((m.page, m.sel, rows(&m)), (Page::Profiles, 0, vec![row(LAST, "Profile 1")]));
        let all = shot_of(&mut m, "profiles_none");
        assert!(["crumb: Settings / Presets\ntitle: Profiles\n", "\"EnhancedTriggers profiles\".", "keys: Save, Back, Section, Slow motion\n"].iter().all(|t| all.contains(t)), "{all}");
        // Two profiles that differ. The row for a new one stays selected.
        for (n, brake) in [(1, 1), (2, 2)] {
            settings::set(s::BRAKE, brake);
            m.act(Do::Ok);
            assert_eq!((m.sel, m.said, m.said_name.as_str()), (n, SAVED_AS, format!("Profile {n}").as_str()));
        }
        assert_eq!(rows(&m), [row("Profile 1", ""), row("Profile 2", "in use"), row(LAST, "Profile 3")]);
        assert!(shot_of(&mut m, "profiles_saved").contains("Saved as \"Profile 2\"."));
        // No other press saves.
        for what in [Do::Left, Do::Right, Do::Default] {
            m.act(what);
        }
        assert_eq!((m.rows().len(), m.said, m.dirty), (3, "", false));
        // The first press only asks; any other one in between withdraws it, and so does closing the menu.
        settings::set(s::BRAKE, 3);
        m.act(Do::Down);
        assert_eq!(m.sel, 0);
        for between in [vec![Do::Down, Do::Up], vec![Do::Left], vec![Do::Right], vec![Do::Default], vec![Do::Back, Do::Ok], vec![Do::Toggle, Do::Toggle]] {
            m.act(Do::Ok);
            assert_eq!((rows(&m)[0].clone(), m.sel), (row("Profile 1", LOAD_IT), 0));
            between.iter().for_each(|&what| m.act(what));
            assert_eq!((settings::value(s::BRAKE), m.page, m.sel), (3, Page::Profiles, 0), "{between:?}");
            assert_eq!(rows(&m)[0].1, if between == [Do::Default] { DELETE_IT } else { "" }, "{between:?}");
            m.act(Do::Down);
            m.act(Do::Up);
        }
        m.act(Do::Ok);
        let all = shot_of(&mut m, "profiles_load");
        assert!(all.contains("row> Profile 1 = Press again to load +\n") && all.contains("keys: Load, Delete, Back, Section, Slow motion\n"), "{all}");
        m.act(Do::Ok);
        assert_eq!((settings::value(s::BRAKE), m.said, m.said_name.as_str(), m.dirty), (1, LOADED_KEPT, "Before Profile 1", true));
        // It stays selected below the new row.
        assert_eq!((m.sel, rows(&m)[..2].to_vec()), (1, vec![row("Before Profile 1", ""), row("Profile 1", "in use")]));
        assert!(shot_of(&mut m, "profiles_loaded").contains("\"Before Profile 1\"."));
        m.act(Do::Ok);
        m.act(Do::Ok);
        assert_eq!((m.said, m.rows().len()), (LOADED, 4));
        // Delete: the row asks, Enter does not count as the second press, and the selection stays where it was.
        m.act(Do::Default);
        assert_eq!(rows(&m)[1], row("Profile 1", DELETE_IT));
        shot_of(&mut m, "profiles_delete");
        m.act(Do::Ok);
        assert_eq!((rows(&m)[1].1.as_str(), place.files().len()), (LOAD_IT, 3));
        m.act(Do::Default);
        m.act(Do::Default);
        assert_eq!((m.said, m.said_name.as_str(), m.sel, rows(&m)[1].clone()), (DELETED, "Profile 1", 1, row("Profile 2", "")));
        assert_eq!((place.files().len(), settings::value(s::BRAKE)), (2, 1));
        // A profile with another key for the menu states it; a file that is gone has no row any more.
        place.put("Keys.ini", "brake = light\r\nmenu_key = F7\r\n");
        m.act(Do::Back);
        m.act(Do::Ok);
        assert_eq!((m.sel, rows(&m)[1].0.as_str()), (0, "Keys"));
        m.act(Do::Down);
        m.act(Do::Ok);
        m.act(Do::Ok);
        assert_eq!((inputs::key().0.as_str(), m.said, m.said_name.as_str()), ("F7", LOADED_KEYS, "Menu: F7 or R1 + Down"));
        std::fs::remove_file(place.folder().join("Keys.ini")).unwrap();
        m.act(Do::Ok);
        m.act(Do::Ok);
        assert_eq!((m.said, rows(&m).iter().any(|r| r.0 == "Keys")), (UNREADABLE, false));
        // A file that cannot be deleted.
        std::fs::rename(place.folder().join("Profile 2.ini"), place.folder().join("Kept.ini")).unwrap();
        m.go(Page::Profiles);
        m.sel = m.profiles.iter().position(|p| p.name == "Kept").unwrap();
        std::fs::remove_file(place.folder().join("Kept.ini")).unwrap();
        std::fs::create_dir(place.folder().join("Kept.ini")).unwrap();
        m.act(Do::Default);
        m.act(Do::Default);
        assert_eq!((m.said, rows(&m).iter().any(|r| r.0 == "Kept")), (NOT_DELETED, false));
        place.put("Profile 2.ini", "brake = light\r\n");
        // The folder cannot be written to: the row of a new one says so, and so does that of a profile to be loaded.
        std::fs::create_dir(place.folder().join("Before Profile 2.ini.tmp")).unwrap();
        settings::set(s::BRAKE, 3);
        m.go(Page::Profiles);
        m.sel = m.profiles.iter().position(|p| p.name == "Profile 2").unwrap();
        let sel = m.sel;
        m.act(Do::Ok);
        m.act(Do::Ok);
        assert_eq!((m.sel, rows(&m)[sel].1.as_str(), m.said, settings::value(s::BRAKE)), (sel, NO_CHANGE, NOT_KEPT, 3));
        assert!(shot_of(&mut m, "profiles_not_kept").contains(" = Nothing changed +\n"));
        assert!(lang::has(&m.label(Row::Profile(sel)).2));
        place.block();
        m.act(Do::Up);
        m.sel = m.rows().len() - 1;
        m.act(Do::Ok);
        assert_eq!((rows(&m), m.said), (vec![row(LAST, NOT_SAVED)], NOT_WRITTEN));
        shot_of(&mut m, "profiles_not_saved");
        settings::reset();
    }

    /// Twenty profiles, long names and all languages: everything is drawn within the panel, in a size that can be read.
    #[test]
    fn many_profiles_and_long_names_fit() {
        let place = profiles::tests::place("many");
        settings::reset();
        let whole = settings::text();
        for n in 1..=18 {
            place.put(&format!("Profile {n}.ini"), &whole);
        }
        let mut long = vec!["Settings for long drives along the coast at night in the rain".to_owned(), "W".repeat(200)];
        long.iter().for_each(|name| place.put(&format!("{name}.ini"), &whole));
        let mut m = Menu { open: true, page: Page::Presets, ..CLOSED };
        m.go(Page::Profiles);
        assert_eq!((m.rows().len(), m.label(Row::SaveProfile).1.as_str()), (21, ""));
        assert_eq!(m.profiles[18..].iter().map(|p| &p.name).collect::<Vec<_>>(), long.iter().collect::<Vec<_>>());
        // Names in other scripts, without files.
        long.extend(["\u{4E2D}".repeat(70), "\u{0645}\u{0644}\u{0641} ".repeat(20), "\u{1F3CE}".repeat(50)]);
        for (p, name) in m.profiles[15..18].iter_mut().zip(&long[2..]) {
            p.name.clone_from(name);
        }
        assert!(long.iter().all(|name| lang::width(&short(name)) <= NAME && short(name).ends_with('\u{2026}')) && short("Profile 1") == "Profile 1");
        for lang in 0..lang::CODES.len() {
            settings::set(s::LANGUAGE, lang as u8);
            for sel in std::iter::once(0).chain(14..21) {
                for told in [None, Some(LOAD_IT), Some(DELETE_IT)] {
                    m.sel = sel;
                    m.tells = told.map(|told| (m.rows()[sel], told));
                    shot_of(&mut m, &format!("profiles_{lang}_{sel}"));
                }
            }
        }
        // There is no place for one more.
        settings::set(s::LANGUAGE, 1);
        (m.sel, m.tells) = (20, None);
        m.act(Do::Ok);
        assert_eq!((m.said, m.said_name.as_str(), m.label(Row::SaveProfile).1.as_str(), place.files().len()), (NO_PLACE, "20", NOT_SAVED, 20));
        assert!(shot_of(&mut m, "profiles_full").contains("There can be 20 profiles."));
        settings::reset();
    }

    /// The question about the defaults of a new version: on its own page when the menu is opened, at most three times,
    /// and not again after an answer.
    #[test]
    fn the_new_defaults_are_offered_after_an_update() {
        let place = profiles::tests::place("question");
        const OLD: &str = "version = 0.3.0\r\nbrake = firm\r\nhaptics = on\r\nmenu_language = en\r\nmenu_place = middle\r\nmenu_key = F9\r\n";
        let open = |ini: Option<&str>| {
            settings::reset();
            settings::as_if_loaded(ini);
            let mut m = Menu { ..CLOSED };
            m.act(Do::Toggle);
            assert!(m.open);
            m
        };
        // A first start, and an ini of this version: the menu opens as usual.
        for ini in [None, Some("version = 1.0.0\r\nbrake = firm\r\n")] {
            let m = open(ini);
            assert_eq!((m.page, m.dirty), (Page::Main, false), "{ini:?}");
        }
        // An ini of an older one: the recommended answer is selected, and nothing is changed yet.
        let mut m = open(Some(OLD));
        assert_eq!((m.page, m.rows(), m.sel, m.dirty), (Page::NewDefaults, vec![Row::UseDefaults, Row::KeepSettings], 0, true));
        let values = || (0..CHOICES.len()).map(settings::value).collect::<Vec<_>>();
        let was = values();
        let all = shot_of(&mut m, "question");
        for text in ["sections: \n", "title: New default settings\n", "said: This version was retuned", "\"My previous settings\"", "row> Use the new defaults (recommended)\nunder: Every effect", "row: Keep my settings\nunder: ", "help: \n", "keys: Choose, Back\n"] {
            assert!(all.contains(text), "{text}: {all}");
        }
        assert!(lang::has(m.page.table().0));
        for row in m.rows() {
            let (label, _, help, _) = m.label(row);
            assert!(lang::has(&label) && lang::has(&help), "{label}: {help}");
        }
        // Closed without an answer, and opened again: three times in all, however it is left, also over a restart.
        for what in [Do::Left, Do::Right, Do::Default] {
            m.act(what);
        }
        m.act(Do::Down);
        shot_of(&mut m, "question_keep");
        m.act(Do::Back);
        assert_eq!((m.page, m.open), (Page::Main, true));
        m.act(Do::Toggle);
        settings::as_if_saved_and_loaded();
        m.act(Do::Toggle);
        assert_eq!((m.page, m.sel), (Page::NewDefaults, 0));
        m.act(Do::Toggle);
        m.act(Do::Toggle);
        assert_eq!(m.page, Page::NewDefaults);
        m.act(Do::Toggle);
        for _ in 0..2 {
            m.act(Do::Toggle);
            assert_eq!((m.page, m.open), (Page::Main, true), "asked three times");
            m.act(Do::Toggle);
            settings::as_if_saved_and_loaded();
        }
        assert!(values() == was && !place.folder().exists());
        // The new defaults: the settings from before are a profile. The options in the menu settings stay, and the
        // haptics are on or off as before.
        let mut m = open(Some(OLD));
        let other = |i: usize| (CHOICES[i].default + 1) % CHOICES[i].choices.len() as u8;
        (0..CHOICES.len()).for_each(|i| settings::set(i, other(i)));
        // Of options that exclude each other, only one is on.
        [s::PEDAL_LIGHT, s::EACH_PROFILE].into_iter().for_each(|i| settings::set(i, 0));
        let was = settings::text();
        m.act(Do::Ok);
        assert_eq!((m.page, m.said, place.files()), (Page::Main, NOW_NEW, vec!["My previous settings.ini".to_owned()]));
        shot_of(&mut m, "question_new");
        let stay: Vec<usize> = options_of(Page::Menu).chain(options_of(Page::Look)).chain(options_of(Page::Touchpad)).chain(options_of(Page::LightOwn)).chain([s::LANGUAGE, s::HAPTICS]).collect();
        for i in 0..CHOICES.len() {
            assert_eq!(settings::value(i), if stay.contains(&i) { other(i) } else { CHOICES[i].default }, "{}", CHOICES[i].key);
        }
        assert_eq!(inputs::key().0, "F9");
        for _ in 0..2 {
            m.act(Do::Toggle);
            m.act(Do::Toggle);
            assert_eq!(m.page, Page::Main, "answered");
            settings::as_if_saved_and_loaded();
        }
        // They come back with the profile. The answer stays given.
        m.go(Page::Profiles);
        m.act(Do::Ok);
        m.act(Do::Ok);
        let same = |text: &str| settings::text().lines().zip(text.lines()).all(|(a, b)| a == b || a.starts_with("new_defaults = ") || a.starts_with("unseen = "));
        assert_eq!((m.said, same(&was), settings::asks()), (LOADED_KEPT, true, false));
        // The settings are kept: nothing changes, and they are a profile too.
        let mut m = open(Some(OLD));
        let was = values();
        m.act(Do::Down);
        m.act(Do::Ok);
        assert_eq!((m.page, m.said, values() == was, settings::asks()), (Page::Main, NOW_SAME, true, false));
        assert_eq!(profiles::tests::listed(), ["Before My previous settings", profiles::PREVIOUS]);
        // Without the copy the new defaults are not applied. The question stays, and the other answer is possible.
        place.block();
        let mut m = open(Some(OLD));
        m.act(Do::Ok);
        assert_eq!((m.page, m.sel, m.said, values() == was, settings::asks()), (Page::NewDefaults, 0, NOT_KEPT, true, true));
        assert!(m.label(Row::UseDefaults).1 == NO_CHANGE && shot_of(&mut m, "question_not_kept").contains(" = Nothing changed +\n"));
        m.act(Do::Down);
        m.act(Do::Ok);
        assert_eq!((m.page, m.said, values() == was, settings::asks()), (Page::Main, NOW_SAME_ONLY, true, false));
        // In every language, with the row that says why it did nothing.
        for lang in 0..lang::CODES.len() {
            let mut m = open(Some(OLD));
            settings::set(s::LANGUAGE, lang as u8);
            m.tells = Some((Row::UseDefaults, NO_CHANGE));
            shot_of(&mut m, &format!("question_{lang}"));
        }
        // Everything reset: there is nothing left to ask.
        open(Some(OLD));
        settings::reset();
        assert!(!settings::asks());
        settings::as_if_loaded(None);
        settings::reset();
    }

    /// The rows that set a group of options: the entries in turn, Delete for the defaults, and the user's own values as an
    /// entry as long as they are kept, which a line below the help text states.
    #[test]
    fn a_row_sets_a_group_of_options() {
        let shot = |m: &mut Menu, name: &str| shot_of(m, &format!("group_{name}"));
        for (g, page, single, first) in [(presets::PRESET, Page::Presets, s::HAPTICS_ENGINES, "balanced"), (presets::SPECIALS, Page::Triggers, s::HELI_ROTOR, "off")] {
            settings::reset();
            settings::step(s::HAPTICS, 1);
            let clear = CHOICES[s::HAPTICS_FEEL].choices.iter().position(|&c| c == "clear").unwrap() as u8;
            settings::set(s::HAPTICS_FEEL, clear);
            let mut m = Menu { open: true, page, sel: row_of(page, Row::Group(g)), ..CLOSED };
            let start = shot(&mut m, &format!("{g}_default"));
            let (label, value, help, changed) = m.label(Row::Group(g));
            assert!(start.contains(&format!("row> {label} = {}", capital(&value))) && start.contains(&help[..30]) && start.contains("keys: Change, Default"), "{start}");
            assert!(value == ["balanced", "normal"][g] && !changed && !start.contains(OWN_KEPT));
            // Without own values: every entry in turn, by Right or Enter, and the default again.
            let mut all = vec![value];
            loop {
                m.act(if all.len() % 2 == 0 { Do::Right } else { Do::Ok });
                let (_, value, help, changed) = m.label(Row::Group(g));
                assert_eq!((m.said, m.dirty, changed), ("", true, value != all[0]));
                assert!(lang::width(&help) < 150.0, "{help}");
                if value == all[0] {
                    break;
                }
                all.push(value);
            }
            assert_eq!(all.len(), if g == presets::PRESET { 5 } else { 4 });
            // Own values are one more entry, before the first one. They are kept when another one is selected.
            settings::step(single, 1);
            let own = m.label(Row::Group(g)).1;
            assert!(!all.contains(&own) && !shot(&mut m, &format!("{g}_own")).contains(OWN_KEPT));
            let mine = settings::value(single);
            m.act(Do::Right);
            assert_eq!(m.label(Row::Group(g)).1, first);
            assert!(shot(&mut m, &format!("{g}_kept")).contains(OWN_KEPT) && settings::value(single) != mine);
            m.act(Do::Left);
            assert_eq!((m.label(Row::Group(g)).1, settings::value(single)), (own.clone(), mine));
            // Delete selects the defaults, and keeps them too.
            m.act(Do::Default);
            assert_eq!((m.label(Row::Group(g)).1, m.said), (all[0].clone(), "Back to the default."));
            for _ in 0..all.len() {
                if m.label(Row::Group(g)).1 != first {
                    m.act(Do::Left);
                }
            }
            m.act(Do::Left);
            assert_eq!((m.label(Row::Group(g)).1, settings::value(single)), (own, mine));
        }
        // With the haptics left to the launcher the presets still set the triggers and the light bar, and state where the haptics
        // are turned on.
        settings::reset();
        let mut m = Menu { open: true, page: Page::Presets, ..CLOSED };
        assert!(shot(&mut m, "off").contains(NO_HAPTICS));
        m.act(Do::Right);
        assert_eq!((m.label(Row::Group(presets::PRESET)).1.as_str(), settings::value(s::PISTOL_STORY), settings::haptics()), ("minimal", 0, false));
        assert!(shot(&mut m, "off_minimal").contains(NO_HAPTICS));
        settings::reset();
    }

    /// The possible status texts of the haptics (haptics.rs).
    const NOTES: [&str; 6] = [
        "Playing.",
        "Playing, but a little late: the controller is Windows' default sound output.",
        "No sound output of the controller found. It needs the USB cable.",
        "Playing in place of your launcher's own.",
        "The controller has two channels in Windows: set it to four (quadraphonic).",
        "The controller's volume in Windows is low: turn it up for stronger haptics.",
    ];
    /// The status text during these tests.
    pub(super) static NOTE: Mutex<Option<&str>> = Mutex::new(None);

    #[test]
    fn the_haptics_switch_tells_how_they_are_doing() {
        let shot = |m: &mut Menu, name: &str| shot_of(m, &format!("haptics_{name}"));
        settings::reset();
        let mut m = Menu { open: true, page: Page::Haptics, ..CLOSED };
        // Off, the default: no status text, and the strength cannot be changed.
        *NOTE.lock().unwrap() = Some(NOTES[0]);
        let all = shot(&mut m, "off");
        assert!(all.contains("title: Haptics\n") && all.contains("row> Haptic feedback = Launcher's\n") && !all.contains(NOTES[0]), "{all}");
        m.act(Do::Down);
        let before = settings::text();
        for what in [Do::Left, Do::Right, Do::Ok, Do::Default] {
            m.act(what);
            assert_eq!((m.said, &m.said_of[..], m.dirty), (NEEDS, &[s::HAPTICS][..], false));
        }
        assert_eq!(settings::text(), before);
        shot(&mut m, "needs_strength");
        // On: the whole status text is shown.
        m.act(Do::Up);
        m.act(Do::Ok);
        for (n, note) in NOTES.into_iter().enumerate() {
            *NOTE.lock().unwrap() = Some(note);
            assert!(shot(&mut m, &n.to_string()).contains(&format!("more: {note}\n")), "{note}");
        }
        // The status text is shown for the switch only.
        m.act(Do::Down);
        m.act(Do::Right);
        let all = shot(&mut m, "strength");
        assert!(all.contains(" = 105% + 4/8\n") && !all.contains(NOTES[5]), "{all}");
        assert_eq!((settings::haptics(), settings::haptics_strength()), (true, 1.05));
        *NOTE.lock().unwrap() = None;
        settings::reset();
    }
}
