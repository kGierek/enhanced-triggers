//! The menu's choices: set by the menu on ViceHook's script thread, read where
//! reports to the pad are made, kept in `EnhancedTriggers.ini`.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use crate::swipe::{Act, Dir, OFFERED};
use crate::trigger::{Intensity, Options, Style};

pub(crate) struct Choice {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub choices: &'static [&'static str],
    pub default: u8,
}

const fn choice(key: &'static str, label: &'static str, choices: &'static [&'static str], default: u8, help: &'static str) -> Choice {
    Choice { key, label, help, choices, default }
}

const SWITCH: &[&str] = &["off", "on"];
const WHOSE: &[&str] = &["off", "unchanged", "enhanced"];
const WHOSE_HELP: &str = "Enhanced: this mod's. Unchanged: as without it. Off: both always free.";
const STRENGTHS: &[&str] = &["weak", "medium", "strong"];
const BUZZES: &[&str] = &["off", "light", "normal", "strong"];
const STRENGTH_HELP: &str = "How strong the resistance and clicks are here. Buzzes have their own options.";
const FREE_TRAVEL_HELP: &str = "How far L2 moves before the brake pushes back. 50%: the first half free.";
const ABS_HELP: &str = "When you brake so hard that a wheel is about to lock, L2 pulses, as with ABS.";

pub(crate) const STYLE: usize = 0;
pub(crate) const WEAPON_STRENGTH: usize = 1;
pub(crate) const PULL: usize = 2;
pub(crate) const FIRE: usize = 3;
pub(crate) const AIM: usize = 4;
pub(crate) const GRENADE: usize = 5;
pub(crate) const WHEEL: usize = 6;
pub(crate) const GAS: usize = 7;
pub(crate) const BRAKE: usize = 8;
pub(crate) const ABS: usize = 9;
pub(crate) const REVERSE: usize = 10;
pub(crate) const SIZE: usize = 11;
pub(crate) const PLACE: usize = 12;
pub(crate) const OPACITY: usize = 13;
pub(crate) const COLOURS: usize = 14;
pub(crate) const LANGUAGE: usize = 15;
pub(crate) const EMPTY: usize = 16;
pub(crate) const START_CAR: usize = 17;
pub(crate) const START_BIKE: usize = 18;
pub(crate) const GRIP: usize = 19;
pub(crate) const BRAKE_FROM: usize = 20;
pub(crate) const PEDALS: usize = 21;
pub(crate) const CAR_STRENGTH: usize = 22;
pub(crate) const BIKE_STRENGTH: usize = 23;
pub(crate) const BIKE_BRAKE: usize = 24;
pub(crate) const BIKE_ABS: usize = 25;
pub(crate) const BOAT_GAS: usize = 26;
pub(crate) const BOAT_ENGINE: usize = 27;
pub(crate) const GYM_STRENGTH: usize = 28;
pub(crate) const GYM: usize = 29;
pub(crate) const KETTLEBELL: usize = 30;
pub(crate) const GYM_BUZZ: usize = 31;
pub(crate) const GYM_HIT: usize = 32;
pub(crate) const GYM_LEGS: usize = 33;
pub(crate) const ROD: usize = 34;
pub(crate) const BITE: usize = 35;
pub(crate) const LINE_CUT: usize = 36;
pub(crate) const LEVERS: usize = 37;
pub(crate) const PLANE_ENGINE: usize = 38;
pub(crate) const AIR_START: usize = 39;
pub(crate) const HELI_UP: usize = 40;
pub(crate) const HELI_DOWN: usize = 41;
pub(crate) const LIMITER: usize = 42;
pub(crate) const LIMITER_AT: usize = 43;
pub(crate) const KICKDOWN: usize = 44;
pub(crate) const BIKE_KICKDOWN: usize = 45;
pub(crate) const REVERSE_NOTCH: usize = 46;
pub(crate) const REVERSE_NOTCH_AT: usize = 47;
pub(crate) const HEAVY_BRAKE: usize = 48;
pub(crate) const BURNOUT: usize = 49;
pub(crate) const AIR_FREE: usize = 50;
pub(crate) const LANDING: usize = 51;
pub(crate) const COUGH: usize = 52;
pub(crate) const LIMIT: usize = 53;
pub(crate) const BIKE_LIMITER: usize = 54;
pub(crate) const BIKE_LIMITER_AT: usize = 55;
pub(crate) const GEAR_SHIFT: usize = 56;
pub(crate) const GEAR_BRAKE: usize = 57;
pub(crate) const REFUEL: usize = 58;
pub(crate) const REFUEL_LEVER: usize = 59;
pub(crate) const BIKE_GEAR_SHIFT: usize = 60;
pub(crate) const BIKE_GEAR_BRAKE: usize = 61;
pub(crate) const REV_LIMIT: usize = 62;
pub(crate) const BIKE_REV_LIMIT: usize = 63;
pub(crate) const INFLATABLE: usize = 64;
pub(crate) const PEDAL_LIGHT: usize = 65;
pub(crate) const CHECK_UPDATES: usize = 66;

pub(crate) const RPM_LIGHT: usize = 67;
pub(crate) const LIGHT_GAS: usize = 68;
pub(crate) const LIGHT_BRAKE: usize = 69;
pub(crate) const LIGHT_SHIFT: usize = 70;
pub(crate) const LIGHT_LOW: usize = 71;
pub(crate) const LIGHT_MIDDLE: usize = 72;
pub(crate) const LIGHT_HIGH: usize = 73;
pub(crate) const SHIFT_BLINK: usize = 74;
pub(crate) const WEAK_LIGHT: usize = 75;
pub(crate) const WEAK_COLOUR: usize = 76;
pub(crate) const POLICE_LIGHT: usize = 77;
pub(crate) const POLICE_FIRST: usize = 78;
pub(crate) const POLICE_SECOND: usize = 79;
pub(crate) const TORCH_LIGHT: usize = 80;
pub(crate) const TORCH_COLOUR: usize = 81;
pub(crate) const PLACE_1: usize = 82;
pub(crate) const PLACE_2: usize = 83;
pub(crate) const PLACE_3: usize = 84;
pub(crate) const PLACE_4: usize = 85;
pub(crate) const LIGHT_BASE: usize = 86;
pub(crate) const LIGHT_BAR: usize = 87;
pub(crate) const STARS: usize = 88;
pub(crate) const STICKY: usize = 89;
pub(crate) const BOAT_LIGHT: usize = 90;
pub(crate) const HEALED: usize = 91;
pub(crate) const PLACE_5: usize = 92;
pub(crate) const PLACE_6: usize = 93;
pub(crate) const BOLT: usize = 94;
pub(crate) const ADRENALINE: usize = 95;
pub(crate) const DEATH: usize = 96;
pub(crate) const LIGHT_LEVEL: usize = 97;
pub(crate) const STORM_DARK: usize = 98;
pub(crate) const PLANE_LIGHT: usize = 99;
pub(crate) const HELI_LIGHT: usize = 100;
pub(crate) const THROTTLE_R2: usize = 101;
pub(crate) const THROTTLE_L2: usize = 102;
pub(crate) const BEACON: usize = 103;
pub(crate) const WATER_LIGHT: usize = 104;
pub(crate) const WATER_COLOUR: usize = 105;
pub(crate) const WATER_SWIM: usize = 106;
pub(crate) const WATER_BOAT: usize = 107;
pub(crate) const CHUTE: usize = 108;
pub(crate) const CHUTE_JOLT: usize = 109;
pub(crate) const KAYAK: usize = 110;
pub(crate) const BIKE_BRAKE_FROM: usize = 111;
pub(crate) const LOW_LEVEL: usize = 112;
pub(crate) const JASON: usize = 113;
pub(crate) const LUCIA: usize = 114;
pub(crate) const STAYS: usize = 115;
pub(crate) const JOINT: usize = 116;
pub(crate) const COCAINE: usize = 117;
pub(crate) const DOWNED: usize = 118;
pub(crate) const KILLED: usize = 119;
pub(crate) const PROFILE_DOWN: usize = 120;
pub(crate) const PROFILE_UP: usize = 121;
pub(crate) const LOVE_DOWN: usize = 122;
pub(crate) const LOVE_UP: usize = 123;
pub(crate) const FLASH_LEVEL: usize = 124;
pub(crate) const PLACE_7: usize = 125;
pub(crate) const PLACE_8: usize = 126;
pub(crate) const PLACE_9: usize = 127;
pub(crate) const PLACE_10: usize = 128;
pub(crate) const PLACE_11: usize = 129;
pub(crate) const PLACE_12: usize = 130;
pub(crate) const PLACE_13: usize = 131;
pub(crate) const PROFESSIONAL: usize = 132;
pub(crate) const HARDENED: usize = 133;
pub(crate) const VIOLENT: usize = 134;
pub(crate) const PSYCHO: usize = 135;
pub(crate) const IRREDEEMABLE: usize = 136;
pub(crate) const UP_DOWN: usize = 137;
pub(crate) const EACH_PROFILE: usize = 138;
pub(crate) const HANDS: usize = 139;
pub(crate) const HANDS_BEAT: usize = 140;
pub(crate) const SIREN: usize = 141;
/// In the order of [`Dir`].
pub(crate) const SWIPE_UP: usize = 142;
pub(crate) const SWIPE_DOWN: usize = 143;
pub(crate) const SWIPE_LEFT: usize = 144;
pub(crate) const SWIPE_RIGHT: usize = 145;
pub(crate) const SWIPE_FAR: usize = 146;
pub(crate) const HANDS_LIGHT: usize = 147;
/// The brightness of a single effect, as a share of the light bar's own brightness.
pub(crate) const LOVE_LEVEL: usize = 148;
pub(crate) const RPM_LEVEL: usize = 149;
pub(crate) const POLICE_LEVEL: usize = 150;
pub(crate) const HANDS_LEVEL: usize = 151;
pub(crate) const HAPTICS: usize = 152;
pub(crate) const HAPTICS_STRENGTH: usize = 153;
/// Each kind's own strength, in the order of haptics/kinds.rs, and that of the ordinary rumble.
pub(crate) const HAPTICS_STEPS: usize = 154;
pub(crate) const HAPTICS_FIGHTS: usize = 155;
pub(crate) const HAPTICS_SHOTS: usize = 156;
pub(crate) const HAPTICS_HANDLING: usize = 157;
pub(crate) const HAPTICS_EXPLOSIONS: usize = 158;
pub(crate) const HAPTICS_ENGINES: usize = 159;
pub(crate) const HAPTICS_ROAD: usize = 160;
pub(crate) const HAPTICS_CRASHES: usize = 161;
pub(crate) const HAPTICS_DOORS: usize = 162;
pub(crate) const HAPTICS_WATER: usize = 163;
pub(crate) const HAPTICS_WEATHER: usize = 164;
pub(crate) const HAPTICS_PARACHUTE: usize = 165;
pub(crate) const HAPTICS_PHONE: usize = 166;
pub(crate) const HAPTICS_OTHER: usize = 167;
pub(crate) const HAPTICS_RUMBLE: usize = 168;
pub(crate) const HAPTICS_FEEL: usize = 169;
/// The triggers with a weapon in hand: controlled by this mod, or left as they are without it. While
/// the mod controls them, the launcher's own weapon settings have no effect.
pub(crate) const GUNS: usize = 170;
/// That of our own rain (rain.rs).
pub(crate) const HAPTICS_RAIN: usize = 171;
/// Made by steps.rs, not by the title.
pub(crate) const HAPTICS_FOOTSTEPS: usize = 172;
/// That of our own snow (rain.rs).
pub(crate) const HAPTICS_SNOW: usize = 173;
/// Haptics strength of the snow under the player's feet (haptics/crunch.rs).
pub(crate) const HAPTICS_CRUNCH: usize = 174;
/// What matters more is felt, the rest gives way (haptics/order.rs); and which that is.
pub(crate) const HAPTICS_PRIORITY: usize = 175;
pub(crate) const FELT_1: usize = 176;
pub(crate) const FELT_2: usize = 177;
pub(crate) const FELT_3: usize = 178;
pub(crate) const FELT_4: usize = 179;
pub(crate) const FELT_5: usize = 180;
pub(crate) const FELT_6: usize = 181;
pub(crate) const FELT_7: usize = 182;
pub(crate) const FELT_8: usize = 183;
pub(crate) const FELT_9: usize = 184;
/// Whether rain is felt in a car: with the roof closed, and with the roof open.
pub(crate) const HAPTICS_CLOSED: usize = 185;
pub(crate) const HAPTICS_OPEN: usize = 186;
pub(crate) const HAPTICS_FALLS: usize = 187;
pub(crate) const HAPTICS_JUMPS: usize = 188;
pub(crate) const HAPTICS_MENUS: usize = 189;
pub(crate) const HAPTICS_JOG: usize = 190;
pub(crate) const HAPTICS_SPRINT: usize = 191;
pub(crate) const HAPTICS_HANDS: usize = 192;
/// Whose trigger effects each vehicle type uses: same as [`TRIGGERS`], for these types only.
pub(crate) const CARS: usize = 193;
pub(crate) const BIKES: usize = 194;
pub(crate) const BOATS: usize = 195;
pub(crate) const AIRCRAFT: usize = 196;

/// The gas pedal's resistance only while the car pulls away: a choice of [`GAS`].
const PULLING_AWAY: u8 = 3;
/// The title's own two stages: the last choice of [`GAS`] and of [`GRIP`].
const GAMES_GAS: u8 = 4;
const GAMES_GRIP: u8 = 5;

/// As `light::PALETTE`.
const COLOUR_NAMES: &[&str] = &["red", "orange", "yellow", "lime", "green", "mint", "cyan", "sky blue", "blue", "purple", "magenta", "pink", "white", "grey-blue", "lilac", "off"];
/// The light bar's brightness, every 5%.
const LEVELS: &[&str] = &[
    "0%", "5%", "10%", "15%", "20%", "25%", "30%", "35%", "40%", "45%", "50%", "55%", "60%", "65%", "70%", "75%", "80%", "85%", "90%", "95%", "100%",
];
/// The lightning colours (limited to colours that lightning has), and their positions in `light::PALETTE`.
const BOLT_NAMES: &[&str] = &["white", "sky blue", "blue", "purple", "off"];
const BOLT_COLOURS: [usize; BOLT_NAMES.len()] = [12, 7, 8, 9, 15];
/// The water colours: the available shades of blue, and their positions in `light::PALETTE`.
const WATER_NAMES: &[&str] = &["cyan", "sky blue", "blue"];
const WATER_COLOURS: [usize; WATER_NAMES.len()] = [6, 7, 8];
/// The light bar effects, in the order of `EFFECTS` in light.rs, from the first place on.
const LIGHTS: &[&str] = &[
    "dying", "low health", "hit markers", "criminal profile", "relationship", "character switch", "adrenaline", "joint and cocaine", "police chase", "driving", "underwater", "lightning", "flashlight",
];
/// The groups of haptics, in the order of haptics/order.rs; as the default has them, from the first place on.
pub(crate) const FELT: &[&str] = &[
    "explosions and crashes", "fights and falls", "gunshots", "weapon handling", "footsteps", "phone and menus", "engine and road", "water and parachute", "rain and snow",
];
const WITH_LAUNCHER: &[&str] = &["launcher's", "red", "orange", "yellow", "lime", "green", "mint", "cyan", "sky blue", "blue", "purple", "magenta", "pink", "white", "grey-blue", "lilac", "off"];

/// What a swipe can do: what the menu offers, then the ini's own, by the name it has there.
const OWN: &str = "own";
const SWIPES: [&str; OFFERED.len() + 1] = {
    let mut names = [OWN; OFFERED.len() + 1];
    let mut i = 0;
    while i < OFFERED.len() {
        names[i] = OFFERED[i].0;
        i += 1;
    }
    names
};

const SWIPE_HELP: &str = "Held for as long as the finger stays. Enter or X: set it to any button, several together, or a key.";
const ORDER_HELP: &str = "The bar shows the highest one that is active. Enter or X: save the order. Backspace or O: leave without saving.";
const FELT_HELP: &str = "What is higher is felt, what is lower gives way. Enter or X: save the order. Backspace or O: leave without saving.";
const SHARE_HELP: &str = "How bright it is, as a share of the bar's brightness.";
const RANK_HELP: &str = "Three flashes when the criminal profile becomes this one. Off: nothing is shown.";

/// The strength of one kind of haptics, in steps of 5%; the overall strength has no "off" and goes up to 200%.
const SHARES: &[&str] = &[
    "off", "5%", "10%", "15%", "20%", "25%", "30%", "35%", "40%", "45%", "50%", "55%", "60%", "65%", "70%", "75%", "80%", "85%", "90%", "95%", "100%",
    "105%", "110%", "115%", "120%", "125%", "130%", "135%", "140%", "145%", "150%", "155%", "160%", "165%", "170%", "175%", "180%", "185%", "190%", "195%", "200%",
    "205%", "210%", "215%", "220%", "225%", "230%", "235%", "240%", "245%", "250%", "255%", "260%", "265%", "270%", "275%", "280%", "285%", "290%", "295%", "300%",
];
/// When rain is felt in a car.
const IN_A_CAR: &[&str] = &["off", "until you drive off", "always"];
const TOGETHER: &[&str] = SHARES.split_at(1).1.split_at(40).0;
/// The factor that 100% of each kind stands for, relative to the level of the title or of this mod's generator:
/// tuned in game for a balanced overall result. In the order of haptics/kinds.rs, then the others.
const KINDS_ARE: [f32; crate::haptics::KINDS] = [0.75, 0.5, 0.25, 0.75, 0.25, 0.75, 0.25, 0.25, 0.75, 0.5, 0.25, 0.5, 1.0, 0.25, 0.5, 0.75, 0.2];
/// The menu haptics are five times as loud as the phone haptics, too strong in comparison.
const RUMBLE_IS: f32 = 0.25;
/// The click when the two characters' hands meet: 40% of the title's level.
const HANDS_ARE: f32 = 0.4;
const RAIN_IS: f32 = 0.25;
pub(crate) const FOOTSTEPS_ARE: f32 = 0.25;
const SNOW_IS: f32 = 0.5;
pub(crate) const CRUNCH_IS: f32 = 0.2;

pub(crate) const CHOICES: [Choice; 197] = [
    choice("triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("weapon_strength", "Resistance strength", STRENGTHS, 2, STRENGTH_HELP),
    choice("weapon_pull", "Firing: R2 resistance", &["off", "light", "by weapon", "unchanged"], 2,
        "By weapon: pistols, rifles and shotguns each feel different. Unchanged: as the game has it."),
    choice("weapon_fire", "Firing: R2 buzz", &["off", "light", "normal", "strong"], 2, "The shaking of R2 while an automatic weapon fires."),
    choice("weapon_aim", "Aiming: L2 resistance", &["off", "light", "by weapon"], 2, "By weapon: heavier weapons are felt earlier in the pull."),
    choice("grenade_click", "Grenade: R2 click", SWITCH, 1, "A small click at the very end of R2, like a pin being pulled."),
    choice("wheel_free", "Weapon wheel: L2 and R2 free", SWITCH, 1, "No resistance while L1 holds the weapon wheel open."),
    choice("throttle", "Car gas: R2 resistance", &["off", "light", "light, from half", "light, pulling away", "unchanged"], 2,
        "From half: the first half of R2 free. Pulling away: only until the car is moving fast. Unchanged: as the game has it (requested by YFTX04)."),
    choice("brake", "Brake: L2 resistance", &["off", "light", "medium", "firm"], 2, "Grows the further you press, like a real brake."),
    choice("abs_pulse", "ABS: L2 pulse", BUZZES, 1, ABS_HELP),
    choice("reverse", "Reversing: L2 like the gas", SWITCH, 1, "When L2 drives backwards it feels like the gas, not the brake."),
    choice("menu_size", "Size", &["70%", "80%", "90%", "100%", "110%", "120%", "130%"], 3, "How big this menu is."),
    choice("menu_place", "Position", &["top left", "bottom left", "middle", "top right", "bottom right"], 3, "Where this menu is on the screen."),
    choice("menu_opacity", "Background", &["40%", "60%", "75%", "90%", "100%"], 3, "How solid the menu's background is."),
    choice("menu_colours", "Colours", &["vice city", "sunset", "ocean", "palm", "plain"], 0, "The menu's colours."),
    choice("menu_language", "Language", crate::lang::CODES, 0, "The menu's language. Auto: as in Windows."),
    choice("empty_weapon_click", "No ammo: R2 click", SWITCH, 1, "A small click at the very end of R2 when you aim with no ammo left. While reloading R2 stays free. Off: no click."),
    choice("start_car", "Car start: two clicks", SWITCH, 1, "L2 and R2: light, with two clicks, like a key in the ignition."),
    choice("start_motorcycle", "Motorcycle start: kick", SWITCH, 1, "L2 and R2: a lever pushed by foot, heavier and heavier, then a click."),
    choice("motorcycle_throttle", "Motorcycle gas: R2 resistance", &["off", "light", "medium", "strong", "light, from half", "unchanged"], 4, "The spring of the throttle grip, jet skis too. From half: the first half of R2 free. Unchanged: as the game has it (requested by YFTX04)."),
    choice("brake_free_travel", "Brake: L2 free travel", &["20%", "30%", "40%", "50%"], 0, FREE_TRAVEL_HELP),
    choice("bicycle_pedals", "Bicycle: R2 resistance", &["off", "light", "light once it rolls"], 1, "Light once it rolls: heavier as you set off, lighter the faster you go."),
    choice("car_strength", "Resistance strength", STRENGTHS, 1, STRENGTH_HELP),
    choice("motorcycle_strength", "Resistance strength", STRENGTHS, 0, STRENGTH_HELP),
    choice("motorcycle_brake", "Brake: L2 resistance", &["off", "light", "medium", "firm"], 1, "Grows the further you press, like a real brake."),
    choice("motorcycle_abs_pulse", "ABS: L2 pulse", BUZZES, 1, ABS_HELP),
    choice("boat_throttle", "Boat: L2 and R2 resistance", &["off", "light", "light, from half", "medium"], 2, "The spring of the throttle lever: ahead on R2, back on L2. From half: the first half of the pull free."),
    choice("boat_engine_buzz", "Engine: R2 buzz", BUZZES, 0, "The engine at full throttle, until you go fast."),
    choice("gym_strength", "Resistance strength", &["off", "light weight baby", "medium", "yeah buddy"], 2, "How heavy the weights and the kettlebell feel. Off: no resistance, only the buzzes and jolts below."),
    choice("gym_weights", "Weights: L2 and R2 resistance", &["off", "unchanged", "growing"], 2, "Growing: the slower a rep goes up, the harder the next one."),
    choice("gym_kettlebell", "Kettlebell: L2 and R2 resistance", SWITCH, 1, "The game itself gives nothing here."),
    choice("gym_struggle_buzz", "Too heavy: L2 and R2 buzz", BUZZES, 2, "When a weight is too heavy, or your arms get tired."),
    choice("gym_hit_jolt", "Hit by the bar: jolt", BUZZES, 2, "When you let a weight down too fast."),
    choice("gym_leg_jolt", "Leg machines: short jolt", SWITCH, 1, "When you let go of a leg extension and the weight falls back."),
    choice("fishing_rod", "Rod: L2 and R2 resistance", SWITCH, 1, "L2 holds the rod, R2 gets heavier the further you pull back."),
    choice("fishing_bite", "Bite: jolt", BUZZES, 2, "A light tremble: too early. A strong jolt: press R2."),
    choice("fishing_line_cut", "Cutting the line: two snips", SWITCH, 1, "When you cut the line with circle."),
    choice("plane_levers", "Plane: L2 and R2 resistance", &["off", "light", "medium"], 1, "R2 pushes the throttle forward, L2 back."),
    choice("plane_engine_buzz", "Take-off: R2 buzz", BUZZES, 1, "Plane: the engine at full throttle, until you go fast. Helicopter: the rotor, until just after you lift off."),
    choice("plane_start", "Engine start: R2", SWITCH, 1, "Plane: a lever pushed forward. Helicopter: a switch that clicks."),
    choice("helicopter_up", "Helicopter: R2 resistance", &["off", "light", "medium", "firm"], 1, "The lever at the seat, pulled up to climb."),
    choice("helicopter_down", "Helicopter: L2 resistance", &["off", "light", "medium", "firm"], 1, "The same lever, lowered to descend."),
    choice("speed_limiter", "Speed limiter: R2 notch", &["off", "on", "firm"], 0, "A bump in R2's pull, where you choose below. In VODKA builds with the PS5 limiter, R2 held there keeps the speed limit. Requested by Negpa."),
    choice("speed_limiter_at", "Speed limiter: notch at", &["30%", "40%", "50%", "60%", "70%", "80%", "90%"], 4, "Where the notch is in R2's pull. 70%: as on the PS5."),
    choice("kickdown_click", "Speed limiter: kickdown tap", &["off", "light", "strong"], 0, "A short tap when R2 passes the notch and the limit lets go."),
    choice("motorcycle_kickdown", "Kickdown tap", &["with the limiter", "off", "light", "strong"], 1, "A short tap when R2 passes the notch, or reaches full gas without one. With the limiter: light, only while the notch is on."),
    choice("reverse_notch", "Reversing: L2 notch", &["as R2", "off", "on", "firm"], 0, "A notch like R2's while L2 drives backwards. As R2: as strong as the speed limiter's; none while that is off."),
    choice("reverse_notch_at", "Reversing: L2 notch at", &["as R2", "30%", "40%", "50%", "60%", "70%", "80%", "90%"], 0, "Where L2's notch is. As R2: where the speed limiter's notch is."),
    choice("heavy_brake", "Trucks and buses: brake", &["as a car", "firmer", "much firmer"], 1, "Trucks, buses, construction, fire and army vehicles brake heavier on L2."),
    choice("burnout_buzz", "Burnout: R2 buzz", BUZZES, 2, "R2 shakes while the wheels spin in place, the harder the further it is pulled. Motorcycles too."),
    choice("air_free", "In the air: L2 and R2 free", SWITCH, 1, "In a jump the wheels turn freely: no resistance until they touch down."),
    choice("landing_jolt", "Landing: jolt", BUZZES, 2, "A short thump in both triggers when the car comes down from a jump."),
    choice("damaged_engine", "Damaged engine: R2 coughs", &["off", "rarely", "sometimes", "often"], 0, "Below half its health the engine coughs on the gas, more often the worse it is. Motorcycles too."),
    choice("top_speed_buzz", "Top speed: R2 buzz", &["off", "short", "constant"], 0, "At full gas, when the speed rises no more; motorcycles too. Short: once, and again only after you let off the gas."),
    choice("motorcycle_limiter", "Speed limiter: R2 notch", &["as cars", "off", "on", "firm"], 0, "The speed limiter's notch on the throttle grip. As cars: as set under Cars > Gas."),
    choice("motorcycle_limiter_at", "Speed limiter: notch at", &["as cars", "30%", "40%", "50%", "60%", "70%", "80%", "90%"], 0, "Where the notch is on the grip. As cars: as set under Cars > Gas."),
    choice("gear_shift", "Gear change: on the gas", BUZZES, 1, "A gear change on the gas: R2 lets go, snaps back and buzzes, like a gear clicking in."),
    choice("gear_shift_braking", "Gear change: while braking", BUZZES, 0, "A gear change while you brake: the same on L2."),
    choice("refuel_buzz", "Refuelling: R2 buzz", &["off", "normal", "strong"], 1, "At the pump, R2 buzzes as the petrol flows while you hold it. Full tank: it stops with a knock."),
    choice("refuel_lever", "Refuelling: R2 resistance instead", &["off", "light", "medium", "firm"], 0, "Instead of the buzz, R2 pushes back like the nozzle's lever: felt as you press it, not as the petrol flows. A trigger can do one or the other, not both."),
    choice("motorcycle_gear_shift", "Gear change: on the gas", BUZZES, 1, "A motorcycle's gear change on the gas: the throttle lets go for a moment and snaps back, like a quickshifter's cut."),
    choice("motorcycle_gear_shift_braking", "Gear change: while braking", BUZZES, 0, "A motorcycle's gear change while you brake: the same on L2."),
    choice("rev_limiter_buzz", "Rev limiter: R2 buzz", BUZZES, 2,
        "While the engine is held at its redline, as on a steep hill; not in top gear. A burnout has its own buzz. In reverse: on L2."),
    choice("motorcycle_rev_limiter_buzz", "Rev limiter: R2 buzz", BUZZES, 2,
        "A motorcycle's engine held at its redline with the gas down."),
    choice("inflatables", "Inflatables: L2 and R2", &["off", "light, from half", "light", "medium", "firm", "buzz", "strong buzz"], 1,
        "The flamingo and the towring. Resistance on both triggers, or a buzz in R2 as you paddle. Off: as the game has it."),
    choice("full_pedal_light", "Full gas or brake: light bar blinks", &["off", "light", "strong"], 0,
        "At full gas or full brake the light bar blinks in the colour set below. Light: it dims in between. Strong: it goes dark."),
    choice("check_updates", "Check for updates", SWITCH, 1,
        "At start-up, asks GitHub once whether a newer version is out. If so, a short notice is shown in the game."),
    choice("rpm_light", "Engine speed: light bar", &["off", "shift light", "colours", "both"], 3,
        "Shift light: a blink near the redline, while there is a gear to shift up to. Colours: the three below, by the revs. Both: together."),
    choice("gas_light_colour", "Full gas: colour", WITH_LAUNCHER, 1, "The colour it blinks in. Launcher's: the one your launcher shows."),
    choice("brake_light_colour", "Full brake: colour", WITH_LAUNCHER, 2, "The colour it blinks in. Launcher's: the one your launcher shows."),
    choice("shift_light_colour", "Shift light: colour", COLOUR_NAMES, 0, "The colour the shift light blinks in."),
    choice("revs_low_colour", "Low revs: colour", COLOUR_NAMES, 2, "The bar goes from the first of these three colours through the second to the third as the engine speeds up."),
    choice("revs_middle_colour", "Middle revs: colour", COLOUR_NAMES, 1, "The bar goes from the first of these three colours through the second to the third as the engine speeds up."),
    choice("revs_high_colour", "High revs: colour", COLOUR_NAMES, 0, "The bar goes from the first of these three colours through the second to the third as the engine speeds up."),
    choice("shift_light_blink", "Shift light: blink", &["light", "strong"], 0, "Light: it dims between the flashes. Strong: it goes dark."),
    choice("low_health_light", "Low health: light bar pulses", &["off", "under 20%", "under 30%", "under 40%"], 1, "The bar pulses slowly while your health is below this. On its own, health comes back only to about 50%."),
    choice("low_health_colour", "Low health: colour", COLOUR_NAMES, 0, "The colour it pulses in."),
    choice("police_light", "Police chase: light bar", SWITCH, 1, "Two colours in turn, like their lights: a few quick ones as it begins, then slower, and slower still while they have lost you."),
    choice("police_first_colour", "First colour", COLOUR_NAMES, 0, "The two colours in turn while the police are after you."),
    choice("police_second_colour", "Second colour", COLOUR_NAMES, 8, "The two colours in turn while the police are after you."),
    choice("flashlight_light", "Flashlight: light bar", SWITCH, 1, "The bar shines steadily while your flashlight is on."),
    choice("flashlight_colour", "Flashlight: colour", COLOUR_NAMES, 12, "The colour while your flashlight is on."),
    choice("light_priority_1", "1st place", LIGHTS, 0, ORDER_HELP),
    choice("light_priority_2", "2nd place", LIGHTS, 1, ORDER_HELP),
    choice("light_priority_3", "3rd place", LIGHTS, 2, ORDER_HELP),
    choice("light_priority_4", "4th place", LIGHTS, 3, ORDER_HELP),
    choice("light_bar_colour", "Default colour", WITH_LAUNCHER, 16, "The bar's colour when no effect is on. Launcher's: the one your launcher shows."),
    choice("light_bar", "Light bar", &["on", "launcher's", "off"], 0, "On: the effects below. Launcher's: this mod leaves the bar alone. Off: always dark, whatever is set below."),
    choice("wanted_stars", "Wanted stars: small lights", SWITCH, 1, "The five small lights under the touchpad show the stars, dim in the map's outer circle while a crime is only reported. At six the middle one blinks; all blink once the police lose you."),
    choice("sticky_bomb_button", "Sticky bomb: R2 button", SWITCH, 1, "Free, then a click at the very end as the bomb is armed; after it R2 pushes back while you let go, like a button's spring."),
    choice("boat_light", "Boats: light bar", &["off", "engine speed", "speed", "throttle"], 0, "Engine speed, speed: the Engine speed page's colours. Throttle: the further you pull, the brighter. Off: the default colour."),
    choice("healed_colour", "Healed to half: colour", COLOUR_NAMES, 4, "Shown for a moment when your health is back at 50% after it was under 40%. Off: nothing is shown."),
    choice("light_priority_5", "5th place", LIGHTS, 4, ORDER_HELP),
    choice("light_priority_6", "6th place", LIGHTS, 5, ORDER_HELP),
    choice("lightning_colour", "Lightning: colour", BOLT_NAMES, 0, "With each flash of lightning in the sky the bar flashes and fades. Off: it does not."),
    choice("adrenaline_colour", "Adrenaline: colour", COLOUR_NAMES, 2, "Shown for as long as an adrenaline shot, cocaine or a joint works. Off: nothing is shown."),
    choice("death_colour", "Death: heartbeat colour", COLOUR_NAMES, 0, "Three last heartbeats as your character dies, each fainter than the one before. Off: nothing is shown."),
    choice("light_bar_brightness", "Brightness", LEVELS, 20, "How bright the light bar is, with an effect or without one. 0%: always dark."),
    choice("storm_dark", "Storm: bar goes dark", SWITCH, 1, "While there is lightning in the sky the default colour goes dark, so the flashes stand out. It is back 20 seconds after the last one."),
    choice("plane_light", "Planes: light bar", &["off", "engine speed", "speed", "throttle", "beacon"], 0, "Engine speed, speed: the Engine speed page's colours. Throttle: the further you pull, the brighter. Beacon: a flash a second."),
    choice("helicopter_light", "Helicopters: light bar", &["off", "speed", "throttle", "beacon"], 0, "Speed: the Engine speed page's colours. Throttle: the further you pull, the brighter. Beacon: a flash a second."),
    choice("throttle_r2_colour", "Throttle: R2 colour", COLOUR_NAMES, 7, "While R2 is pulled: ahead, or up in a helicopter."),
    choice("throttle_l2_colour", "Throttle: L2 colour", COLOUR_NAMES, 1, "While L2 is pulled: back, or down in a helicopter."),
    choice("beacon_colour", "Beacon: colour", COLOUR_NAMES, 0, "The colour of its flash. On real aircraft it is red."),
    choice("underwater_light", "Underwater: light bar", SWITCH, 1, "Under water the bar shines in the colour below instead of the default colour."),
    choice("underwater_colour", "Underwater: colour", WATER_NAMES, 0, "The colour of the water."),
    choice("underwater_swimming", "Also while swimming", SWITCH, 0, "At the surface too."),
    choice("underwater_boat", "Also in a boat", SWITCH, 0, "In boats, on jet skis and in whatever you paddle too."),
    choice("parachute_lines", "Parachute: L2 and R2 resistance", &["off", "light, from half", "light", "medium", "firm"], 1, "L2 pulls the left line down, R2 the right one: heavier the further you pull. From half: the first half of the pull free."),
    choice("parachute_jolt", "Parachute opens: jolt", BUZZES, 2, "A tug in both triggers as the canopy catches the air."),
    choice("kayak", "Kayak: L2 and R2 resistance", &["off", "light, from half", "light", "medium", "firm"], 1,
        "Both triggers push back as you paddle. From half: the first half of the pull free. Off: as the game has it."),
    choice("motorcycle_brake_free_travel", "Brake: L2 free travel", &["20%", "30%", "40%", "50%"], 0, FREE_TRAVEL_HELP),
    choice("revs_low_brightness", "Low revs: brightness", LEVELS, 14, "How bright the bar is at low revs, as a share of its brightness. From the middle revs on it has all of it."),
    choice("jason_colour", "Switch to Jason: colour", COLOUR_NAMES, 7, "Shown for a moment when you switch to this character, load a game with it or come back after dying. Off: nothing is shown."),
    choice("lucia_colour", "Switch to Lucia: colour", COLOUR_NAMES, 10, "Shown for a moment when you switch to this character, load a game with it or come back after dying. Off: nothing is shown."),
    choice("character_colour_stays", "Keep the colour", SWITCH, 0, "The character's colour stays, in place of the default colour. Every other effect goes before it."),
    choice("joint_colour", "Joint: colour", COLOUR_NAMES, 4, "Shown while you smoke it, until it works. Off: nothing is shown."),
    choice("cocaine_colour", "Cocaine: colour", COLOUR_NAMES, 12, "Shown while you take it, until the adrenaline sets in. Off: nothing is shown."),
    choice("downed_colour", "Downed: colour", COLOUR_NAMES, 2, "A flash when someone you shot can no longer fight but is alive, like the mark at the crosshair. Off: nothing is shown."),
    choice("killed_colour", "Killed: colour", COLOUR_NAMES, 0, "A flash when you kill someone you aimed at, like the mark at the crosshair. Off: nothing is shown."),
    choice("profile_down_colour", "Down: colour", COLOUR_NAMES, 9, "The game's purple devil: a violent action. Off: nothing is shown."),
    choice("profile_up_colour", "Up: colour", COLOUR_NAMES, 7, "The game's yellow devil: a professional action. Off: nothing is shown."),
    choice("relationship_down_colour", "Relationship down: colour", COLOUR_NAMES, 13, "The broken heart: Jason and Lucia drift apart. Down a whole level: three flashes. Off: nothing is shown."),
    choice("relationship_up_colour", "Relationship up: colour", COLOUR_NAMES, 11, "The pink heart: Jason and Lucia grow closer. Up a whole level: three flashes. Off: nothing is shown."),
    choice("flash_brightness", "Flashes: brightness", LEVELS, 20, "How bright these flashes are, as a share of the bar's brightness."),
    choice("light_priority_7", "7th place", LIGHTS, 6, ORDER_HELP),
    choice("light_priority_8", "8th place", LIGHTS, 7, ORDER_HELP),
    choice("light_priority_9", "9th place", LIGHTS, 8, ORDER_HELP),
    choice("light_priority_10", "10th place", LIGHTS, 9, ORDER_HELP),
    choice("light_priority_11", "11th place", LIGHTS, 10, ORDER_HELP),
    choice("light_priority_12", "12th place", LIGHTS, 11, ORDER_HELP),
    choice("light_priority_13", "13th place", LIGHTS, 12, ORDER_HELP),
    choice("professional_colour", "Professional: colour", COLOUR_NAMES, 2, RANK_HELP),
    choice("hardened_colour", "Hardened: colour", COLOUR_NAMES, 1, RANK_HELP),
    choice("violent_colour", "Violent: colour", COLOUR_NAMES, 9, RANK_HELP),
    choice("psycho_colour", "Psycho: colour", COLOUR_NAMES, 14, RANK_HELP),
    choice("irredeemable_colour", "Irredeemable: colour", COLOUR_NAMES, 13, RANK_HELP),
    choice("profile_up_down", "Up and down", SWITCH, 1, "One flash as the profile goes up or down, three as it becomes another one."),
    choice("profile_colours", "Separate colours", SWITCH, 0, "One flash as the profile goes up or down, and three as it becomes another one, in a colour of its own."),
    choice("hold_hands", "Hold hands: R2 resistance", &["off", "light, from 90%", "light, from 80%", "light, from 70%", "light, from half", "light", "medium"], 1, "A soft squeeze while Jason and Lucia hold hands. From 70%: only at the end of the pull."),
    choice("hold_hands_heartbeat", "Heartbeat: R2", BUZZES, 0, "A heartbeat in R2 for as long as they hold hands."),
    choice("siren_light", "Your own siren: light bar", &["off", "for a moment", "while it is on"], 1, "The two colours in turn. For a moment: a few quick ones as you turn the siren on. While it is on: all the time."),
    choice("swipe_up", "Swipe up", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_down", "Swipe down", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_left", "Swipe left", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_right", "Swipe right", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_length", "Swipe length", &["short", "medium", "long"], 1, "How far the finger has to go. Longer: no swipe by accident."),
    choice("hold_hands_light", "Heartbeat: light bar", SWITCH, 0, "Vice City's pink and cyan in turn, in time with the heart, while they hold hands. Whatever else the bar has to show comes first."),
    choice("relationship_brightness", "Relationship: brightness", LEVELS, 20, "How bright these two are beside the other flashes. 100%: as bright."),
    choice("rpm_brightness", "Engine speed: brightness", LEVELS, 20, SHARE_HELP),
    choice("police_brightness", "Police chase: brightness", LEVELS, 20, SHARE_HELP),
    choice("hold_hands_light_brightness", "Heartbeat: brightness", LEVELS, 20, SHARE_HELP),
    choice("haptics", "Haptic feedback", &["launcher's", "on"], 0, "The vibration the game has on the PS5, felt through the controller's own actuators. It needs the USB cable."),
    choice("haptics_strength", "Strength", TOGETHER, 19, "How strong all of it is together."),
    choice("haptics_steps", "Landings", SHARES, 20, "After a jump or a fall. The higher, the harder."),
    choice("haptics_fights", "Fights", SHARES, 20, "Punches, being hit, and the wind in a free fall."),
    choice("haptics_shots", "Gunshots", SHARES, 20, "Every shot, also from a vehicle's own guns."),
    choice("haptics_weapon_handling", "Weapon handling", SHARES, 20, "Drawing a weapon, reloading it, throwing."),
    choice("haptics_explosions", "Explosions", SHARES, 20, "Grenades, rockets, burning vehicles."),
    choice("haptics_engines", "Engines", SHARES, 20, "Of everything that drives, sails or flies."),
    choice("haptics_road", "Road and suspension", SHARES, 20, "Bumps, kerbs, tyres and gravel."),
    choice("haptics_crashes", "Crashes", SHARES, 20, "Vehicles and things that hit each other or break."),
    choice("haptics_doors", "Doors", SHARES, 20, "Getting in and out."),
    choice("haptics_water", "Water", SHARES, 20, "Swimming, and waves under a boat."),
    choice("haptics_weather", "Thunder", SHARES, 20, "Near and far."),
    choice("haptics_parachute", "Parachute", SHARES, 20, "The canopy and its lines."),
    choice("haptics_phone", "Phone", SHARES, 20, "The phone, and the weapon wheel."),
    choice("haptics_other", "Everything else", SHARES, 20, "What is none of the others."),
    choice("haptics_rumble", "Ordinary vibration", SHARES, 20, "What the game does on any controller, mixed in with the rest."),
    choice("haptics_feel", "Feel", &["soft", "smooth", "detailed", "raw"], 1, "Smooth: low, round pushes, without the buzzing. Raw: everything as the game has it."),
    choice("weapon_triggers", "Weapon triggers", &["unchanged", "enhanced"], 1, "Enhanced: this mod's. Unchanged: as without it, so your launcher's own settings for guns work. Vehicles and the rest stay this mod's."),
    choice("haptics_rain", "Rain", SHARES, 20, "Drops on you, on the roof of a car, on a motorcycle."),
    choice("haptics_footsteps", "Steps: walking", SHARES, 20, "Each step you take, left and right."),
    choice("haptics_snow", "Snow", SHARES, 20, "Soft flakes on you, and on a motorcycle."),
    choice("haptics_crunch", "Steps: in snow", SHARES, 20, "Your steps where snow lies, instead of the strengths above."),
    choice("haptics_priority", "Priority", SWITCH, 1, "What matters more is felt, the rest gives way."),
    choice("haptics_priority_1", "1st place", FELT, 0, FELT_HELP),
    choice("haptics_priority_2", "2nd place", FELT, 1, FELT_HELP),
    choice("haptics_priority_3", "3rd place", FELT, 2, FELT_HELP),
    choice("haptics_priority_4", "4th place", FELT, 3, FELT_HELP),
    choice("haptics_priority_5", "5th place", FELT, 4, FELT_HELP),
    choice("haptics_priority_6", "6th place", FELT, 5, FELT_HELP),
    choice("haptics_priority_7", "7th place", FELT, 6, FELT_HELP),
    choice("haptics_priority_8", "8th place", FELT, 7, FELT_HELP),
    choice("haptics_priority_9", "9th place", FELT, 8, FELT_HELP),
    choice("haptics_rain_closed", "Rain: closed car", IN_A_CAR, 1, "The rain on the roof over you. Until you drive off: only while the car stands."),
    choice("haptics_rain_open", "Rain: open car", IN_A_CAR, 2, "Rain and snow on you in a car without a roof, or with its roof down."),
    choice("haptics_falls", "Falling over", SHARES, 20, "Your body on the ground."),
    choice("haptics_jumps", "Jumps", SHARES, 20, "Taking off, and climbing."),
    choice("haptics_menus", "Menus", SHARES, 20, "The pause menu and the map."),
    choice("haptics_jogging", "Steps: fast walk", SHARES, 20, "Each step of a fast walk, left and right."),
    choice("haptics_running", "Steps: running", SHARES, 20, "Each step as you run, left and right."),
    choice("haptics_hands", "Holding hands", SHARES, 20, "A short click as Jason's and Lucia's hands meet."),
    choice("car_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("motorcycle_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("boat_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("plane_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
];

static VALUES: [AtomicU8; CHOICES.len()] = {
    let mut v = [const { AtomicU8::new(0) }; CHOICES.len()];
    let mut i = 0;
    while i < CHOICES.len() {
        v[i] = AtomicU8::new(CHOICES[i].default);
        i += 1;
    }
    v
};
pub(crate) fn value(i: usize) -> u8 {
    VALUES[i].load(Relaxed)
}

/// Two that do not go together: turning one on turns the other off.
const PAIRS: [(usize, usize); 3] = [
    // The fuel flow vibration and the lever resistance: R2 plays only one of the two (0.1.111).
    (REFUEL, REFUEL_LEVER),
    // The light bar with the gas or brake pedal fully pressed, and the light bar by engine speed (0.2.5).
    (PEDAL_LIGHT, RPM_LIGHT),
    // Only one of the two can be on.
    (UP_DOWN, EACH_PROFILE),
];

/// Whether `i` is on, for [`PAIRS`].
pub(crate) fn is_on(i: usize) -> bool {
    value(i) != 0
}

/// What a choice turned off, and as what it was.
pub(crate) type Off = Vec<(usize, u8)>;

/// `i` on: what does not go with it (see [`PAIRS`]) off. Those that were on.
fn others_off(i: usize) -> Off {
    if !is_on(i) {
        return Off::new();
    }
    let others = PAIRS.iter().filter_map(|&(a, b)| if i == a { Some(b) } else if i == b { Some(a) } else { None });
    others.filter(|&j| is_on(j)).map(|j| (j, VALUES[j].swap(0, Relaxed))).collect()
}

/// What a choice had turned off, as it was before, where it is still off.
pub(crate) fn give_back(off: &Off) {
    off.iter().filter(|o| !is_on(o.0)).for_each(|&(i, v)| VALUES[i].store(v, Relaxed));
}

/// [`TRIGGERS`] and its like: this mod's.
const ENHANCED: u8 = 2;

/// The switch of the vehicles that this option is for; two where motorcycles go by the cars'.
fn whose(i: usize) -> Option<&'static [usize]> {
    Some(match i {
        LIMITER | LIMITER_AT | KICKDOWN | LIMIT | COUGH | BURNOUT => &[CARS, BIKES],
        CAR_STRENGTH | GAS | REVERSE | REVERSE_NOTCH | REVERSE_NOTCH_AT | BRAKE | BRAKE_FROM | ABS | HEAVY_BRAKE | START_CAR | GEAR_SHIFT | GEAR_BRAKE | REV_LIMIT | AIR_FREE | LANDING => &[CARS],
        BIKE_STRENGTH | GRIP | BIKE_LIMITER | BIKE_LIMITER_AT | BIKE_KICKDOWN | BIKE_BRAKE | BIKE_BRAKE_FROM | BIKE_ABS | START_BIKE | BIKE_GEAR_SHIFT | BIKE_GEAR_BRAKE | BIKE_REV_LIMIT | PEDALS => &[BIKES],
        BOAT_GAS | BOAT_ENGINE | KAYAK | INFLATABLE => &[BOATS],
        AIR_START | LEVERS | PLANE_ENGINE | HELI_UP | HELI_DOWN => &[AIRCRAFT],
        _ => return None,
    })
}

/// The other option that must be on for option `i` to have an effect now; None: it already has one. The
/// menu does not allow an option without effect to be changed (no kickdown tap without the notch).
pub(crate) fn needs(i: usize) -> Option<usize> {
    let o = options();
    let (works, other) = match i {
        _ if whose(i).is_some_and(|of| of.iter().all(|&of| value(of) != ENHANCED)) => (false, whose(i)?[0]),
        KICKDOWN => (o.notch > 0, LIMITER),
        // Where R2's notch is: L2's and a motorcycle's may be told to follow it.
        LIMITER_AT => {
            let l2 = o.reverse && o.reverse_notch > 0 && value(REVERSE_NOTCH_AT) == 0;
            (o.notch > 0 || l2 || o.bike_notch > 0 && value(BIKE_LIMITER_AT) == 0, LIMITER)
        }
        REVERSE_NOTCH => (o.reverse, REVERSE),
        REVERSE_NOTCH_AT if !o.reverse => (false, REVERSE),
        REVERSE_NOTCH_AT => (o.reverse_notch > 0, REVERSE_NOTCH),
        BRAKE_FROM | HEAVY_BRAKE => (o.brake > 0, BRAKE),
        BIKE_BRAKE_FROM => (o.bike_brake > 0, BIKE_BRAKE),
        BIKE_LIMITER_AT => (o.bike_notch > 0, BIKE_LIMITER),
        GYM | KETTLEBELL => (o.gym_strength != Intensity::Off, GYM_STRENGTH),
        GYM_LEGS => (o.gym_hit > 0, GYM_HIT),
        _ if on_the_bar(i) && !lights() => (false, LIGHT_BAR),
        LIGHT_GAS | LIGHT_BRAKE => (value(PEDAL_LIGHT) != 0, PEDAL_LIGHT),
        SHIFT_BLINK | LIGHT_SHIFT => (matches!(value(RPM_LIGHT), 1 | 3), RPM_LIGHT),
        // The boats' and the aircraft's engine speed and speed have the same three colours.
        LIGHT_LOW..=LIGHT_HIGH | LOW_LEVEL => (value(RPM_LIGHT) >= 2 || crafts(&["engine speed", "speed"]), RPM_LIGHT),
        RPM_LEVEL => (value(RPM_LIGHT) != 0 || crafts(&["engine speed", "speed"]), RPM_LIGHT),
        THROTTLE_R2 | THROTTLE_L2 => (crafts(&["throttle"]), BOAT_LIGHT),
        BEACON => (crafts(&["beacon"]), PLANE_LIGHT),
        WEAK_COLOUR => (value(WEAK_LIGHT) != 0, WEAK_LIGHT),
        POLICE_FIRST | POLICE_SECOND | POLICE_LEVEL => (value(POLICE_LIGHT) != 0 || value(SIREN) != 0, POLICE_LIGHT),
        HANDS_LEVEL if lights() => (value(HANDS_LIGHT) != 0, HANDS_LIGHT),
        HANDS_LIGHT | HANDS_LEVEL => (lights(), LIGHT_BAR),
        TORCH_COLOUR => (value(TORCH_LIGHT) != 0, TORCH_LIGHT),
        WATER_COLOUR | WATER_SWIM | WATER_BOAT => (value(WATER_LIGHT) != 0, WATER_LIGHT),
        FLASH_LEVEL => (crate::light::Flash::ALL.into_iter().any(flash_light), DOWNED),
        LOVE_LEVEL => ([crate::light::Flash::LoveDown, crate::light::Flash::LoveUp].into_iter().any(flash_light), LOVE_UP),
        SWIPE_FAR => (swipes(), SWIPE_UP),
        STAYS => (has_colour(JASON) || has_colour(LUCIA), JASON),
        // What a storm darkens: the default colour or the one that stays in its place, and the
        // water's at the surface.
        STORM_DARK => (has_colour(LIGHT_BASE) || value(STAYS) != 0 && (has_colour(JASON) || has_colour(LUCIA)) || value(WATER_LIGHT) != 0 && (value(WATER_SWIM) != 0 || value(WATER_BOAT) != 0), LIGHT_BASE),
        HAPTICS_STRENGTH..=HAPTICS_FEEL | HAPTICS_RAIN..=HAPTICS_PRIORITY => (haptics(), HAPTICS),
        FELT_1..=FELT_9 if haptics() => (value(HAPTICS_PRIORITY) != 0, HAPTICS_PRIORITY),
        FELT_1..=FELT_9 => (false, HAPTICS),
        // An open car has snow too.
        HAPTICS_CLOSED if haptics() => (value(HAPTICS_RAIN) != 0, HAPTICS_RAIN),
        HAPTICS_OPEN if haptics() => (value(HAPTICS_RAIN) != 0 || value(HAPTICS_SNOW) != 0, HAPTICS_RAIN),
        HAPTICS_CLOSED..=HAPTICS_HANDS => (haptics(), HAPTICS),
        WEAPON_STRENGTH | PULL | FIRE | EMPTY | AIM | GRENADE | STICKY | WHEEL => (o.guns, GUNS),
        _ => return None,
    };
    (!works).then_some(other)
}

/// The switch that option `i` belongs to: the row of `i` is directly below the switch and is present
/// only while the switch is on. The selected value is kept.
pub(crate) fn under(i: usize) -> Option<usize> {
    match i {
        PROFILE_UP | PROFILE_DOWN => Some(UP_DOWN),
        PROFESSIONAL..=IRREDEEMABLE => Some(EACH_PROFILE),
        _ => None,
    }
}

pub(crate) fn folded(i: usize) -> bool {
    // The player's actions trigger a flash with either of the two options: the options differ
    // only in the colour of a new profile.
    let either = matches!(i, PROFILE_UP | PROFILE_DOWN) && value(EACH_PROFILE) != 0;
    !either && under(i).is_some_and(|switch| value(switch) == 0)
}

/// As what the choice that `i` [`needs`] has to be set, where it being on is not enough: the
/// row for it, or one of several such rows, is on the same page, above `i`.
pub(crate) fn needs_as(i: usize) -> Option<&'static str> {
    if needs(i) == Some(LIGHT_BAR) {
        return None;
    }
    Some(match i {
        SHIFT_BLINK | LIGHT_SHIFT => "shift light",
        LIGHT_LOW..=LIGHT_HIGH | LOW_LEVEL => "colours",
        THROTTLE_R2 | THROTTLE_L2 => "throttle",
        BEACON => "beacon",
        WEAPON_STRENGTH | PULL | FIRE | EMPTY | AIM | GRENADE | STICKY | WHEEL => "enhanced",
        _ if matches!(needs(i), Some(CARS..=AIRCRAFT)) => "enhanced",
        _ => return None,
    })
}

/// Every choice of the light bar's pages but its own switch, the first there.
pub(crate) fn on_the_bar(i: usize) -> bool {
    matches!(i, PEDAL_LIGHT | RPM_LIGHT..=LIGHT_BASE | STARS | BOAT_LIGHT..=WATER_BOAT | LOW_LEVEL..=EACH_PROFILE | SIREN | LOVE_LEVEL..=POLICE_LEVEL)
}

/// Whether the light bar goes by one of these in a boat, a plane or a helicopter.
fn crafts(by: &[&str]) -> bool {
    [BOAT_LIGHT, PLANE_LIGHT, HELI_LIGHT].iter().any(|&i| by.contains(&CHOICES[i].choices[usize::from(value(i))]))
}

/// Back to its default: whether anything changed, and what that turned off.
pub(crate) fn to_default(i: usize) -> (bool, Off) {
    let was = VALUES[i].swap(CHOICES[i].default, Relaxed);
    let changed = was != CHOICES[i].default;
    let off = others_off(i);
    (changed || !off.is_empty(), off)
}

/// Two configurable orders, each set as a whole: every entry has exactly one place. The light bar effects
/// and the haptics groups: the options for the places, and the entries in them.
const ORDERS: [(&[usize], &[&str]); 2] = [
    (&[PLACE_1, PLACE_2, PLACE_3, PLACE_4, PLACE_5, PLACE_6, PLACE_7, PLACE_8, PLACE_9, PLACE_10, PLACE_11, PLACE_12, PLACE_13], LIGHTS),
    (&[FELT_1, FELT_2, FELT_3, FELT_4, FELT_5, FELT_6, FELT_7, FELT_8, FELT_9], FELT),
];
pub(crate) const BY_LIGHT: usize = 0;
pub(crate) const BY_FEEL: usize = 1;
/// What is in each place. A shorter order has the places it does not need each with its own number, as nothing else has it.
pub(crate) type Order = [u8; LIGHTS.len()];

/// Which order the choice `i` is a place of, and which place; None: another choice.
pub(crate) fn place(i: usize) -> Option<(usize, usize)> {
    ORDERS.iter().enumerate().find_map(|(of, (places, _))| places.iter().position(|&p| p == i).map(|n| (of, n)))
}

/// What is in each place of the order `of`.
pub(crate) fn order(of: usize) -> Order {
    std::array::from_fn(|n| ORDERS[of].0.get(n).map_or(n as u8, |&p| value(p)))
}

/// The choices of the places that have the same in `order`: of the first one that is there more than once.
pub(crate) fn twice(of: usize, order: &Order) -> Vec<usize> {
    let has = |v: u8| (0..order.len()).filter(move |&n| order[n] == v);
    order.iter().find(|&&v| has(v).count() > 1).map(|&v| has(v).filter_map(|n| ORDERS[of].0.get(n).copied()).collect()).unwrap_or_default()
}

/// Whether what is in place `n` of `order` is in another one too.
pub(crate) fn again(order: &Order, n: usize) -> bool {
    order.iter().filter(|&&v| v == order[n]).count() > 1
}

/// What is in none of its places.
pub(crate) fn missing(of: usize, order: &Order) -> Vec<&'static str> {
    (0..).zip(ORDERS[of].1).filter(|(v, _)| !order.contains(v)).map(|(_, name)| *name).collect()
}

/// `order` with each entry exactly once: a duplicated entry stays where it was newly placed (the first
/// of such places; `was` is the previous order), and the other places get the missing entries.
pub(crate) fn complete(order: &Order, was: &Order) -> Order {
    let stays = |n: usize| {
        let of = (0..order.len()).filter(|&m| order[m] == order[n]);
        of.clone().find(|&m| order[m] != was[m]).or(of.clone().next()) == Some(n)
    };
    let mut missing = was.iter().copied().filter(|v| !order.contains(v));
    std::array::from_fn(|n| if stays(n) { order[n] } else { missing.next().unwrap_or(order[n]) })
}

/// The order of an ini that has not everything once: its own where it has one, each of the others
/// right after the one that it comes after by default.
fn whole(saved: [Option<u8>; LIGHTS.len()]) -> Order {
    let mut all: Vec<u8> = Vec::new();
    for v in saved.into_iter().flatten() {
        if !all.contains(&v) {
            all.push(v);
        }
    }
    for v in 0..saved.len() as u8 {
        if !all.contains(&v) {
            let at = v.checked_sub(1).and_then(|before| all.iter().position(|&a| a == before)).map_or(0, |at| at + 1);
            all.insert(at, v);
        }
    }
    std::array::from_fn(|n| all[n])
}

/// The whole order at once, of what is there once each.
pub(crate) fn set_order(of: usize, order: Order) {
    debug_assert!(twice(of, &order).is_empty());
    ORDERS[of].0.iter().zip(order).for_each(|(&p, v)| VALUES[p].store(v, Relaxed));
}

/// Everything as on the first start.
pub(crate) fn reset() {
    (0..CHOICES.len()).for_each(|i| {
        to_default(i);
    });
    let (key, pad) = crate::inputs::defaults();
    crate::inputs::set_key(key);
    crate::inputs::set_pad(pad);
}

/// The menu's size, as a factor.
pub(crate) fn menu_size() -> f32 {
    0.7 + 0.1 * f32::from(value(SIZE))
}

/// The menu background's alpha, 0 to 255.
pub(crate) fn menu_alpha() -> u32 {
    [102, 153, 191, 230, 255][usize::from(value(OPACITY)).min(4)]
}

/// One choice on; what that turned off (see [`PAIRS`]). Not for a place: see [`put`].
pub(crate) fn step(i: usize, by: i32) -> Off {
    let n = CHOICES[i].choices.len() as i32;
    let mut to = (i32::from(value(i)) + by).rem_euclid(n);
    // The ini's own swipe is among them only where it has one, and Berserk's while that mod is in the game.
    let there = crate::fire::runs();
    let left_out = |to: i32| swipe_of(i).is_some_and(|dir| to == n - 1 && crate::swipe::own(dir) == Act::Off || !there && OFFERED.get(to as usize).is_some_and(|o| o.1.is_berserks()));
    while by != 0 && left_out(to) {
        to = (to + by.signum()).rem_euclid(n);
    }
    VALUES[i].store(to as u8, Relaxed);
    others_off(i)
}

/// Which way the swipe goes that choice `i` is about; None: another choice.
pub(crate) fn swipe_of(i: usize) -> Option<Dir> {
    Dir::ALL.get(i.checked_sub(SWIPE_UP)?).copied()
}

/// What a swipe in that direction does.
pub(crate) fn swipe(dir: Dir) -> Act {
    OFFERED.get(usize::from(value(SWIPE_UP + dir as usize))).map_or_else(|| crate::swipe::own(dir), |o| o.1)
}

/// Whether a swipe in any direction does something.
pub(crate) fn swipes() -> bool {
    Dir::ALL.into_iter().any(|dir| swipe(dir) != Act::Off)
}

/// How far a finger has to go for one.
pub(crate) fn swipe_far() -> i32 {
    crate::swipe::FAR[usize::from(value(SWIPE_FAR)).min(crate::swipe::FAR.len() - 1)]
}

/// What the ini and the log call choice `v` of choice `i`.
fn name_of(i: usize, v: u8) -> String {
    match (CHOICES[i].choices[usize::from(v)], swipe_of(i)) {
        (OWN, Some(dir)) => crate::swipe::own_name(dir),
        (name, _) => name.to_owned(),
    }
}

/// The swipe of choice `i` does what has this name; false (and no change): nothing has.
pub(crate) fn set_swipe(i: usize, name: &str) -> bool {
    let does = swipe_of(i).and_then(|dir| crate::swipe::by_name(dir, name));
    does.inspect(|&v| VALUES[i].store(v as u8, Relaxed)).is_some()
}

pub(crate) fn swipe_name(dir: Dir) -> String {
    let i = SWIPE_UP + dir as usize;
    name_of(i, value(i))
}

// ---- What the triggers read ------------------------------------------------

pub(crate) fn style() -> Style {
    [Style::Off, Style::Game, Style::Enhanced][usize::from(value(STYLE)).min(2)]
}

fn strength(i: usize) -> Intensity {
    [Intensity::Weak, Intensity::Medium, Intensity::Strong][usize::from(value(i)).min(2)]
}

pub(crate) fn options() -> Options {
    let bike_notch = match value(BIKE_LIMITER) { 0 => value(LIMITER), n => n - 1 };
    let on = |i| value(i) != 0;
    Options {
        guns: on(GUNS),
        vehicles: [CARS, BIKES, BOATS, AIRCRAFT].map(value),
        weapons: value(PULL),
        bursts: value(FIRE),
        aim: value(AIM),
        strength: [strength(WEAPON_STRENGTH), strength(CAR_STRENGTH), strength(BIKE_STRENGTH)],
        brake: value(BRAKE),
        brake_from: value(BRAKE_FROM),
        bike_brake_from: value(BIKE_BRAKE_FROM),
        abs: value(ABS),
        bike_brake: value(BIKE_BRAKE),
        throttle: match value(GAS) {
            PULLING_AWAY => 0,
            GAMES_GAS => crate::trigger::GAMES,
            gas => gas,
        },
        bike_abs: value(BIKE_ABS),
        throw_click: on(GRENADE),
        sticky: on(STICKY),
        wheel_free: on(WHEEL),
        reverse: on(REVERSE),
        empty_click: value(EMPTY) != 0,
        start_car: on(START_CAR),
        start_bike: on(START_BIKE),
        bike_throttle: if value(GRIP) == GAMES_GRIP { crate::trigger::GAMES } else { value(GRIP) },
        // The effect for pulling away hard was removed in 0.2.5; the rev limiter effect is used instead.
        launch: 0,
        slow_throttle: value(GAS) == PULLING_AWAY,
        pedals: value(PEDALS),
        boat_throttle: value(BOAT_GAS),
        boat_engine: value(BOAT_ENGINE),
        gym: value(GYM),
        kettlebell: on(KETTLEBELL),
        gym_strength: [Intensity::Off, Intensity::Weak, Intensity::Medium, Intensity::Strong][usize::from(value(GYM_STRENGTH)).min(3)],
        gym_buzz: value(GYM_BUZZ),
        gym_hit: value(GYM_HIT),
        gym_legs: on(GYM_LEGS),
        rod: on(ROD),
        bite: value(BITE),
        line_cut: on(LINE_CUT),
        chute: value(CHUTE),
        chute_jolt: value(CHUTE_JOLT),
        hands: value(HANDS),
        hands_beat: value(HANDS_BEAT),
        levers: value(LEVERS),
        plane_engine: value(PLANE_ENGINE),
        air_start: on(AIR_START),
        heli: [value(HELI_DOWN), value(HELI_UP)],
        notch: value(LIMITER),
        notch_zone: 3 + value(LIMITER_AT),
        reverse_notch: match value(REVERSE_NOTCH) { 0 => value(LIMITER), n => n - 1 },
        reverse_zone: match value(REVERSE_NOTCH_AT) { 0 => 3 + value(LIMITER_AT), n => 2 + n },
        kickdown: value(KICKDOWN),
        bike_kickdown: match value(BIKE_KICKDOWN) { 0 if bike_notch > 0 => 1, 0 => 0, n => n - 1 },
        heavy_brake: value(HEAVY_BRAKE),
        burnout: value(BURNOUT),
        air_free: on(AIR_FREE),
        landing: value(LANDING),
        cough: value(COUGH),
        bike_notch,
        bike_launch: 0,
        back_launch: 0,
        gear_shift: value(GEAR_SHIFT),
        gear_brake: value(GEAR_BRAKE),
        // No light level: it is not perceptible at all (0.1.114).
        refuel: [0, 2, 3][usize::from(value(REFUEL)).min(2)],
        refuel_lever: value(REFUEL_LEVER),
        bike_gear_shift: value(BIKE_GEAR_SHIFT),
        bike_gear_brake: value(BIKE_GEAR_BRAKE),
        bike_zone: match value(BIKE_LIMITER_AT) { 0 => 3 + value(LIMITER_AT), n => 2 + n },
        limit: value(LIMIT),
        rev_limit: value(REV_LIMIT),
        bike_rev_limit: value(BIKE_REV_LIMIT),
        kayak: value(KAYAK),
        inflatable: value(INFLATABLE),
    }
}

/// Whether the light bar's effects are shown at all: `light_bar` on.
fn lights() -> bool {
    value(LIGHT_BAR) == 0
}

/// The light bar at full gas or brake: 0 off, 1 it dims, 2 it goes dark. Not a
/// trigger's: kept out of [`Options`].
pub(crate) fn pedal_light() -> u8 {
    if lights() { value(PEDAL_LIGHT) } else { 0 }
}

/// The light bar by the engine's speed: 0 off, 1 the shift light, 2 the colours, 3 both.
pub(crate) fn rpm_light() -> u8 {
    if lights() { value(RPM_LIGHT) } else { 0 }
}

/// Whether the light bar goes by the engine's own numbers, in a car, a boat or a plane.
pub(crate) fn engine_light() -> bool {
    rpm_light() != 0 || lights() && [BOAT_LIGHT, PLANE_LIGHT].iter().any(|&i| value(i) == 1)
}

/// What the light bar follows in the boat or aircraft the player is in; None: nothing, or the player
/// is in neither. A jet ski counts as a boat here: its engine speed stays at the maximum, as a boat's does.
pub(crate) fn craft_light(now: &crate::feel::Now) -> Option<crate::light::Craft> {
    use crate::light::Craft::{self, Beacon, Engine, Speed, Throttle};
    use crate::ride::Kind;
    let (i, of): (usize, &[Craft]) = match now.kind {
        Kind::Boat => (BOAT_LIGHT, &[Engine, Speed, Throttle]),
        _ if now.jetski => (BOAT_LIGHT, &[Engine, Speed, Throttle]),
        Kind::Plane => (PLANE_LIGHT, &[Engine, Speed, Throttle, Beacon]),
        Kind::Helicopter => (HELI_LIGHT, &[Speed, Throttle, Beacon]),
        _ => return None,
    };
    let v = usize::from(value(i)).checked_sub(1).filter(|_| lights())?;
    of.get(v).copied()
}

/// The colours of the light bar's options.
pub(crate) fn light_look() -> crate::light::Look {
    let of = |i: usize| crate::light::PALETTE[usize::from(value(i)).min(15)];
    let or_theirs = |i: usize| value(i).checked_sub(1).map(|v| crate::light::PALETTE[usize::from(v).min(15)]);
    // As bright as choice `by` has it.
    let by = |rgb: [u8; 3], by: usize| crate::light::dim(rgb, value(by).min(20) * 5);
    crate::light::Look {
        gas: or_theirs(LIGHT_GAS),
        brake: or_theirs(LIGHT_BRAKE),
        throttle: [of(THROTTLE_L2), of(THROTTLE_R2)],
        beacon: of(BEACON),
        shift: by(of(LIGHT_SHIFT), RPM_LEVEL),
        shift_level: value(SHIFT_BLINK) + 1,
        revs: [by(of(LIGHT_LOW), LOW_LEVEL), of(LIGHT_MIDDLE), of(LIGHT_HIGH)].map(|rgb| by(rgb, RPM_LEVEL)),
        weak: of(WEAK_COLOUR),
        healed: of(HEALED),
        who: [of(JASON), of(LUCIA)],
        bolt: crate::light::PALETTE[BOLT_COLOURS[usize::from(value(BOLT)).min(BOLT_COLOURS.len() - 1)]],
        adrenaline: of(ADRENALINE),
        joint: of(JOINT),
        cocaine: of(COCAINE),
        flash: FLASHES.map(|i| {
            let rgb = by(of(i), FLASH_LEVEL);
            if matches!(i, LOVE_DOWN | LOVE_UP) { by(rgb, LOVE_LEVEL) } else { rgb }
        }),
        hearts: crate::light::HEARTS.map(|rgb| by(rgb, HANDS_LEVEL)),
        death: of(DEATH),
        police: [POLICE_FIRST, POLICE_SECOND].map(|i| by(of(i), POLICE_LEVEL)),
        torch: of(TORCH_COLOUR),
        base: who_stays(crate::watch::lucia()).or(light_base()),
        bright: light_level(),
        order: order(BY_LIGHT).map(|v| crate::light::EFFECTS[usize::from(v).min(LIGHTS.len() - 1)]),
    }
}

/// The light bar's brightness in percent; where the bar is not the mod's, as it is.
fn light_level() -> u8 {
    if lights() { value(LIGHT_LEVEL).min(20) * 5 } else { 100 }
}

/// The default colour goes dark while there is lightning, the water's too.
pub(crate) fn storm_dark() -> bool {
    lights() && value(STORM_DARK) != 0
}

/// Whether the bar goes by the water.
pub(crate) fn wet_light() -> bool {
    lights() && value(WATER_LIGHT) != 0
}

/// The light bar colour in the water, and whether the player is submerged; None: the player is not
/// in the water, or the light bar effect is not selected for it.
pub(crate) fn water_light(now: &crate::feel::Now, water: crate::watch::Water) -> Option<([u8; 3], bool)> {
    use crate::watch::Water;
    let afloat = now.in_vehicle && (now.kind == crate::ride::Kind::Boat || now.jetski || now.kayak || now.inflatable);
    let on = wet_light() && !now.paused && match water {
        Water::Under => true,
        Water::Swims => value(WATER_SWIM) != 0,
        Water::None => afloat && value(WATER_BOAT) != 0,
    };
    let colour = WATER_COLOURS[usize::from(value(WATER_COLOUR)).min(WATER_COLOURS.len() - 1)];
    on.then(|| (crate::light::PALETTE[colour], water == Water::Under))
}

/// The bar while nothing else is shown; None: the launcher's own.
fn light_base() -> Option<[u8; 3]> {
    match value(LIGHT_BAR) {
        0 => value(LIGHT_BASE).checked_sub(1).map(|v| crate::light::PALETTE[usize::from(v).min(15)]),
        1 => None,
        _ => Some([0; 3]),
    }
}

/// The light bar effect while the siren of the player's own vehicle is on.
/// 0 off, 1 briefly when the siren is turned on, 2 for as long as it is on.
pub(crate) fn siren_light() -> u8 {
    if lights() { value(SIREN) } else { 0 }
}

/// The light bar beats with their hearts while they hold hands.
pub(crate) fn hands_light() -> bool {
    lights() && value(HANDS_LIGHT) != 0
}

/// The light bar while the police are after the player.
pub(crate) fn police_light() -> bool {
    lights() && value(POLICE_LIGHT) != 0
}

/// The wanted stars on the player lights.
pub(crate) fn stars() -> bool {
    lights() && value(STARS) != 0
}

/// The light bar while the flashlight is on.
pub(crate) fn torch_light() -> bool {
    lights() && value(TORCH_LIGHT) != 0
}

/// The percentage of health the light bar pulses under; None: off.
pub(crate) fn weak_light() -> Option<i32> {
    [None, Some(20), Some(30), Some(40)][usize::from(value(WEAK_LIGHT)).min(3)].filter(|_| lights())
}

/// The light bar effect when the player is healed to half health.
pub(crate) fn healed_light() -> bool {
    lights() && has_colour(HEALED)
}

/// With the lightning in the sky.
pub(crate) fn bolt_light() -> bool {
    lights() && has_colour(BOLT)
}

/// The colour of the character being played, if it is configured to stay in place of the default colour.
pub(crate) fn who_stays(lucia: Option<bool>) -> Option<[u8; 3]> {
    let lucia = lucia.filter(|&lucia| value(STAYS) != 0 && who_light(lucia))?;
    crate::light::PALETTE.get(usize::from(value(if lucia { LUCIA } else { JASON }))).copied()
}

/// The light bar effect when the player switches to Jason or to Lucia.
pub(crate) fn who_light(lucia: bool) -> bool {
    lights() && has_colour(if lucia { LUCIA } else { JASON })
}

/// The light bar effect while the player smokes a joint, and for a short time afterwards.
pub(crate) fn joint_light() -> bool {
    lights() && has_colour(JOINT)
}

/// In the order of light.rs' `Flash`.
const FLASHES: [usize; crate::light::Flash::ALL.len()] = [DOWNED, KILLED, PROFILE_DOWN, PROFILE_UP, LOVE_DOWN, LOVE_UP, PROFESSIONAL, HARDENED, VIOLENT, PSYCHO, IRREDEEMABLE];

/// A flash for what the game marks on its screen.
pub(crate) fn flash_light(flash: crate::light::Flash) -> bool {
    let i = FLASHES[flash as usize];
    lights() && has_colour(i) && !folded(i)
}

/// The light bar effect while the player takes cocaine, until it starts to work.
pub(crate) fn cocaine_light() -> bool {
    lights() && has_colour(COCAINE)
}

/// While an adrenaline shot works.
pub(crate) fn adrenaline_light() -> bool {
    lights() && has_colour(ADRENALINE)
}

/// As the player dies.
pub(crate) fn death_light() -> bool {
    lights() && has_colour(DEATH)
}

/// Not "off", the last of its colours.
fn has_colour(i: usize) -> bool {
    usize::from(value(i)) + 1 < CHOICES[i].choices.len()
}

/// Whether the mod does anything with the light bar.
pub(crate) fn any_light() -> bool {
    pedal_light() != 0 || rpm_light() != 0 || lights() && [BOAT_LIGHT, PLANE_LIGHT, HELI_LIGHT].iter().any(|&i| value(i) != 0) || police_light() || siren_light() != 0 || hands_light() || torch_light() || stars() || who_light(false) || who_light(true) || joint_light() || cocaine_light() || lights() && crate::light::Flash::ALL.into_iter().any(flash_light) || weak_light().is_some() || healed_light() || bolt_light() || adrenaline_light() || death_light() || light_base().is_some() || light_level() < 100 || storm_dark() || wet_light()
}

/// Whether to ask GitHub for a newer version at start-up (update.rs).
pub(crate) fn check_updates() -> bool {
    value(CHECK_UPDATES) != 0
}

/// Whether the game's own haptics are played on the pad.
pub(crate) fn haptics() -> bool {
    value(HAPTICS) != 0
}

/// What a choice of [`SHARES`] comes to.
fn share(i: usize) -> f32 {
    f32::from(value(i)) / 20.0
}

/// Each kind's own strength beside the others.
fn kind_of(k: usize) -> usize {
    if k <= HAPTICS_OTHER - HAPTICS_STEPS { HAPTICS_STEPS + k } else { HAPTICS_FALLS + k - (HAPTICS_OTHER - HAPTICS_STEPS + 1) }
}

pub(crate) fn haptics_kinds() -> [f32; crate::haptics::KINDS] {
    std::array::from_fn(|k| KINDS_ARE[k] * share(kind_of(k)))
}

/// How they are to feel (soft.rs).
pub(crate) fn haptics_feel() -> usize {
    value(HAPTICS_FEEL).into()
}

/// That of the ordinary rumble in them.
pub(crate) fn haptics_rumble() -> f32 {
    RUMBLE_IS * share(HAPTICS_RUMBLE)
}

/// That of our own rain.
pub(crate) fn haptics_rain() -> f32 {
    RAIN_IS * share(HAPTICS_RAIN)
}

/// When rain is felt in a car, under its roof or without one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InACar {
    Off,
    Standing,
    Always,
}

pub(crate) fn haptics_in_a_car(open: bool) -> InACar {
    [InACar::Off, InACar::Standing, InACar::Always][usize::from(value(if open { HAPTICS_OPEN } else { HAPTICS_CLOSED })).min(2)]
}

/// That of our own snow.
pub(crate) fn haptics_snow() -> f32 {
    SNOW_IS * share(HAPTICS_SNOW)
}

/// Any step on lying snow: one strength for all of them (in game these were too strong, the others were not).
pub(crate) fn haptics_in_snow() -> f32 {
    share(HAPTICS_CRUNCH)
}

/// And what crunches in it.
pub(crate) fn haptics_crunch() -> f32 {
    CRUNCH_IS * share(HAPTICS_CRUNCH)
}

/// Haptics strength of the player's footsteps.
pub(crate) fn haptics_footsteps() -> f32 {
    if haptics() && haptics_gaits() != [0.0; 4] { FOOTSTEPS_ARE } else { 0.0 }
}

/// Strength of each gait relative to that, in the order of haptics/feet.rs, so that one gait alone can be felt.
pub(crate) fn haptics_gaits() -> [f32; 4] {
    [HAPTICS_FOOTSTEPS, HAPTICS_FOOTSTEPS, HAPTICS_JOG, HAPTICS_SPRINT].map(share)
}

/// The click as their hands meet (haptics/kinds.rs).
pub(crate) fn haptics_hands() -> f32 {
    HANDS_ARE * share(HAPTICS_HANDS)
}

/// Which group of them is in each place, the first felt before all others (haptics/order.rs); None: none gives way.
pub(crate) fn haptics_order() -> Option<[u8; crate::haptics::GROUPS]> {
    let order = order(BY_FEEL);
    (value(HAPTICS_PRIORITY) != 0).then(|| std::array::from_fn(|n| order[n]))
}

/// How strong they are together; 1.0: 100%.
pub(crate) fn haptics_strength() -> f32 {
    f32::from(value(HAPTICS_STRENGTH) + 1) / 20.0
}

// ---- New and changed, for whoever comes from an older version -------------

/// A choice marked in the menu until it is looked at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mark {
    New,
    /// Its default (or what its choices mean) changed: an older ini keeps the old value.
    Changed,
}

/// What each release added or changed against the one before (0.2.5 against
/// 0.2.4), oldest first. An ini written by an older version than the release
/// shows the mark; a first start shows none.
const MARKS: [(usize, Mark, &str); 151] = [
    (GAS, Mark::Changed, "0.2.5"),
    (PLACE, Mark::Changed, "0.2.5"),
    (BOAT_GAS, Mark::Changed, "0.2.5"),
    (BOAT_ENGINE, Mark::Changed, "0.2.5"),
    (GYM_STRENGTH, Mark::Changed, "0.2.5"),
    (PLANE_ENGINE, Mark::New, "0.2.5"),
    (HELI_UP, Mark::Changed, "0.2.5"),
    (HELI_DOWN, Mark::Changed, "0.2.5"),
    (BIKE_STRENGTH, Mark::Changed, "0.2.5"),
    (BIKE_BRAKE, Mark::Changed, "0.2.5"),
    (GRIP, Mark::Changed, "0.2.5"),
    (PEDALS, Mark::New, "0.2.5"),
    (BIKE_ABS, Mark::New, "0.2.5"),
    (REV_LIMIT, Mark::New, "0.2.5"),
    (BIKE_REV_LIMIT, Mark::New, "0.2.5"),
    (INFLATABLE, Mark::New, "0.2.5"),
    (KAYAK, Mark::New, "0.2.5"),
    (PEDAL_LIGHT, Mark::New, "0.2.5"),
    (CHECK_UPDATES, Mark::New, "0.2.5"),
    (RPM_LIGHT, Mark::New, "0.2.5"),
    (LIGHT_GAS, Mark::New, "0.2.5"),
    (LIGHT_BRAKE, Mark::New, "0.2.5"),
    (LIGHT_SHIFT, Mark::New, "0.2.5"),
    (LIGHT_LOW, Mark::New, "0.2.5"),
    (LIGHT_MIDDLE, Mark::New, "0.2.5"),
    (LIGHT_HIGH, Mark::New, "0.2.5"),
    (LOW_LEVEL, Mark::New, "0.2.5"),
    (SHIFT_BLINK, Mark::New, "0.2.5"),
    (WEAK_LIGHT, Mark::New, "0.2.5"),
    (WEAK_COLOUR, Mark::New, "0.2.5"),
    (POLICE_LIGHT, Mark::New, "0.2.5"),
    (POLICE_FIRST, Mark::New, "0.2.5"),
    (POLICE_SECOND, Mark::New, "0.2.5"),
    (TORCH_LIGHT, Mark::New, "0.2.5"),
    (TORCH_COLOUR, Mark::New, "0.2.5"),
    (PLACE_1, Mark::New, "0.2.5"),
    (PLACE_2, Mark::New, "0.2.5"),
    (PLACE_3, Mark::New, "0.2.5"),
    (PLACE_4, Mark::New, "0.2.5"),
    (LIGHT_BASE, Mark::New, "0.2.5"),
    (LIGHT_BAR, Mark::New, "0.2.5"),
    (STARS, Mark::New, "0.2.5"),
    (STICKY, Mark::New, "0.2.5"),
    (BOAT_LIGHT, Mark::New, "0.2.5"),
    (HEALED, Mark::New, "0.2.5"),
    (JASON, Mark::New, "0.2.5"),
    (LUCIA, Mark::New, "0.2.5"),
    (STAYS, Mark::New, "0.2.5"),
    (JOINT, Mark::New, "0.2.5"),
    (COCAINE, Mark::New, "0.2.5"),
    (DOWNED, Mark::New, "0.2.5"),
    (KILLED, Mark::New, "0.2.5"),
    (PROFILE_DOWN, Mark::New, "0.2.5"),
    (PROFILE_UP, Mark::New, "0.2.5"),
    (LOVE_DOWN, Mark::New, "0.2.5"),
    (LOVE_UP, Mark::New, "0.2.5"),
    (FLASH_LEVEL, Mark::New, "0.2.5"),
    (PLACE_7, Mark::New, "0.2.5"),
    (PLACE_8, Mark::New, "0.2.5"),
    (PLACE_9, Mark::New, "0.2.5"),
    (PLACE_10, Mark::New, "0.2.5"),
    (PLACE_11, Mark::New, "0.2.5"),
    (PLACE_12, Mark::New, "0.2.5"),
    (PLACE_13, Mark::New, "0.2.5"),
    (PROFESSIONAL, Mark::New, "0.2.5"),
    (HARDENED, Mark::New, "0.2.5"),
    (VIOLENT, Mark::New, "0.2.5"),
    (PSYCHO, Mark::New, "0.2.5"),
    (IRREDEEMABLE, Mark::New, "0.2.5"),
    (UP_DOWN, Mark::New, "0.2.5"),
    (EACH_PROFILE, Mark::New, "0.2.5"),
    (PLACE_5, Mark::New, "0.2.5"),
    (PLACE_6, Mark::New, "0.2.5"),
    (BOLT, Mark::New, "0.2.5"),
    (ADRENALINE, Mark::New, "0.2.5"),
    (DEATH, Mark::New, "0.2.5"),
    (LIGHT_LEVEL, Mark::New, "0.2.5"),
    (STORM_DARK, Mark::New, "0.2.5"),
    (PLANE_LIGHT, Mark::New, "0.2.5"),
    (HELI_LIGHT, Mark::New, "0.2.5"),
    (THROTTLE_R2, Mark::New, "0.2.5"),
    (THROTTLE_L2, Mark::New, "0.2.5"),
    (BEACON, Mark::New, "0.2.5"),
    (WATER_LIGHT, Mark::New, "0.2.5"),
    (WATER_COLOUR, Mark::New, "0.2.5"),
    (WATER_SWIM, Mark::New, "0.2.5"),
    (WATER_BOAT, Mark::New, "0.2.5"),
    (ABS, Mark::New, "0.2.5"),
    (BRAKE_FROM, Mark::New, "0.2.5"),
    (BIKE_BRAKE_FROM, Mark::New, "0.2.5"),
    (CHUTE, Mark::New, "0.2.5"),
    (CHUTE_JOLT, Mark::New, "0.2.5"),
    (HANDS, Mark::Changed, "0.2.7"),
    (HANDS_LIGHT, Mark::New, "0.2.7"),
    (LOVE_LEVEL, Mark::New, "0.2.7"),
    (RPM_LEVEL, Mark::New, "0.2.7"),
    (POLICE_LEVEL, Mark::New, "0.2.7"),
    (HANDS_LEVEL, Mark::New, "0.2.7"),
    (HANDS_BEAT, Mark::New, "0.2.6"),
    (SIREN, Mark::New, "0.2.6"),
    (WEAK_LIGHT, Mark::Changed, "0.2.6"),
    (SWIPE_UP, Mark::New, "0.2.7"),
    (SWIPE_DOWN, Mark::New, "0.2.7"),
    (SWIPE_LEFT, Mark::New, "0.2.7"),
    (SWIPE_RIGHT, Mark::New, "0.2.7"),
    (SWIPE_FAR, Mark::New, "0.2.7"),
    (HAPTICS, Mark::New, "0.3.0"),
    (HAPTICS_STRENGTH, Mark::New, "0.3.0"),
    (HAPTICS_STEPS, Mark::New, "0.3.0"),
    (HAPTICS_FIGHTS, Mark::New, "0.3.0"),
    (HAPTICS_SHOTS, Mark::New, "0.3.0"),
    (HAPTICS_HANDLING, Mark::New, "0.3.0"),
    (HAPTICS_EXPLOSIONS, Mark::New, "0.3.0"),
    (HAPTICS_ENGINES, Mark::New, "0.3.0"),
    (HAPTICS_ROAD, Mark::New, "0.3.0"),
    (HAPTICS_CRASHES, Mark::New, "0.3.0"),
    (HAPTICS_DOORS, Mark::New, "0.3.0"),
    (HAPTICS_WATER, Mark::New, "0.3.0"),
    (HAPTICS_WEATHER, Mark::New, "0.3.0"),
    (HAPTICS_PARACHUTE, Mark::New, "0.3.0"),
    (HAPTICS_PHONE, Mark::New, "0.3.0"),
    (HAPTICS_OTHER, Mark::New, "0.3.0"),
    (HAPTICS_RUMBLE, Mark::New, "0.3.0"),
    (HAPTICS_FEEL, Mark::New, "0.3.0"),
    (GUNS, Mark::New, "0.3.0"),
    (HAPTICS_RAIN, Mark::New, "0.3.0"),
    (HAPTICS_FOOTSTEPS, Mark::New, "0.3.0"),
    (HAPTICS_SNOW, Mark::New, "0.3.0"),
    (HAPTICS_CRUNCH, Mark::New, "0.3.0"),
    (HAPTICS_PRIORITY, Mark::New, "0.3.0"),
    (FELT_1, Mark::New, "0.3.0"),
    (FELT_2, Mark::New, "0.3.0"),
    (FELT_3, Mark::New, "0.3.0"),
    (FELT_4, Mark::New, "0.3.0"),
    (FELT_5, Mark::New, "0.3.0"),
    (FELT_6, Mark::New, "0.3.0"),
    (FELT_7, Mark::New, "0.3.0"),
    (FELT_8, Mark::New, "0.3.0"),
    (FELT_9, Mark::New, "0.3.0"),
    (HAPTICS_CLOSED, Mark::New, "0.3.0"),
    (HAPTICS_OPEN, Mark::New, "0.3.0"),
    (HAPTICS_FALLS, Mark::New, "0.3.0"),
    (HAPTICS_JUMPS, Mark::New, "0.3.0"),
    (HAPTICS_MENUS, Mark::New, "0.3.0"),
    (HAPTICS_JOG, Mark::New, "0.3.0"),
    (HAPTICS_SPRINT, Mark::New, "0.3.0"),
    (HAPTICS_HANDS, Mark::New, "0.3.0"),
    (CARS, Mark::New, "0.3.0"),
    (BIKES, Mark::New, "0.3.0"),
    (BOATS, Mark::New, "0.3.0"),
    (AIRCRAFT, Mark::New, "0.3.0"),
];

/// Marked and not looked at in the menu yet: the ini's `unseen`.
static UNSEEN: [AtomicBool; CHOICES.len()] = [const { AtomicBool::new(false) }; CHOICES.len()];

/// What `i` is marked as by its latest release, seen or not.
pub(crate) fn marked(i: usize) -> Option<Mark> {
    MARKS.iter().rev().find(|m| m.0 == i).map(|m| m.1)
}

/// Its mark while it is not seen yet.
pub(crate) fn mark(i: usize) -> Option<Mark> {
    if UNSEEN[i].load(Relaxed) { marked(i) } else { None }
}

/// Looked at in the menu: whether it was not until now.
pub(crate) fn see(i: usize) -> bool {
    UNSEEN[i].swap(false, Relaxed)
}

/// What an ini says of the version that wrote it.
#[derive(Default)]
struct Wrote {
    /// None: before 0.2.5, which wrote none.
    version: Option<[u32; 3]>,
    unseen: Vec<usize>,
}

/// Which marks are to be seen. No ini: none, it is a first start. An ini: those of
/// releases newer than the version that wrote it, and those it keeps as unseen.
fn pending(wrote: Option<&Wrote>) {
    for (i, u) in UNSEEN.iter().enumerate() {
        let on = wrote.is_some_and(|w| {
            let newer = MARKS.iter().any(|&(m, _, since)| {
                m == i && crate::update::parse(since).is_some_and(|since| since > w.version.unwrap_or_default())
            });
            marked(i).is_some() && (newer || w.unseen.contains(&i))
        });
        u.store(on, Relaxed);
    }
}

#[cfg(test)]
pub(crate) fn as_if_loaded(text: Option<&str>) {
    pending(text.map(read).as_ref());
}

/// An ini's lines on top of what is set.
#[cfg(test)]
pub(crate) fn read_for_tests(lines: &str) {
    read(lines);
}

/// As saved, then loaded again.
#[cfg(test)]
pub(crate) fn as_if_saved_and_loaded() {
    as_if_loaded(Some(&text()));
}

// ---- The file -------------------------------------------------------------

static FILE: OnceLock<PathBuf> = OnceLock::new();

const HEAD: &str = "\
; Enhanced Triggers
; The menu writes this file. Change it here with the game closed.
;
; menu_key: F1 to F24, A to Z, 0 to 9, Num 0 to Num 9, Home, End, Insert, Delete,
;   Page Up, Page Down, Tab, Space, Pause..., a key code such as 0xDC, or off.
;   Your launcher may use some: VODKA F5 to F11, larp F5 to F10, VIctory F1 to F3 and F7 to F9, darner F1.
; menu_pad: buttons joined with +; hold the first ones, press the last one. Or off.
;   Up Down Left Right, Cross Circle Square Triangle, L1 R1 L2 R2 L3 R3,
;   Create Options Touchpad. Xbox: A B X Y, LB RB LT RT LS RS, View Menu.
;   Examples: R1 + Down, L2 + Square, Touchpad
; swipe_up, swipe_down, swipe_left, swipe_right: what a finger over the touchpad presses. As the menu
;   has it (off, Berserk: on/off, Berserk: next fire rate, switch character, Focus, D-pad up, Square, L1...), or buttons as above
;   (the first ones are held, the last one is pressed a moment later), or a key: key F8, key B.
; menu_language: auto (as Windows), en, es, pt-BR, fr, de, it, pl, cs, hu, uk, ru, tr, ar, zh-CN, ja, ko, hi.
; check_updates: on asks GitHub once at start-up whether a newer version is out (nothing is downloaded); off never asks.
; version: the version that wrote this file. unseen: what the menu still marks as new or changed.
";

/// The text of the file for what is chosen now.
fn text() -> String {
    let mut out = HEAD.replace('\n', "\r\n");
    out.push_str(&format!("version = {}\r\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("menu_key = {}\r\nmenu_pad = {}\r\n\r\n", crate::inputs::key().0, crate::inputs::pad().0));
    for (i, c) in CHOICES.iter().enumerate() {
        out.push_str(&format!("{} = {}\r\n", c.key, name_of(i, value(i))));
    }
    let unseen: Vec<&str> = (0..CHOICES.len()).filter(|&i| mark(i).is_some()).map(|i| CHOICES[i].key).collect();
    if !unseen.is_empty() {
        out.push_str(&format!("\r\nunseen = {}\r\n", unseen.join(", ")));
    }
    out
}

/// Takes over what `text` chooses; anything unknown is left at its default.
fn read(text: &str) -> Wrote {
    let mut wrote = Wrote::default();
    // Gone in 0.2.5: the buzz at the end of the brake, a car's and a motorcycle's, and pulling
    // away as its own switch.
    let (mut end_buzz, mut abs, mut away) = ([None; 2], [false; 2], false);
    // The places that an order does not need are as they are.
    let mut saved = ORDERS.map(|(places, _)| std::array::from_fn(|n| (n >= places.len()).then_some(n as u8)));
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with([';', '#'])) {
        let Some((key, val)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else { continue };
        if key == "version" {
            wrote.version = crate::update::parse(val);
            continue;
        }
        if key == "unseen" {
            wrote.unseen = val.split(',').filter_map(|k| CHOICES.iter().position(|c| c.key == k.trim())).collect();
            continue;
        }
        if key == "menu_key" || key == "menu_pad" {
            let ok = if key == "menu_key" { crate::inputs::set_key(val) } else { crate::inputs::set_pad(val) };
            if !ok {
                tracing::warn!("settings: {key} = {val} is not known; kept the default");
            }
            continue;
        }
        if let Some(i) = CHOICES.iter().position(|c| c.key == key).filter(|&i| swipe_of(i).is_some()) {
            if !set_swipe(i, val) {
                tracing::warn!("settings: {key} = {val} is not known; kept the default");
            }
            continue;
        }
        match key {
            "brake_buzz" => end_buzz[0] = BUZZES.iter().position(|&b| b == val),
            "motorcycle_brake_buzz" => end_buzz[1] = BUZZES.iter().position(|&b| b == val),
            "pull_away_resistance" => away = val == "on",
            "abs_pulse" => abs[0] = true,
            "motorcycle_abs_pulse" => abs[1] = true,
            _ => {}
        }
        // As older versions called them.
        let val = match (key, val) {
            ("gym_strength", "weak") => "light weight baby",
            ("gym_strength", "strong") => "yeah buddy",
            // Up to 0.2.1 it had a weak click too, felt as the same.
            ("empty_weapon_click", "weak") => "on",
            // Up to 0.2.4 a switch.
            ("bicycle_pedals", "on") => "light",
            // Up to 0.2.4: the same under other names.
            ("damaged_engine", "normally") => "sometimes",
            ("reverse_notch" | "motorcycle_limiter", "weak") => "on",
            // Up to 0.2.5.
            (_, "hits") if key.starts_with("light_priority_") => "hit markers",
            _ => val,
        };
        if let Some(i) = CHOICES.iter().position(|c| c.key == key)
            && let Some(v) = CHOICES[i].choices.iter().position(|&c| c == val)
        {
            VALUES[i].store(v as u8, Relaxed);
            if let Some((of, n)) = place(i) {
                saved[of][n] = Some(v as u8);
            }
        }
    }
    // The ABS has the buzz's place: off for whoever had that off, strong where it was that.
    for (i, at) in [ABS, BIKE_ABS].into_iter().enumerate() {
        if let Some(v @ (0 | 3)) = end_buzz[i].filter(|_| !abs[i]) {
            VALUES[at].store(v as u8, Relaxed);
        }
    }
    // It did something only on a free R2.
    if away && value(GAS) == 0 && value(LIMITER) == 0 {
        VALUES[GAS].store(PULLING_AWAY, Relaxed);
    }
    // A file from before 0.1.111 may have both: the lever is what played.
    if !others_off(REFUEL_LEVER).is_empty() {
        tracing::info!("settings: refuel_buzz and refuel_lever were both on; R2 plays one, so the buzz is off");
    }
    others_off(UP_DOWN);
    if !others_off(RPM_LIGHT).is_empty() {
        tracing::info!("settings: full_pedal_light and rpm_light were both on; the light bar shows one, so full_pedal_light is off");
    }
    // Written by hand, one twice; or by a version with fewer effects.
    for (of, saved) in saved.into_iter().enumerate() {
        let saved_any = (0..ORDERS[of].0.len()).any(|n| saved[n].is_some());
        if !twice(of, &order(of)).is_empty() || saved.iter().any(Option::is_none) {
            set_order(of, whole(saved));
            if saved_any {
                tracing::info!("settings: the {} order did not have everything once: the others are put in", ["light bar's", "haptics'"][of]);
            }
        }
    }
    wrote
}

/// Another file next to it.
pub(crate) fn beside(name: &str) -> Option<PathBuf> {
    Some(FILE.get()?.with_file_name(name))
}

/// Reads `path`.
pub(crate) fn load(path: PathBuf) {
    let wrote = match std::fs::read(&path) {
        Ok(bytes) => Some(read(&String::from_utf8_lossy(&bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!("settings: {} not read: {e}", path.display());
            None
        }
    };
    pending(wrote.as_ref());
    let unseen = (0..CHOICES.len()).filter(|&i| mark(i).is_some()).count();
    if unseen > 0 {
        tracing::info!("settings: {unseen} new or changed options marked in the menu until looked at");
    }
    let first = !path.exists();
    let _ = FILE.set(path);
    if first {
        // There from the start, for whoever wants another key.
        save();
    }
}

/// Written beside and moved over, so a crash never leaves half a file.
pub(crate) fn save() {
    let Some(path) = FILE.get() else { return };
    let tmp = path.with_extension("ini.tmp");
    if let Err(e) = std::fs::write(&tmp, text()).and_then(|()| std::fs::rename(&tmp, path)) {
        tracing::warn!("settings: not saved: {e}");
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn one_refuelling_effect_at_a_time() {
        to_default(REFUEL);
        to_default(REFUEL_LEVER);
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (1, 0));
        assert_eq!(step(REFUEL_LEVER, 1), [(REFUEL, 1)], "the lever on turns the buzz off");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 1));
        assert_eq!(step(REFUEL_LEVER, 1), [], "already off");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 2));
        assert_eq!(step(REFUEL, 1), [(REFUEL_LEVER, 2)], "the buzz on turns the lever off");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (1, 0));
        assert_eq!(options().refuel, 2, "normal, the first step on: no light");
        step(REFUEL, 1);
        assert_eq!(options().refuel, 3, "strong");
        step(REFUEL, -1);
        assert_eq!(step(REFUEL, -1), [], "off: nothing else changes");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 0));
        step(REFUEL_LEVER, 1);
        assert_eq!(to_default(REFUEL), (true, vec![(REFUEL_LEVER, 1)]), "the buzz's default is on");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (1, 0));
        read("refuel_buzz = light\n");
        assert_eq!(value(REFUEL), 1, "light is gone: an old file's light is the default");
        read("refuel_buzz = normal\nrefuel_lever = light\n");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 1), "both in an old file: the lever, as it played");
        assert_eq!(options().refuel, 0);
        to_default(REFUEL);
        to_default(REFUEL_LEVER);
    }

    /// The speed limiter notch and the gas pedal resistance can be active together,
    /// each with its own setting.
    #[test]
    fn a_notch_and_the_gas_pedals_resistance() {
        reset();
        let all = || [GAS, LIMITER, REVERSE_NOTCH].map(value);
        assert_eq!(all(), [2, 0, 0], "the notch is off by default");
        assert_eq!((step(LIMITER, 2), step(REVERSE_NOTCH, 2), all()), (vec![], vec![], [2, 2, 2]));
        assert_eq!((step(GAS, -1), all(), options().throttle, options().notch, options().reverse_notch), (vec![], [1, 2, 2], 1, 2, 1));
        assert_eq!((step(GAS, 2), options().slow_throttle, all()), (vec![], true, [3, 2, 2]));
        assert_eq!((to_default(GAS), all()), ((true, vec![]), [2, 2, 2]));
        read("throttle = light\r\nspeed_limiter = on\r\nkickdown_click = light\r\n");
        assert_eq!((all(), options().notch, options().throttle), ([1, 1, 2], 1, 1));
        reset();
    }

    /// Named "hits" up to 0.2.5: the effect keeps the place that was configured for it.
    #[test]
    fn the_hit_markers_keep_their_place() {
        reset();
        let mine = order(BY_LIGHT);
        let ini = text().replace("= hit markers", "= hits").replace("light_priority_1 = dying", "light_priority_1 = hits").replace("light_priority_3 = hits", "light_priority_3 = dying");
        assert_eq!(ini.matches("= hits\r\n").count(), 1);
        read(&ini);
        assert_eq!([0, 2].map(|n| (LIGHTS[usize::from(order(BY_LIGHT)[n])], LIGHTS[usize::from(mine[n])])), [("hit markers", "dying"), ("dying", "hit markers")]);
        assert!(text().contains("light_priority_1 = hit markers\r\n") && twice(BY_LIGHT, &order(BY_LIGHT)).is_empty());
        reset();
    }

    /// Gone in 0.2.5: the buzz at the end of the brake and pulling away as a switch. What was
    /// chosen for them is kept in what has their place.
    #[test]
    fn what_was_chosen_for_the_old_ones_is_kept() {
        let of = |text: &str| {
            reset();
            read(text);
            let o = options();
            assert_eq!((o.bike_abs, o.pedals), (1, 1), "the motorcycle's and the pedals are not touched by it");
            (o.abs, o.throttle, o.slow_throttle)
        };
        assert_eq!(of(""), (1, 2, false), "light, as he has it");
        for (buzz, abs) in [("off", 0), ("light", 1), ("normal", 1), ("strong", 3)] {
            assert_eq!(of(&format!("brake_buzz = {buzz}\r\n")).0, abs, "{buzz}: its default is the new one's");
        }
        assert_eq!(of("brake_buzz = on\r\n").0, 1, "a switch up to 0.1.13");
        assert_eq!(of("brake_buzz = off\r\nabs_pulse = strong\r\n").0, 3, "its own is what counts");
        assert_eq!(of("abs_pulse = off\r\nbrake_buzz = strong\r\n").0, 0);
        // A motorcycle's too, each its own; and the bicycle's pedals were a switch.
        for (text, all) in [
            ("motorcycle_brake_buzz = off\r\n", (1, 0, 1)), ("motorcycle_brake_buzz = strong\r\nbrake_buzz = off\r\n", (0, 3, 1)),
            ("motorcycle_brake_buzz = off\r\nmotorcycle_abs_pulse = normal\r\n", (1, 2, 1)), ("motorcycle_brake_buzz = normal\r\nbicycle_pedals = on\r\n", (1, 1, 1)),
            ("bicycle_pedals = off\r\n", (1, 1, 0)), ("bicycle_pedals = light once it rolls\r\n", (1, 1, 2)),
        ] {
            reset();
            read(text);
            assert_eq!((options().abs, options().bike_abs, options().pedals), all, "{text}");
        }
        assert_eq!(of("throttle = off\r\npull_away_resistance = on\r\n"), (1, 0, true));
        assert!(text().contains("\r\nthrottle = light, pulling away\r\n") && !text().contains("pull_away") && !text().contains("\r\nbrake_buzz"));
        assert_eq!(of("throttle = light\r\npull_away_resistance = on\r\n"), (1, 1, false), "it was there all the time");
        assert_eq!(of("throttle = off\r\npull_away_resistance = off\r\n"), (1, 0, false));
        assert_eq!(of("throttle = off\r\npull_away_resistance = on\r\nspeed_limiter = on\r\n"), (1, 0, false), "it did nothing with the notch");
        assert_eq!(of("throttle = light, pulling away\r\n"), (1, 0, true));
        assert_eq!(of("throttle = unchanged\r\n"), (1, crate::trigger::GAMES, false));
        read("throttle = off\r\nmotorcycle_throttle = unchanged\r\n");
        assert_eq!((options().throttle, options().bike_throttle), (0, crate::trigger::GAMES));
        assert!(text().contains("\r\nmotorcycle_throttle = unchanged\r\n"));
        read("motorcycle_throttle = light, from half\r\n");
        assert_eq!(options().bike_throttle, 4);
        reset();
        // The same under other names, up to 0.2.4.
        read("damaged_engine = normally\r\nreverse_notch = weak\r\nmotorcycle_limiter = weak\r\n");
        assert_eq!((options().cough, options().reverse_notch, options().bike_notch), (2, 1, 1));
        for line in ["damaged_engine = sometimes", "reverse_notch = on", "motorcycle_limiter = on"] {
            assert!(text().contains(&format!("\r\n{line}\r\n")), "{line}");
        }
        reset();
    }

    /// What the menu says does nothing does nothing, whatever else is chosen; and nothing
    /// else is said to.
    #[test]
    fn what_needs_another_does_nothing_without_it() {
        use crate::feel::{Now, wanted};
        use crate::ride::{Kind, Rolls};
        use crate::trigger::Trigger;
        let brake = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
        let off = Some(Trigger::Off);
        // Driving, braking, reversing; at the notch, past it, and slow.
        let mut nows = Vec::new();
        for kind in [Kind::Other, Kind::Motorcycle] {
            for (titles, rolls) in [([Some(brake), off], Rolls::Forward), ([off, off], Rolls::Back)] {
                for bits in 0..16u8 {
                    let on = |n: u8| bits >> n & 1 != 0;
                    nows.push(Now { titles, rolls, kind, in_vehicle: true, slow: on(0), kickdown: on(1), heavy: on(2) && kind == Kind::Other, pulls: [if on(3) { 255 } else { 90 }, 200], ..Now::default() });
                }
            }
        }
        // As lib.rs has it: no tap where nothing is there to be pushed past.
        let felt = || {
            let o = options();
            nows.iter().map(|now| {
                let kickdown = now.kickdown && if now.kind == Kind::Other { o.notch > 0 && o.kickdown > 0 } else { o.bike_kickdown > 0 };
                wanted(&Now { kickdown, ..*now }, Style::Enhanced, o)
            }).collect::<Vec<_>>()
        };
        let does = |i: usize| {
            let was = value(i);
            let all: Vec<_> = (0..CHOICES[i].choices.len()).map(|v| { VALUES[i].store(v as u8, Relaxed); felt() }).collect();
            VALUES[i].store(was, Relaxed);
            all.iter().any(|a| *a != all[0])
        };
        let these = [KICKDOWN, LIMITER_AT, REVERSE_NOTCH, REVERSE_NOTCH_AT, BRAKE_FROM, HEAVY_BRAKE, BIKE_LIMITER_AT, BIKE_BRAKE_FROM];
        let others = [GAS, LIMITER, REVERSE, BRAKE, BIKE_LIMITER, BIKE_BRAKE, GRIP, BIKE_KICKDOWN];
        let mut dice = 0x9E37_79B9_7F4A_7C15u64;
        let mut seen = [[0u32; 2]; 8];
        for _ in 0..1500 {
            for i in these.into_iter().chain(others) {
                dice ^= dice << 13;
                dice ^= dice >> 7;
                dice ^= dice << 17;
                VALUES[i].store(((dice >> 20) % CHOICES[i].choices.len() as u64) as u8, Relaxed);
            }
            for (n, &i) in these.iter().enumerate() {
                let other = needs(i);
                assert_eq!(does(i), other.is_none(), "{}\n{}", CHOICES[i].key, text());
                seen[n][usize::from(other.is_some())] += 1;
            }
        }
        assert!(seen.iter().flatten().all(|&n| n > 50), "{seen:?}");
        for i in others {
            assert_eq!(needs(i), None);
        }
        reset();
        // By default: the notch's are waiting for it.
        assert_eq!(these.map(needs), [Some(LIMITER), Some(LIMITER), None, Some(REVERSE_NOTCH), None, None, Some(BIKE_LIMITER), None]);
        // On its way out of there: the one named is what brings it to life.
        for i in these {
            reset();
            [GAS, REVERSE, BRAKE, BIKE_BRAKE].iter().for_each(|&o| VALUES[o].store(0, Relaxed));
            let mut steps = 0;
            while let Some(other) = needs(i) {
                VALUES[other].store(CHOICES[other].choices.len() as u8 - 1, Relaxed);
                steps += 1;
                assert!(steps < 4, "{}", CHOICES[i].key);
            }
            assert!(steps > 0);
        }
        reset();
    }

    #[test]
    fn l2s_notch_follows_r2s_unless_set() {
        reset();
        assert_eq!((options().notch_zone, options().reverse_zone), (7, 7));
        step(LIMITER_AT, -2);
        assert_eq!(options().reverse_zone, 5, "as R2");
        step(REVERSE_NOTCH_AT, 1);
        assert_eq!((options().notch_zone, options().reverse_zone), (5, 3));
        // Its strength too: none while R2 has none, then R2's, unless set.
        assert_eq!(options().reverse_notch, 0);
        step(LIMITER, 2);
        assert_eq!(options().reverse_notch, 2, "as R2: firm");
        step(REVERSE_NOTCH, 1);
        assert_eq!(options().reverse_notch, 0, "off");
        step(REVERSE_NOTCH, 1);
        assert_eq!(options().reverse_notch, 1, "on");
        // The motorcycle's position follows the cars' too.
        assert_eq!(options().bike_zone, options().notch_zone);
        step(BIKE_LIMITER_AT, 1);
        assert_eq!(options().bike_zone, 3);
        // The motorcycle's kickdown: off by default; "with the limiter", light while a
        // notch is on and none without; or as set.
        reset();
        assert_eq!(options().bike_kickdown, 0);
        step(LIMITER, 1);
        assert_eq!(options().bike_kickdown, 0, "off by default, the limiter on or not");
        step(BIKE_KICKDOWN, -1);
        assert_eq!(options().bike_kickdown, 1, "with the limiter");
        step(BIKE_LIMITER, 1);
        assert_eq!((options().bike_notch, options().bike_kickdown), (0, 0), "its notch off");
        step(BIKE_KICKDOWN, 2);
        assert_eq!(options().bike_kickdown, 1, "light, always");
        reset();
    }

    #[test]
    fn the_file_gives_back_what_was_chosen() {
        assert_eq!((options(), style()), (Options::default(), Style::Enhanced));
        step(BRAKE, 1);
        step(STYLE, -1);
        let kept = text();
        assert!(kept.contains("brake = firm\r\n") && kept.contains("triggers = unchanged\r\n"), "{kept}");
        reset();
        // As 0.1.13 wrote them: what is gone or was a switch gives the default.
        read("strength = weak\r\nbrake_buzz = on\r\nhard_start_buzz = on\r\n");
        assert_eq!(options(), Options::default());
        read("hard_start_buzz = off\r\n");
        assert_eq!(options().launch, 0);
        reset();
        read("gym_strength = weak\r\n");
        assert!(options().gym_strength != Options::default().gym_strength && text().contains("gym_strength = light weight baby\r\n"));
        read("gym_strength = strong\r\n");
        assert!(options().gym_strength == Intensity::Strong && text().contains("gym_strength = yeah buddy\r\n"));
        reset();
        assert!(options().gym_strength == Intensity::Medium && text().contains("gym_strength = medium\r\n"), "since 0.2.5");
        assert_eq!([GYM, KETTLEBELL].map(needs), [None; 2]);
        step(GYM_STRENGTH, -2);
        assert_eq!((options().gym_strength, [GYM, KETTLEBELL].map(needs)), (Intensity::Off, [Some(GYM_STRENGTH); 2]));
        assert!(text().contains("gym_strength = off\r\n"));
        step(GYM_STRENGTH, 1);
        assert_eq!((options().gym_strength, [GYM, KETTLEBELL].map(needs)), (Intensity::Weak, [None; 2]));
        reset();
        // Up to 0.2.1 the empty click had a weak one: now on.
        read("empty_weapon_click = off\r\n");
        assert!(!options().empty_click);
        read("empty_weapon_click = weak\r\n");
        assert!(options().empty_click && text().contains("empty_weapon_click = on\r\n"));
        reset();
        read("brake = nonsense\r\njunk\r\n= \r\n");
        assert_eq!(options(), Options::default());
        read(&kept);
        assert_eq!((options().brake, style()), (3, Style::Game));
        reset();
        // The light bar's blink: off by default, and kept.
        lit();
        assert_eq!(pedal_light(), 0);
        step(PEDAL_LIGHT, -1);
        let kept = text();
        assert!(kept.contains("full_pedal_light = strong\r\n"), "{kept}");
        reset();
        read(&kept);
        assert_eq!(pedal_light(), 2);
        read("full_pedal_light = light\r\n");
        assert_eq!(pedal_light(), 1);
        reset();
        // The update check: on by default, and kept off.
        assert!(check_updates() && text().contains("\r\ncheck_updates = on\r\n"));
        read("check_updates = off\r\n");
        assert!(!check_updates() && text().contains("\r\ncheck_updates = off\r\n"));
        reset();
        assert!(check_updates());
        for (i, c) in CHOICES.iter().enumerate() {
            assert!(usize::from(value(i)) < c.choices.len());
        }
    }

    /// What a swipe does: off at first; as the menu has it, or as only the ini has it.
    #[test]
    fn a_swipe_does_what_the_menu_or_the_ini_says() {
        use crate::pad::{L2, X};
        reset();
        assert!(!swipes() && Dir::ALL.into_iter().all(|d| swipe(d) == Act::Off));
        assert_eq!((needs(SWIPE_FAR), swipe_far()), (Some(SWIPE_UP), 360));
        assert!(text().contains("\r\nswipe_up = off\r\nswipe_down = off\r\nswipe_left = off\r\nswipe_right = off\r\nswipe_length = medium\r\n"));
        // Round what the menu offers, without Berserk: nothing of that mod's.
        crate::fire::tests::lent(None);
        let all: Vec<String> = (0..OFFERED.len() - 3).map(|_| { step(SWIPE_LEFT, 1); swipe_name(Dir::Left) }).collect();
        assert_eq!((all[0].as_str(), all.last().unwrap().as_str(), all.iter().any(|n| n.contains("Berserk"))), ("switch character", "off", false));
        [1, -1].into_iter().for_each(|by| _ = step(SWIPE_LEFT, by));
        assert_eq!(swipe_name(Dir::Left), "off");
        // One chosen before stays what it is, until it is changed.
        read("swipe_left = Berserk: next fire rate\r\n");
        assert_eq!((swipe_name(Dir::Left).as_str(), text().contains("\r\nswipe_left = Berserk: next fire rate\r\n")), ("Berserk: next fire rate", true));
        step(SWIPE_LEFT, -1);
        assert_eq!(swipe_name(Dir::Left), "off");
        // With it, both ways: nothing of the ini's own is there.
        crate::fire::tests::lent(Some((1, 1, 0)));
        let all: Vec<String> = (0..OFFERED.len()).map(|_| { step(SWIPE_LEFT, 1); swipe_name(Dir::Left) }).collect();
        assert_eq!((all[0].as_str(), all[1].as_str(), all[2].as_str(), all[3].as_str(), all.last().unwrap().as_str()), ("Berserk: on/off", "Berserk: next fire rate", "Berserk: previous fire rate", "switch character", "off"));
        step(SWIPE_LEFT, -1);
        assert_eq!((swipe_name(Dir::Left).as_str(), needs(SWIPE_FAR)), ("Options", None));
        crate::fire::tests::lent(None);
        // The ini: another way to write what the menu has, and what it has not.
        read("swipe_up = D-Pad UP\r\nswipe_down = L2 + Square\r\nswipe_left = key F8\r\nswipe_right = banana\r\nswipe_length = long\r\n");
        assert_eq!(Dir::ALL.map(swipe), [Act::Pad { hold: 0, press: crate::pad::UP }, Act::Pad { hold: L2, press: X }, Act::Key(0x77), Act::Off]);
        assert_eq!((Dir::ALL.map(swipe_name), swipe_far()), (["D-pad up", "L2 + Square", "key F8", "off"].map(str::to_owned), 540));
        let kept = text();
        assert!(kept.contains("\r\nswipe_up = D-pad up\r\nswipe_down = L2 + Square\r\nswipe_left = key F8\r\nswipe_right = off\r\nswipe_length = long\r\n"), "{kept}");
        // Its own stays in the menu's round.
        step(SWIPE_DOWN, 1);
        assert_eq!(swipe(Dir::Down), Act::Off);
        step(SWIPE_DOWN, -1);
        assert_eq!(swipe_name(Dir::Down), "L2 + Square");
        reset();
        assert!(!swipes());
        read(&kept);
        assert_eq!(swipe(Dir::Left), Act::Key(0x77));
        reset();
        crate::swipe::forget_own();
    }

    /// The light bar on, none of its effects, and the launcher's colours.
    fn lit() {
        reset();
        for i in [LIGHT_BAR, LIGHT_BASE, LIGHT_GAS, LIGHT_BRAKE, RPM_LIGHT, WEAK_LIGHT, TORCH_LIGHT, POLICE_LIGHT, SIREN, STARS, STORM_DARK, WATER_LIGHT] {
            VALUES[i].store(0, Relaxed);
        }
        [HEALED, BOLT, ADRENALINE, DEATH, JASON, LUCIA, JOINT, COCAINE, DOWNED, KILLED, PROFILE_DOWN, PROFILE_UP, LOVE_DOWN, LOVE_UP, PROFESSIONAL, HARDENED, VIOLENT, PSYCHO, IRREDEEMABLE].iter().for_each(|&i| VALUES[i].store(CHOICES[i].choices.len() as u8 - 1, Relaxed));
        assert!(!any_light());
    }

    #[test]
    fn the_light_bars_colours_are_the_ones_chosen() {
        use crate::light::{Look, PALETTE};
        assert_eq!(COLOUR_NAMES.len(), PALETTE.len());
        for (name, at) in BOLT_NAMES.iter().zip(BOLT_COLOURS).chain(WATER_NAMES.iter().zip(WATER_COLOURS)) {
            assert_eq!(COLOUR_NAMES[at], *name, "a lightning's and the water's are some of them");
        }
        lit();
        // The blink of the shift light only dims by default.
        let none = Look { shift_level: 1, healed: [0; 3], who: [[0; 3]; 2], bolt: [0; 3], adrenaline: [0; 3], joint: [0; 3], cocaine: [0; 3], flash: [[0; 3]; 11], death: [0; 3], order: light_look().order, ..Look::default() };
        assert_eq!(light_look(), none);
        read("gas_light_colour = green\r\nbrake_light_colour = white\r\nshift_light_colour = blue\r\nrevs_low_colour = purple\r\nrevs_high_colour = pink\r\nlightning_colour = purple\r\n");
        assert_eq!(light_look(), Look { gas: Some(PALETTE[4]), brake: Some(PALETTE[12]), shift: PALETTE[8], revs: [crate::light::dim(PALETTE[9], 70), PALETTE[1], PALETTE[11]], bolt: PALETTE[9], ..none });
        read("lightning_colour = red\r\n");
        assert_eq!(light_look().bolt, PALETTE[9], "no colour of a lightning: left as it is");
        read("light_bar_colour = off\r\npolice_second_colour = off\r\n");
        assert_eq!((light_look().base, light_look().police[1]), (Some([0; 3]), [0; 3]));
        read("shift_light_blink = strong\r\nthrottle_l2_colour = white\r\nbeacon_colour = blue\r\n");
        assert_eq!((light_look().shift_level, light_look().throttle, light_look().beacon), (2, [PALETTE[12], PALETTE[7]], PALETTE[8]));
        reset();
    }

    /// The relationship flashes, the engine speed colours and the police effect are too bright for the
    /// eyes; the other light bar effects are not.
    #[test]
    fn four_lights_have_a_brightness_of_their_own() {
        use crate::light::{HEARTS, Look, dim};
        lit();
        let all = light_look();
        assert_eq!(all.hearts, HEARTS, "all of it by default");
        let half = |rgb: [u8; 3]| dim(rgb, 50);
        let with = |i: usize, percent: u8| {
            VALUES[i].store(percent / 5, Relaxed);
            let look = light_look();
            VALUES[i].store(CHOICES[i].default, Relaxed);
            look
        };
        let loves = |mut look: Look, by: &dyn Fn([u8; 3]) -> [u8; 3]| {
            for flash in [crate::light::Flash::LoveDown, crate::light::Flash::LoveUp] {
                look.flash[flash as usize] = by(look.flash[flash as usize]);
            }
            look
        };
        // Each takes only its own down.
        assert_eq!(with(LOVE_LEVEL, 50), loves(all, &half));
        assert_eq!(with(RPM_LEVEL, 50), Look { shift: half(all.shift), revs: all.revs.map(half), ..all });
        assert_eq!(with(POLICE_LEVEL, 50), Look { police: all.police.map(half), ..all });
        assert_eq!(with(HANDS_LEVEL, 50), Look { hearts: all.hearts.map(half), ..all });
        let dark = [[0; 3]; 2];
        assert_eq!((with(POLICE_LEVEL, 0).police, with(HANDS_LEVEL, 0).hearts, with(RPM_LEVEL, 0).revs), (dark, dark, [[0; 3]; 3]));
        // The relationship's is a share of the flashes', the low revs' a share of the engine's.
        VALUES[FLASH_LEVEL].store(10, Relaxed);
        let flashes = light_look();
        assert_eq!(flashes.flash, all.flash.map(half));
        assert_eq!(with(LOVE_LEVEL, 50), loves(flashes, &half));
        // Where there is nothing of it to see, its row waits.
        reset();
        assert_eq!([LOVE_LEVEL, RPM_LEVEL, POLICE_LEVEL, HANDS_LEVEL].map(needs), [None, None, None, Some(HANDS_LIGHT)]);
        (LOVE_DOWN..=LOVE_UP).chain([RPM_LIGHT, POLICE_LIGHT, SIREN]).for_each(|i| VALUES[i].store(if has_colour(i) && matches!(i, LOVE_DOWN | LOVE_UP) { 15 } else { 0 }, Relaxed));
        VALUES[HANDS_LIGHT].store(1, Relaxed);
        assert_eq!([LOVE_LEVEL, RPM_LEVEL, POLICE_LEVEL, HANDS_LEVEL].map(needs), [Some(LOVE_UP), Some(RPM_LIGHT), Some(POLICE_LIGHT), None]);
        // A boat shown by engine speed uses the same three colours, and the player's own siren the police colours.
        (VALUES[BOAT_LIGHT].store(1, Relaxed), VALUES[SIREN].store(1, Relaxed));
        assert_eq!([RPM_LEVEL, POLICE_LEVEL].map(needs), [None; 2]);
        VALUES[LIGHT_BAR].store(1, Relaxed);
        assert_eq!([LOVE_LEVEL, RPM_LEVEL, POLICE_LEVEL, HANDS_LEVEL].map(needs), [Some(LIGHT_BAR); 4]);
        // An ini without them, and one with.
        reset();
        read("police_brightness = 30%\r\nhold_hands_light_brightness = 5%\r\n");
        assert_eq!([LOVE_LEVEL, RPM_LEVEL, POLICE_LEVEL, HANDS_LEVEL].map(value), [20, 20, 6, 1]);
        reset();
    }

    #[test]
    fn each_light_effect_has_one_place() {
        use crate::light::EFFECTS;
        use crate::light::Effect::*;
        reset();
        let looks = || light_look().order;
        assert_eq!((looks(), order(BY_LIGHT), twice(BY_LIGHT, &order(BY_LIGHT))), (EFFECTS, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], vec![]));
        let named = |e: crate::light::Effect| LIGHTS[EFFECTS.iter().position(|&f| f == e).unwrap()];
        assert_eq!([Dying, Weak, Torch, Joint, Drive, Water].map(named), ["dying", "low health", "flashlight", "joint and cocaine", "driving", "underwater"]);
        // The first one that is there more than once, and all its places.
        let mut other = order(BY_LIGHT);
        (other[3], other[7], other[9]) = (6, 6, 10);
        assert_eq!(twice(BY_LIGHT, &other), [PLACE_4, PLACE_7, PLACE_8]);
        assert_eq!((place(PLACE_1), place(PLACE_13), place(LIGHT_BASE)), (Some((BY_LIGHT, 0)), Some((BY_LIGHT, 12)), None));
        let mut other = order(BY_LIGHT);
        // Three places end up identical: the missing effects are reported and inserted where nothing was selected.
        let was = order(BY_LIGHT);
        let mut his = was;
        (his[11], his[12]) = (10, 10);
        assert_eq!((missing(BY_LIGHT, &his), again(&his, 10), again(&his, 9)), (vec!["lightning", "flashlight"], true, false));
        let whole = complete(&his, &was);
        assert_eq!((whole[10], whole[11], whole[12], twice(BY_LIGHT, &whole)), (11, 10, 12, vec![]));
        // The sixth up to the first place, the seventh to the second: what was there goes where they were.
        let mut his = was;
        (his[0], his[1]) = (5, 6);
        let whole = complete(&his, &was);
        assert_eq!((whole[0], whole[1], whole[5], whole[6], twice(BY_LIGHT, &whole)), (5, 6, 0, 1, vec![]));
        // One moved down: it stays there.
        let mut his = was;
        his[8] = 0;
        assert_eq!((complete(&his, &was)[0], complete(&his, &was)[8]), (8, 0));
        assert_eq!(complete(&was, &was), was);
        assert!(twice(BY_LIGHT, &complete(&[7; 13], &was)).is_empty());
        other.reverse();
        set_order(BY_LIGHT, other);
        let mut back = EFFECTS;
        back.reverse();
        assert_eq!(looks(), back);
        let kept = text();
        reset();
        read(&kept);
        assert_eq!(looks(), back);
        // One twice, and the others not there: what is there first, the others where they are by default.
        reset();
        read("light_priority_2 = flashlight\r\nlight_priority_3 = flashlight\r\nlight_priority_4 = nonsense\r\n");
        assert_eq!(looks(), [Dying, Weak, Hits, Profile, Love, Who, Adrenaline, Joint, Police, Drive, Water, Storm, Torch]);
        // From when there were six: they stay as they were to each other, and each of the others is after
        // the one that it follows by default.
        reset();
        read("light_priority_1 = adrenaline\r\nlight_priority_2 = police chase\r\nlight_priority_3 = flashlight\r\nlight_priority_4 = low health\r\nlight_priority_5 = driving\r\nlight_priority_6 = lightning\r\n");
        assert_eq!(looks(), [Dying, Adrenaline, Joint, Police, Torch, Weak, Hits, Profile, Love, Who, Drive, Water, Storm]);
        reset();
        // On from the start, and there is something to see.
        assert_eq!((weak_light(), torch_light(), rpm_light(), pedal_light(), police_light(), stars(), healed_light() && bolt_light() && adrenaline_light() && death_light()), (Some(20), true, 3, 0, true, true, true));
        assert_eq!(light_look().base, Some([0; 3]), "dark while there is nothing");
        // The character's colour in its place, where it is to stay; not one that is off.
        assert_eq!(who_stays(Some(true)), None, "only as he switches");
        VALUES[STAYS].store(1, Relaxed);
        VALUES[JASON].store(7, Relaxed);
        VALUES[LUCIA].store(COLOUR_NAMES.len() as u8 - 1, Relaxed);
        assert_eq!((who_stays(None), who_stays(Some(false)), who_stays(Some(true))), (None, Some(crate::light::PALETTE[7]), None));
        reset();
    }

    /// The haptics' order is one more of the same, shorter.
    #[test]
    fn the_haptics_have_an_order_of_their_own() {
        reset();
        let first = order(BY_FEEL);
        assert_eq!((haptics_order(), place(FELT_1), place(FELT_9)), (Some([0, 1, 2, 3, 4, 5, 6, 7, 8]), Some((BY_FEEL, 0)), Some((BY_FEEL, 8))));
        assert_eq!((FELT.len(), &first[9..]), (crate::haptics::GROUPS, &[9, 10, 11, 12][..]));
        let mut his = first;
        his[0] = 8;
        assert_eq!((twice(BY_FEEL, &his), missing(BY_FEEL, &his)), (vec![FELT_1, FELT_9], vec!["explosions and crashes"]));
        let his = complete(&his, &first);
        set_order(BY_FEEL, his);
        assert_eq!(haptics_order(), Some([8, 1, 2, 3, 4, 5, 6, 7, 0]));
        assert_eq!(order(BY_LIGHT), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], "the light bar has its own");
        let kept = text();
        assert!(kept.contains("\r\nhaptics_priority = on\r\nhaptics_priority_1 = rain and snow\r\n"), "{kept}");
        reset();
        read(&kept);
        assert_eq!(haptics_order(), Some([8, 1, 2, 3, 4, 5, 6, 7, 0]));
        // Written by hand, one twice and some not at all.
        reset();
        read("haptics_priority_1 = footsteps\r\nhaptics_priority_2 = footsteps\r\nhaptics_priority_3 = gunshots\r\n");
        assert_eq!(haptics_order(), Some([0, 1, 4, 5, 6, 7, 8, 2, 3]));
        assert!(twice(BY_FEEL, &order(BY_FEEL)).is_empty());
        // The places wait for their switch, and all of it for the haptics.
        assert_eq!((needs(HAPTICS_PRIORITY), needs(FELT_3)), (Some(HAPTICS), Some(HAPTICS)));
        step(HAPTICS, 1);
        assert_eq!((needs(HAPTICS_PRIORITY), needs(FELT_3)), (None, None));
        step(HAPTICS_PRIORITY, 1);
        assert_eq!((haptics_order(), needs(FELT_3)), (None, Some(HAPTICS_PRIORITY)));
        reset();
    }

    /// Checks the default settings of the light bar. The police effect and the
    /// flashlight effect are on by default.
    #[test]
    fn the_light_bar_is_as_he_has_it() {
        reset();
        let all = text();
        for line in [
            "full_pedal_light = off", "rpm_light = both", "gas_light_colour = red", "brake_light_colour = orange", "shift_light_colour = red",
            "revs_low_colour = yellow", "revs_low_brightness = 70%", "revs_middle_colour = orange", "revs_high_colour = red", "shift_light_blink = light",
            "low_health_light = under 20%", "low_health_colour = red", "police_light = on", "police_first_colour = red", "police_second_colour = blue",
            "flashlight_light = on", "flashlight_colour = white", "light_bar_colour = off", "wanted_stars = on", "boat_light = off", "plane_light = off", "helicopter_light = off",
            "healed_colour = green", "jason_colour = sky blue", "lucia_colour = magenta", "character_colour_stays = off", "lightning_colour = white", "adrenaline_colour = yellow", "joint_colour = green", "cocaine_colour = white", "downed_colour = yellow", "killed_colour = red", "profile_down_colour = purple", "profile_up_colour = sky blue", "relationship_down_colour = grey-blue", "relationship_up_colour = pink", "flash_brightness = 100%", "death_colour = red",
            "light_priority_1 = dying", "light_priority_2 = low health", "light_priority_3 = hit markers", "light_priority_4 = criminal profile",
            "light_priority_5 = relationship", "light_priority_6 = character switch", "light_priority_7 = adrenaline", "light_priority_8 = joint and cocaine", "light_priority_9 = police chase", "light_priority_10 = driving", "light_priority_11 = underwater", "light_priority_12 = lightning", "light_priority_13 = flashlight", "professional_colour = yellow", "hardened_colour = orange", "violent_colour = purple", "psycho_colour = lilac", "irredeemable_colour = grey-blue", "profile_up_down = on", "profile_colours = off", "light_bar_brightness = 100%", "storm_dark = on",
            "underwater_light = on", "underwater_colour = cyan", "underwater_swimming = off", "underwater_boat = off",
            // Its page is the third row of the menu, so that whoever does not want it finds the switch.
            "light_bar = on",
        ] {
            assert!(all.contains(&format!("\r\n{line}\r\n")), "{line}");
        }
        assert!(!all.contains("delay"), "gone: it is best without one");
        // An ini that still has it is read as ever.
        read("lightning_delay = 60 ms\r\nlightning_colour = blue\r\nunseen = lightning_delay\r\n");
        assert_eq!(text(), all.replace("lightning_colour = white", "lightning_colour = blue"));
        reset();
    }

    #[test]
    fn the_whole_light_bar_off_or_the_launchers() {
        lit();
        for i in [PEDAL_LIGHT, POLICE_LIGHT, TORCH_LIGHT, WEAK_LIGHT, LIGHT_BASE] {
            step(i, 1);
        }
        let all = || (pedal_light(), rpm_light(), police_light(), torch_light(), weak_light(), light_look().base, any_light());
        assert_eq!(all(), (1, 0, true, true, Some(20), Some(crate::light::RED), true));
        step(LIGHT_BAR, 1);
        assert_eq!(all(), (0, 0, false, false, None, None, false), "the launcher's");
        step(LIGHT_BAR, 1);
        assert_eq!(all(), (0, 0, false, false, None, Some([0; 3]), true), "dark");
        step(LIGHT_BAR, 1);
        assert_eq!(all().0, 1, "what was chosen is kept");
        reset();
    }

    #[test]
    fn the_water_has_its_colour_where_that_is_chosen() {
        use crate::feel::Now;
        use crate::light::PALETTE;
        use crate::ride::Kind;
        use crate::watch::Water;
        reset();
        let foot = Now::default();
        let boat = Now { kind: Kind::Boat, in_vehicle: true, ..foot };
        let all = || [(foot, Water::Under), (foot, Water::Swims), (foot, Water::None), (boat, Water::None)].map(|(now, water)| water_light(&now, water));
        assert_eq!(all(), [Some((PALETTE[6], true)), None, None, None], "under the water only, by default");
        read("underwater_swimming = on\r\nunderwater_boat = on\r\nunderwater_colour = blue\r\n");
        assert_eq!(all(), [Some((PALETTE[8], true)), Some((PALETTE[8], false)), None, Some((PALETTE[8], false))]);
        for now in [Now { kind: Kind::Motorcycle, jetski: true, ..boat }, Now { kayak: true, ..boat }, Now { kind: Kind::Other, inflatable: true, ..boat }] {
            assert!(water_light(&now, Water::None).is_some());
        }
        for now in [Now { kind: Kind::Other, ..boat }, Now { in_vehicle: false, ..boat }, Now { paused: true, ..boat }] {
            assert!(water_light(&now, Water::None).is_none());
        }
        read("underwater_light = off\r\n");
        assert_eq!((all(), wet_light()), ([None; 4], false), "one switch for all of it");
        read("underwater_light = on\r\nlight_bar = launcher's\r\n");
        assert_eq!((all(), wet_light()), ([None; 4], false));
        reset();
    }

    #[test]
    fn boats_and_what_flies_have_their_own_choice() {
        use crate::feel::Now;
        use crate::light::Craft::{Beacon, Engine, Speed, Throttle};
        use crate::ride::Kind;
        lit();
        let on = |kind| craft_light(&Now { kind, in_vehicle: true, ..Now::default() });
        let all = || [Kind::Boat, Kind::Plane, Kind::Helicopter, Kind::Other, Kind::Motorcycle, Kind::Bicycle].map(on);
        assert_eq!((all(), any_light()), ([None; 6], false), "off by default");
        read("boat_light = throttle\r\nplane_light = engine speed\r\nhelicopter_light = beacon\r\n");
        assert_eq!((all(), any_light()), ([Some(Throttle), Some(Engine), Some(Beacon), None, None, None], true));
        assert_eq!(craft_light(&Now { kind: Kind::Motorcycle, jetski: true, ..Now::default() }), Some(Throttle), "a jet ski");
        read("boat_light = speed\r\nplane_light = beacon\r\nhelicopter_light = speed\r\n");
        assert_eq!(all()[..3], [Some(Speed), Some(Beacon), Some(Speed)]);
        // Each choice is what it is called.
        for (i, kind) in [(BOAT_LIGHT, Kind::Boat), (PLANE_LIGHT, Kind::Plane), (HELI_LIGHT, Kind::Helicopter)] {
            for (v, name) in CHOICES[i].choices.iter().enumerate() {
                VALUES[i].store(v as u8, Relaxed);
                let is = on(kind).map_or("off", |c| match c { Engine => "engine speed", Speed => "speed", Throttle => "throttle", Beacon => "beacon" });
                assert_eq!(is, *name);
            }
        }
        step(LIGHT_BAR, 1);
        assert_eq!((all(), any_light()), ([None; 6], false), "the launcher's");
        reset();
    }

    /// The engine's numbers are read for the light bar too, not for the rev limiter only.
    #[test]
    fn the_light_bar_has_the_engines_numbers_without_the_rev_limiter() {
        reset();
        assert!(engine_light(), "by default");
        read("rev_limiter_buzz = off\r\nmotorcycle_rev_limiter_buzz = off\r\n");
        assert_eq!((options().rev_limit, options().bike_rev_limit, engine_light()), (0, 0, true));
        read("rpm_light = off\r\n");
        assert!(!engine_light());
        for one in ["boat_light = engine speed\r\n", "plane_light = engine speed\r\n"] {
            reset();
            read(&format!("rpm_light = off\r\n{one}"));
            assert!(engine_light(), "{one}");
            read(&format!("light_bar = launcher's\r\n{one}"));
            assert!(!engine_light());
        }
        reset();
        read("rpm_light = off\r\nboat_light = speed\r\nplane_light = beacon\r\n");
        assert!(!engine_light());
        reset();
        assert_eq!((options().abs, options().brake_from), (1, 0), "in the old buzz's place, and as it was");
        read("abs_pulse = strong\r\nbrake_free_travel = 50%\r\n");
        assert_eq!((options().abs, options().brake_from), (3, 3));
        reset();
    }

    #[test]
    fn the_light_bars_brightness_and_the_storm() {
        lit();
        let now = || (light_look().bright, storm_dark(), any_light());
        assert_eq!(now(), (100, false, false));
        read("light_bar_brightness = 35%\r\n");
        assert_eq!(now(), (35, false, true));
        assert!(text().contains("\r\nlight_bar_brightness = 35%\r\n"));
        // Every step there is, and what it is called.
        for (i, name) in LEVELS.iter().enumerate() {
            VALUES[LIGHT_LEVEL].store(i as u8, Relaxed);
            assert_eq!(format!("{}%", light_look().bright), *name);
        }
        read("storm_dark = on\r\n");
        assert_eq!(now(), (100, true, true), "the launcher's colour goes dark with it");
        read("light_bar_colour = blue\r\nlight_bar_brightness = 0%\r\nlight_bar = launcher's\r\n");
        assert_eq!(now(), (100, false, false), "the bar is not the mod's");
        reset();
    }

    #[test]
    fn the_light_bar_shows_one_at_a_time() {
        lit();
        assert_eq!(step(PEDAL_LIGHT, 1), []);
        assert_eq!(step(RPM_LIGHT, 1), [(PEDAL_LIGHT, 1)], "the engine's speed on turns the blink off");
        assert_eq!((pedal_light(), rpm_light()), (0, 1));
        assert_eq!(step(RPM_LIGHT, 1), [], "already off");
        assert_eq!(step(PEDAL_LIGHT, 1), [(RPM_LIGHT, 2)], "and the other way round");
        assert_eq!((pedal_light(), rpm_light()), (1, 0));
        assert_eq!(step(PEDAL_LIGHT, -1), [], "off again: nothing else changes");
        assert_eq!((pedal_light(), rpm_light()), (0, 0));
        // The colours are nobody's switch.
        step(PEDAL_LIGHT, 1);
        assert!(step(LIGHT_SHIFT, 1).is_empty() && pedal_light() == 1);
        // An ini with both: the engine's speed stays.
        read("full_pedal_light = strong\r\nrpm_light = both\r\n");
        assert_eq!((pedal_light(), rpm_light()), (0, 3));
        reset();
    }

    #[test]
    fn new_and_changed_wait_until_seen() {
        let now = || (0..CHOICES.len()).filter(|&i| mark(i).is_some()).collect::<Vec<_>>();
        let all = vec![GAS, PLACE, GRIP, PEDALS, BIKE_STRENGTH, BIKE_BRAKE, BIKE_ABS, BOAT_GAS, GYM_STRENGTH, PLANE_ENGINE, HELI_UP, HELI_DOWN, REV_LIMIT, BIKE_REV_LIMIT, INFLATABLE, KAYAK, BIKE_BRAKE_FROM, PEDAL_LIGHT, CHECK_UPDATES, RPM_LIGHT, JASON, LUCIA, STAYS, JOINT, COCAINE, DOWNED, KILLED, PROFILE_DOWN, PROFILE_UP, LOVE_DOWN, LOVE_UP, FLASH_LEVEL, PLACE_7, PLACE_8, PLACE_9, PLACE_10, PLACE_11, PLACE_12, PLACE_13, PROFESSIONAL, HARDENED, VIOLENT, PSYCHO, IRREDEEMABLE, UP_DOWN, EACH_PROFILE, LIGHT_GAS, LIGHT_BRAKE, LIGHT_SHIFT, LIGHT_LOW, LIGHT_MIDDLE, LIGHT_HIGH, LOW_LEVEL, SHIFT_BLINK, WEAK_LIGHT, WEAK_COLOUR, POLICE_LIGHT, POLICE_FIRST, POLICE_SECOND, TORCH_LIGHT, TORCH_COLOUR, PLACE_1, PLACE_2, PLACE_3, PLACE_4, LIGHT_BASE, LIGHT_BAR, STARS, STICKY, BOAT_LIGHT, HEALED, PLACE_5, PLACE_6, BOLT, ADRENALINE, DEATH, LIGHT_LEVEL, STORM_DARK, PLANE_LIGHT, HELI_LIGHT, THROTTLE_R2, THROTTLE_L2, BEACON, BOAT_ENGINE, WATER_LIGHT, WATER_COLOUR, WATER_SWIM, WATER_BOAT, ABS, BRAKE_FROM, CHUTE, CHUTE_JOLT, HANDS, HANDS_BEAT, SIREN, SWIPE_UP, SWIPE_DOWN, SWIPE_LEFT, SWIPE_RIGHT, SWIPE_FAR, HANDS_LIGHT, LOVE_LEVEL, RPM_LEVEL, POLICE_LEVEL, HANDS_LEVEL, HAPTICS, HAPTICS_STRENGTH, HAPTICS_STEPS, HAPTICS_FIGHTS, HAPTICS_SHOTS, HAPTICS_HANDLING, HAPTICS_EXPLOSIONS, HAPTICS_ENGINES, HAPTICS_ROAD, HAPTICS_CRASHES, HAPTICS_DOORS, HAPTICS_WATER, HAPTICS_WEATHER, HAPTICS_PARACHUTE, HAPTICS_PHONE, HAPTICS_OTHER, HAPTICS_RUMBLE, HAPTICS_FEEL, GUNS, HAPTICS_RAIN, HAPTICS_FOOTSTEPS, HAPTICS_SNOW, HAPTICS_CRUNCH, HAPTICS_PRIORITY, FELT_1, FELT_2, FELT_3, FELT_4, FELT_5, FELT_6, FELT_7, FELT_8, FELT_9, HAPTICS_CLOSED, HAPTICS_OPEN, HAPTICS_FALLS, HAPTICS_JUMPS, HAPTICS_MENUS, HAPTICS_JOG, HAPTICS_SPRINT, HAPTICS_HANDS, CARS, BIKES, BOATS, AIRCRAFT];
        let sorted = |mut v: Vec<usize>| { v.sort(); v };
        // A first start: nothing is marked, and the file says what wrote it.
        as_if_loaded(None);
        assert_eq!(now(), Vec::<usize>::new());
        let kept = text();
        assert!(kept.contains(&format!("\r\nversion = {}\r\n", env!("CARGO_PKG_VERSION"))) && !kept.contains("\nunseen ="), "{kept}");
        as_if_saved_and_loaded();
        assert_eq!(now(), Vec::<usize>::new());
        // 0.2.4 wrote no version: everything since is marked.
        as_if_loaded(Some("menu_key = F3\r\nthrottle = off\r\n"));
        assert_eq!(now(), sorted(all.clone()));
        assert_eq!((mark(GAS), mark(REV_LIMIT), mark(BRAKE)), (Some(Mark::Changed), Some(Mark::New), None));
        as_if_loaded(Some("version = 0.2.4\r\n"));
        assert_eq!(now(), sorted(all.clone()));
        // Seen ones stay seen after saving; the others stay marked, the version now this one's.
        assert!(see(GAS) && !see(GAS) && see(PEDAL_LIGHT));
        let kept = text();
        assert!(kept.contains("\r\nunseen = abs_pulse, menu_place, motorcycle_throttle, brake_free_travel, bicycle_pedals, motorcycle_strength, motorcycle_brake, motorcycle_abs_pulse, boat_throttle, boat_engine_buzz, gym_strength, plane_engine_buzz, helicopter_up, helicopter_down, rev_limiter_buzz, motorcycle_rev_limiter_buzz, inflatables, check_updates, rpm_light, gas_light_colour, brake_light_colour, shift_light_colour, revs_low_colour, revs_middle_colour, revs_high_colour, shift_light_blink, low_health_light, low_health_colour, police_light, police_first_colour, police_second_colour, flashlight_light, flashlight_colour, light_priority_1, light_priority_2, light_priority_3, light_priority_4, light_bar_colour, light_bar, wanted_stars, sticky_bomb_button, boat_light, healed_colour, light_priority_5, light_priority_6, lightning_colour, adrenaline_colour, death_colour, light_bar_brightness, storm_dark, plane_light, helicopter_light, throttle_r2_colour, throttle_l2_colour, beacon_colour, underwater_light, underwater_colour, underwater_swimming, underwater_boat, parachute_lines, parachute_jolt, kayak, motorcycle_brake_free_travel, revs_low_brightness, jason_colour, lucia_colour, character_colour_stays, joint_colour, cocaine_colour, downed_colour, killed_colour, profile_down_colour, profile_up_colour, relationship_down_colour, relationship_up_colour, flash_brightness, light_priority_7, light_priority_8, light_priority_9, light_priority_10, light_priority_11, light_priority_12, light_priority_13, professional_colour, hardened_colour, violent_colour, psycho_colour, irredeemable_colour, profile_up_down, profile_colours, hold_hands, hold_hands_heartbeat, siren_light, swipe_up, swipe_down, swipe_left, swipe_right, swipe_length, hold_hands_light, relationship_brightness, rpm_brightness, police_brightness, hold_hands_light_brightness, haptics, haptics_strength, haptics_steps, haptics_fights, haptics_shots, haptics_weapon_handling, haptics_explosions, haptics_engines, haptics_road, haptics_crashes, haptics_doors, haptics_water, haptics_weather, haptics_parachute, haptics_phone, haptics_other, haptics_rumble, haptics_feel, weapon_triggers, haptics_rain, haptics_footsteps, haptics_snow, haptics_crunch, haptics_priority, haptics_priority_1, haptics_priority_2, haptics_priority_3, haptics_priority_4, haptics_priority_5, haptics_priority_6, haptics_priority_7, haptics_priority_8, haptics_priority_9, haptics_rain_closed, haptics_rain_open, haptics_falls, haptics_jumps, haptics_menus, haptics_jogging, haptics_running, haptics_hands, car_triggers, motorcycle_triggers, boat_triggers, plane_triggers\r\n"), "{kept}");
        as_if_saved_and_loaded();
        assert_eq!(now(), sorted(vec![PLACE, GRIP, PEDALS, BIKE_STRENGTH, BIKE_BRAKE, BIKE_ABS, BOAT_GAS, GYM_STRENGTH, PLANE_ENGINE, HELI_UP, HELI_DOWN, REV_LIMIT, BIKE_REV_LIMIT, INFLATABLE, KAYAK, BIKE_BRAKE_FROM, CHECK_UPDATES, RPM_LIGHT, JASON, LUCIA, STAYS, JOINT, COCAINE, DOWNED, KILLED, PROFILE_DOWN, PROFILE_UP, LOVE_DOWN, LOVE_UP, FLASH_LEVEL, PLACE_7, PLACE_8, PLACE_9, PLACE_10, PLACE_11, PLACE_12, PLACE_13, PROFESSIONAL, HARDENED, VIOLENT, PSYCHO, IRREDEEMABLE, UP_DOWN, EACH_PROFILE, LIGHT_GAS, LIGHT_BRAKE, LIGHT_SHIFT, LIGHT_LOW, LIGHT_MIDDLE, LIGHT_HIGH, LOW_LEVEL, SHIFT_BLINK, WEAK_LIGHT, WEAK_COLOUR, POLICE_LIGHT, POLICE_FIRST, POLICE_SECOND, TORCH_LIGHT, TORCH_COLOUR, PLACE_1, PLACE_2, PLACE_3, PLACE_4, LIGHT_BASE, LIGHT_BAR, STARS, STICKY, BOAT_LIGHT, HEALED, PLACE_5, PLACE_6, BOLT, ADRENALINE, DEATH, LIGHT_LEVEL, STORM_DARK, PLANE_LIGHT, HELI_LIGHT, THROTTLE_R2, THROTTLE_L2, BEACON, BOAT_ENGINE, WATER_LIGHT, WATER_COLOUR, WATER_SWIM, WATER_BOAT, ABS, BRAKE_FROM, CHUTE, CHUTE_JOLT, HANDS, HANDS_BEAT, SIREN, SWIPE_UP, SWIPE_DOWN, SWIPE_LEFT, SWIPE_RIGHT, SWIPE_FAR, HANDS_LIGHT, LOVE_LEVEL, RPM_LEVEL, POLICE_LEVEL, HANDS_LEVEL, HAPTICS, HAPTICS_STRENGTH, HAPTICS_STEPS, HAPTICS_FIGHTS, HAPTICS_SHOTS, HAPTICS_HANDLING, HAPTICS_EXPLOSIONS, HAPTICS_ENGINES, HAPTICS_ROAD, HAPTICS_CRASHES, HAPTICS_DOORS, HAPTICS_WATER, HAPTICS_WEATHER, HAPTICS_PARACHUTE, HAPTICS_PHONE, HAPTICS_OTHER, HAPTICS_RUMBLE, HAPTICS_FEEL, GUNS, HAPTICS_RAIN, HAPTICS_FOOTSTEPS, HAPTICS_SNOW, HAPTICS_CRUNCH, HAPTICS_PRIORITY, FELT_1, FELT_2, FELT_3, FELT_4, FELT_5, FELT_6, FELT_7, FELT_8, FELT_9, HAPTICS_CLOSED, HAPTICS_OPEN, HAPTICS_FALLS, HAPTICS_JUMPS, HAPTICS_MENUS, HAPTICS_JOG, HAPTICS_SPRINT, HAPTICS_HANDS, CARS, BIKES, BOATS, AIRCRAFT]));
        assert_eq!(marked(GAS), Some(Mark::Changed), "seen, still what it is");
        // Written by this version: only what it lists; unknown and unmarked keys are nothing.
        as_if_loaded(Some("version = 0.3.0\r\nunseen = throttle, brake, nonsense\r\n"));
        assert_eq!(now(), vec![GAS]);
        as_if_loaded(Some("version = 0.3.0\r\n"));
        assert_eq!(now(), Vec::<usize>::new());
        // By an older release: what is new since, and what was not looked at yet.
        as_if_loaded(Some("version = 0.2.7\r\n"));
        assert_eq!(now(), (HAPTICS..=AIRCRAFT).collect::<Vec<_>>());
        let latest = [SWIPE_UP, SWIPE_DOWN, SWIPE_LEFT, SWIPE_RIGHT, SWIPE_FAR, HANDS_LIGHT, LOVE_LEVEL, RPM_LEVEL, POLICE_LEVEL, HANDS_LEVEL, HAPTICS, HAPTICS_STRENGTH, HAPTICS_STEPS, HAPTICS_FIGHTS, HAPTICS_SHOTS, HAPTICS_HANDLING, HAPTICS_EXPLOSIONS, HAPTICS_ENGINES, HAPTICS_ROAD, HAPTICS_CRASHES, HAPTICS_DOORS, HAPTICS_WATER, HAPTICS_WEATHER, HAPTICS_PARACHUTE, HAPTICS_PHONE, HAPTICS_OTHER, HAPTICS_RUMBLE, HAPTICS_FEEL, GUNS, HAPTICS_RAIN, HAPTICS_FOOTSTEPS, HAPTICS_SNOW, HAPTICS_CRUNCH, HAPTICS_PRIORITY, FELT_1, FELT_2, FELT_3, FELT_4, FELT_5, FELT_6, FELT_7, FELT_8, FELT_9, HAPTICS_CLOSED, HAPTICS_OPEN, HAPTICS_FALLS, HAPTICS_JUMPS, HAPTICS_MENUS, HAPTICS_JOG, HAPTICS_SPRINT, HAPTICS_HANDS, CARS, BIKES, BOATS, AIRCRAFT];
        as_if_loaded(Some("version = 0.2.6\r\nunseen = siren_light\r\n"));
        assert_eq!(now(), [&[HANDS, SIREN][..], &latest].concat());
        as_if_loaded(Some("version = 0.2.5\r\n"));
        assert_eq!(now(), [&[WEAK_LIGHT, HANDS, HANDS_BEAT, SIREN][..], &latest].concat());
        assert_eq!((mark(WEAK_LIGHT), mark(SIREN)), (Some(Mark::Changed), Some(Mark::New)));
        as_if_loaded(Some("version = 0.2.5\r\nunseen = throttle\r\n"));
        assert_eq!(now(), [&[GAS, WEAK_LIGHT, HANDS, HANDS_BEAT, SIREN][..], &latest].concat());
        as_if_loaded(Some("version = 1.0.0\r\nunseen = inflatables\r\n"));
        assert_eq!(now(), vec![INFLATABLE]);
        as_if_loaded(None);
        reset();
    }

    /// New in 0.3.0 and off by default: an update changes nothing, as an older ini has neither of the two.
    #[test]
    fn an_older_ini_leaves_the_haptics_off() {
        let now = || (haptics(), haptics_strength(), needs(HAPTICS_STRENGTH));
        let own = || (0..crate::haptics::KINDS).map(kind_of).chain([HAPTICS_RUMBLE, HAPTICS_RAIN, HAPTICS_SNOW, HAPTICS_CRUNCH, HAPTICS_HANDS]);
        reset();
        step(BRAKE, 1);
        let mine = text();
        let old: String = mine.split_inclusive("\r\n").filter(|l| !l.starts_with("haptics")).collect();
        assert!(!old.contains("haptics") && old.len() < mine.len(), "{old}");
        reset();
        read(&old);
        assert_eq!((now(), text()), ((false, 1.0, Some(HAPTICS)), mine));
        // On; each strength is what it is called, and both are kept.
        step(HAPTICS, 1);
        assert_eq!(now(), (true, 1.0, None));
        for (v, name) in CHOICES[HAPTICS_STRENGTH].choices.iter().enumerate() {
            VALUES[HAPTICS_STRENGTH].store(v as u8, Relaxed);
            assert_eq!(format!("{}%", (haptics_strength() * 100.0).round()), *name);
        }
        let kept = text();
        assert!(kept.contains("\r\nhaptics = on\r\nhaptics_strength = 200%\r\n") && kept.contains("\r\nhaptics_feel = smooth\r\n"), "{kept}");
        assert!(own().all(|i| kept.contains(&format!("\r\n{} = 100%\r\n", CHOICES[i].key))), "{:?}", own().map(|i| (CHOICES[i].key, value(i), name_of(i, value(i)))).filter(|v| v.2 != "100%").collect::<Vec<_>>());
        // Each kind its own, by its own option.
        assert_eq!((haptics_kinds(), haptics_rumble()), (KINDS_ARE, RUMBLE_IS));
        let whole: Vec<f32> = KINDS_ARE.into_iter().chain([RUMBLE_IS, RAIN_IS, SNOW_IS, CRUNCH_IS, HANDS_ARE]).collect();
        assert_eq!((kind_of(crate::haptics::KINDS - 1), HAPTICS_OTHER + 1), (HAPTICS_MENUS, HAPTICS_RUMBLE));
        // Each gait has its own strength.
        assert_eq!((haptics_footsteps(), haptics_gaits()), (FOOTSTEPS_ARE, [1.0; 4]));
        [HAPTICS_FOOTSTEPS, HAPTICS_JOG].iter().for_each(|&i| VALUES[i].store(0, Relaxed));
        assert_eq!((haptics_footsteps(), haptics_gaits()), (FOOTSTEPS_ARE, [0.0, 0.0, 0.0, 1.0]));
        VALUES[HAPTICS_SPRINT].store(0, Relaxed);
        assert_eq!(haptics_footsteps(), 0.0);
        for (n, i) in own().enumerate() {
            for (v, name) in CHOICES[i].choices.iter().enumerate() {
                VALUES[i].store(v as u8, Relaxed);
                let is = haptics_kinds().into_iter().chain([haptics_rumble(), haptics_rain(), haptics_snow(), haptics_crunch(), haptics_hands()]).nth(n).unwrap();
                assert_eq!(if is == 0.0 { "off".into() } else { format!("{}%", (is / whole[n] * 100.0).round()) }, *name);
            }
        }
        assert_eq!((haptics_kinds(), haptics_rumble(), haptics_rain()), (KINDS_ARE.map(|k| 3.0 * k), 3.0 * RUMBLE_IS, 3.0 * RAIN_IS));
        reset();
        read(&kept);
        reset();
        read(&kept);
        assert_eq!(now(), (true, 2.0, None));
        reset();
    }
}
