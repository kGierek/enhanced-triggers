//! The menu's options: set by the menu on ViceHook's script thread, read where reports to the controller are built,
//! stored in `EnhancedTriggers.ini`.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::Relaxed};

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
/// Those of the guns: the last one is on no scale, so that it is reached only if it is chosen.
const GUN_STRENGTHS: &[&str] = &["weak", "medium", "strong", "very hard"];
const VERY_HARD: u8 = 3;
const BUZZES: &[&str] = &["off", "light", "normal", "strong"];
/// Pulse of the ABS: these levels, or on the brake ([`crate::trigger::ON_THE_BRAKE`]).
const PULSES: &[&str] = &["off", "light", "normal", "strong", "on the brake"];
const STRENGTH_HELP: &str = "How strong the resistance and clicks are here. Buzzes have their own options.";
const FREE_TRAVEL_HELP: &str = "How far L2 moves before the brake pushes back. 50%: the first half free. Vehicles with a brake of their own keep theirs.";
const ABS_HELP: &str = "When you brake so hard that a wheel is about to lock, L2 pulses, as with ABS. On the brake: the pedal stays firm and knocks back.";
/// Resistance of a brake; "feather" is the second choice, and the last one is a brake that depends on the type of the vehicle.
const BRAKES: [&[&str]; 2] = [&["off", "feather", "light", "medium", "firm", "by car"], &["off", "feather", "light", "medium", "firm", "by motorcycle"]];
const OWN_BRAKE: u8 = 5;

pub(crate) const STYLE: usize = 0;
pub(crate) const WEAPON_STRENGTH: usize = 1;
pub(crate) const PULL: usize = 2;
pub(crate) const FIRE: usize = 3;
pub(crate) const AIM: usize = 4;
pub(crate) const GRENADE: usize = 5;
pub(crate) const GAS: usize = 6;
pub(crate) const BRAKE: usize = 7;
pub(crate) const ABS: usize = 8;
pub(crate) const REVERSE: usize = 9;
pub(crate) const SIZE: usize = 10;
pub(crate) const PLACE: usize = 11;
pub(crate) const OPACITY: usize = 12;
pub(crate) const PICTURE: usize = 13;
pub(crate) const LANGUAGE: usize = 14;
pub(crate) const EMPTY: usize = 15;
pub(crate) const START_CAR: usize = 16;
pub(crate) const START_BIKE: usize = 17;
pub(crate) const GRIP: usize = 18;
pub(crate) const BRAKE_FROM: usize = 19;
pub(crate) const PEDALS: usize = 20;
pub(crate) const CAR_STRENGTH: usize = 21;
pub(crate) const BIKE_STRENGTH: usize = 22;
pub(crate) const BIKE_BRAKE: usize = 23;
pub(crate) const BIKE_ABS: usize = 24;
pub(crate) const BOAT_GAS: usize = 25;
pub(crate) const BOAT_ENGINE: usize = 26;
pub(crate) const GYM_STRENGTH: usize = 27;
pub(crate) const GYM: usize = 28;
pub(crate) const KETTLEBELL: usize = 29;
pub(crate) const GYM_BUZZ: usize = 30;
pub(crate) const GYM_HIT: usize = 31;
pub(crate) const GYM_LEGS: usize = 32;
pub(crate) const ROD: usize = 33;
pub(crate) const BITE: usize = 34;
pub(crate) const LINE_CUT: usize = 35;
pub(crate) const LEVERS: usize = 36;
pub(crate) const PLANE_ENGINE: usize = 37;
pub(crate) const AIR_START: usize = 38;
pub(crate) const HELI_UP: usize = 39;
pub(crate) const HELI_DOWN: usize = 40;
pub(crate) const LIMITER: usize = 41;
/// The choice of [`LIMITER`] with which there is a notch while the layer has a speed limiter.
const AS_LAUNCHER: u8 = 5;
pub(crate) const LIMITER_AT: usize = 42;
pub(crate) const HEAVY_BRAKE: usize = 43;
pub(crate) const BURNOUT: usize = 44;
pub(crate) const LANDING: usize = 45;
pub(crate) const COUGH: usize = 46;
pub(crate) const LIMIT: usize = 47;
pub(crate) const GEAR_SHIFT: usize = 48;
pub(crate) const GEAR_BRAKE: usize = 49;
/// Refuelling at the pump: the lever of the nozzle on R2, and the fuel in the grips (haptics/fuel.rs).
pub(crate) const REFUEL: usize = 50;
pub(crate) const HAPTICS_FUEL: usize = 51;
pub(crate) const BIKE_GEAR_SHIFT: usize = 52;
pub(crate) const BIKE_GEAR_BRAKE: usize = 53;
pub(crate) const REV_LIMIT: usize = 54;
pub(crate) const BIKE_REV_LIMIT: usize = 55;
pub(crate) const INFLATABLE: usize = 56;
pub(crate) const PEDAL_LIGHT: usize = 57;
pub(crate) const CHECK_UPDATES: usize = 58;

pub(crate) const RPM_LIGHT: usize = 59;
pub(crate) const LIGHT_GAS: usize = 60;
pub(crate) const LIGHT_BRAKE: usize = 61;
pub(crate) const LIGHT_SHIFT: usize = 62;
pub(crate) const LIGHT_LOW: usize = 63;
pub(crate) const LIGHT_MIDDLE: usize = 64;
pub(crate) const LIGHT_HIGH: usize = 65;
pub(crate) const WEAK_LIGHT: usize = 66;
pub(crate) const WEAK_COLOUR: usize = 67;
pub(crate) const POLICE_LIGHT: usize = 68;
pub(crate) const POLICE_FIRST: usize = 69;
pub(crate) const POLICE_SECOND: usize = 70;
pub(crate) const TORCH_LIGHT: usize = 71;
pub(crate) const TORCH_COLOUR: usize = 72;
pub(crate) const PLACE_1: usize = 73;
pub(crate) const PLACE_2: usize = 74;
pub(crate) const PLACE_3: usize = 75;
pub(crate) const PLACE_4: usize = 76;
pub(crate) const LIGHT_BASE: usize = 77;
pub(crate) const LIGHT_BAR: usize = 78;
pub(crate) const STARS: usize = 79;
pub(crate) const STICKY: usize = 80;
pub(crate) const BOAT_LIGHT: usize = 81;
pub(crate) const HEALED: usize = 82;
pub(crate) const PLACE_5: usize = 83;
pub(crate) const PLACE_6: usize = 84;
pub(crate) const BOLT: usize = 85;
pub(crate) const ADRENALINE: usize = 86;
pub(crate) const DEATH: usize = 87;
pub(crate) const LIGHT_LEVEL: usize = 88;
pub(crate) const STORM_DARK: usize = 89;
pub(crate) const PLANE_LIGHT: usize = 90;
pub(crate) const HELI_LIGHT: usize = 91;
pub(crate) const THROTTLE_R2: usize = 92;
pub(crate) const THROTTLE_L2: usize = 93;
pub(crate) const BEACON: usize = 94;
pub(crate) const WATER_LIGHT: usize = 95;
pub(crate) const WATER_COLOUR: usize = 96;
pub(crate) const CHUTE: usize = 97;
pub(crate) const CHUTE_JOLT: usize = 98;
pub(crate) const KAYAK: usize = 99;
pub(crate) const BIKE_BRAKE_FROM: usize = 100;
pub(crate) const LOW_LEVEL: usize = 101;
pub(crate) const JASON: usize = 102;
pub(crate) const LUCIA: usize = 103;
pub(crate) const STAYS: usize = 104;
pub(crate) const JOINT: usize = 105;
pub(crate) const COCAINE: usize = 106;
pub(crate) const DOWNED: usize = 107;
pub(crate) const KILLED: usize = 108;
pub(crate) const PROFILE_DOWN: usize = 109;
pub(crate) const PROFILE_UP: usize = 110;
pub(crate) const LOVE_DOWN: usize = 111;
pub(crate) const LOVE_UP: usize = 112;
pub(crate) const PLACE_7: usize = 113;
pub(crate) const PLACE_8: usize = 114;
pub(crate) const PLACE_9: usize = 115;
pub(crate) const PLACE_10: usize = 116;
pub(crate) const PLACE_11: usize = 117;
pub(crate) const PLACE_12: usize = 118;
pub(crate) const PLACE_13: usize = 119;
pub(crate) const PROFESSIONAL: usize = 120;
pub(crate) const HARDENED: usize = 121;
pub(crate) const VIOLENT: usize = 122;
pub(crate) const PSYCHO: usize = 123;
pub(crate) const IRREDEEMABLE: usize = 124;
pub(crate) const UP_DOWN: usize = 125;
pub(crate) const EACH_PROFILE: usize = 126;
pub(crate) const HANDS: usize = 127;
pub(crate) const HANDS_BEAT: usize = 128;
pub(crate) const SIREN: usize = 129;
/// In the order of [`Dir`].
pub(crate) const SWIPE_UP: usize = 130;
pub(crate) const SWIPE_DOWN: usize = 131;
pub(crate) const SWIPE_LEFT: usize = 132;
pub(crate) const SWIPE_RIGHT: usize = 133;
pub(crate) const SWIPE_FAR: usize = 134;
pub(crate) const HANDS_LIGHT: usize = 135;
pub(crate) const HAPTICS: usize = 136;
pub(crate) const HAPTICS_STRENGTH: usize = 137;
/// Strength of each kind, in the order of haptics/kinds.rs, and of the ordinary rumble.
pub(crate) const HAPTICS_STEPS: usize = 138;
pub(crate) const HAPTICS_FIGHTS: usize = 139;
pub(crate) const HAPTICS_SHOTS: usize = 140;
pub(crate) const HAPTICS_HANDLING: usize = 141;
pub(crate) const HAPTICS_EXPLOSIONS: usize = 142;
pub(crate) const HAPTICS_ENGINES: usize = 143;
pub(crate) const HAPTICS_ROAD: usize = 144;
pub(crate) const HAPTICS_CRASHES: usize = 145;
pub(crate) const HAPTICS_DOORS: usize = 146;
pub(crate) const HAPTICS_WATER: usize = 147;
pub(crate) const HAPTICS_WEATHER: usize = 148;
pub(crate) const HAPTICS_PARACHUTE: usize = 149;
pub(crate) const HAPTICS_PHONE: usize = 150;
pub(crate) const HAPTICS_OTHER: usize = 151;
pub(crate) const HAPTICS_RUMBLE: usize = 152;
pub(crate) const HAPTICS_FEEL: usize = 153;
/// The triggers with a weapon in hand: controlled by this mod, or left as they are without it. While
/// the mod controls them, the launcher's own weapon settings have no effect.
pub(crate) const GUNS: usize = 154;
/// Strength of the generated rain (rain.rs).
pub(crate) const HAPTICS_RAIN: usize = 155;
/// Generated by steps.rs, not by the title.
pub(crate) const HAPTICS_FOOTSTEPS: usize = 156;
/// Strength of the generated snowfall (rain.rs).
pub(crate) const HAPTICS_SNOW: usize = 157;
/// Haptics strength of the snow under the player's feet (haptics/crunch.rs).
pub(crate) const HAPTICS_CRUNCH: usize = 158;
/// Whether less important effects are attenuated in favour of more important ones (haptics/order.rs), and the order of
/// importance.
pub(crate) const HAPTICS_PRIORITY: usize = 159;
pub(crate) const FELT_1: usize = 160;
pub(crate) const FELT_2: usize = 161;
pub(crate) const FELT_3: usize = 162;
pub(crate) const FELT_4: usize = 163;
pub(crate) const FELT_5: usize = 164;
pub(crate) const FELT_6: usize = 165;
pub(crate) const FELT_7: usize = 166;
pub(crate) const FELT_8: usize = 167;
pub(crate) const FELT_9: usize = 168;
/// Whether rain is felt in a car: with the roof closed, and with the roof open.
pub(crate) const HAPTICS_CLOSED: usize = 169;
pub(crate) const HAPTICS_OPEN: usize = 170;
pub(crate) const HAPTICS_FALLS: usize = 171;
pub(crate) const HAPTICS_JUMPS: usize = 172;
pub(crate) const HAPTICS_MENUS: usize = 173;
pub(crate) const HAPTICS_JOG: usize = 174;
pub(crate) const HAPTICS_SPRINT: usize = 175;
pub(crate) const HAPTICS_HANDS: usize = 176;
/// Whose trigger effects each vehicle type uses: same as [`TRIGGERS`], for these types only.
pub(crate) const CARS: usize = 177;
pub(crate) const BIKES: usize = 178;
pub(crate) const BOATS: usize = 179;
pub(crate) const AIRCRAFT: usize = 180;
/// Trigger effects derived from the title's haptic sounds (jolts.rs).
pub(crate) const CRASH_JOLT: usize = 181;
pub(crate) const RELOAD: usize = 182;
pub(crate) const HANDBRAKE: usize = 183;
/// Small actions of the player (haptics/small.rs), each with its own option: this one, and those from HAPTICS_FISTS on.
pub(crate) const HAPTICS_TORCH: usize = 184;
/// Generated vehicle effects (haptics/wheels.rs).
pub(crate) const HAPTICS_EXHAUST: usize = 185;
/// The swish of a passing vehicle (passing.rs): on foot, in a stationary vehicle, and while driving past another
/// vehicle.
pub(crate) const HAPTICS_PASSING: usize = 186;
/// Impacts of the player's fists and feet (haptics/fists.rs); strikes with a weapon, and opponents rammed into something (haptics/melee.rs).
pub(crate) const HAPTICS_FISTS: usize = 187;
/// Plants that brush against the player (haptics/grass.rs).
pub(crate) const HAPTICS_GRASS: usize = 188;
/// Contacts in cutscenes (haptics/scenes.rs).
pub(crate) const HAPTICS_SCENES: usize = 189;
/// Throws by the player (haptics/small.rs).
pub(crate) const HAPTICS_THROWS: usize = 190;
pub(crate) const HAPTICS_CALLS: usize = 191;
/// Engine start (haptics/starter.rs).
pub(crate) const HAPTICS_START: usize = 192;
/// Further generated vehicle effects (haptics/road.rs, haptics/engine.rs).
pub(crate) const HAPTICS_GROUND: usize = 193;
pub(crate) const HAPTICS_SLIDES: usize = 194;
/// The pulse of the ABS (haptics/road.rs), apart from the tyres that skid.
pub(crate) const HAPTICS_ABS: usize = 287;
/// The jerks of a misfiring engine (haptics/cough.rs).
pub(crate) const HAPTICS_COUGH: usize = 288;
/// The speed at which the engine is no longer felt (haptics/revving.rs, haptics/level.rs).
pub(crate) const HAPTICS_ENGINE_UNTIL: usize = 289;
/// The lighter and the flicked cigarette butt (haptics/clicks.rs), and the heartbeats on death (haptics/heart.rs).
pub(crate) const HAPTICS_LIGHTER: usize = 195;

/// Weapon-specific trigger effects (magic.rs).
pub(crate) const PISTOL_STORY: usize = 196;
pub(crate) const SHOTGUN_STORY: usize = 197;
pub(crate) const SNIPER_STORY: usize = 198;
/// Trigger effects of aircraft and boats on L2 and R2 (craft.rs): consecutive numbers from this one on.
pub(crate) const HELI_ROTOR: usize = 199;
pub(crate) const HELI_SKIDS: usize = 200;
pub(crate) const HELI_SHUDDER: usize = 201;
pub(crate) const PLANE_STALL: usize = 202;
pub(crate) const BOAT_WAVES: usize = 203;
pub(crate) const BOAT_HUMP: usize = 204;
pub(crate) const BOAT_GEAR: usize = 205;
pub(crate) const HELI_LOST: usize = 206;
pub(crate) const PLANE_WHEELS: usize = 207;
pub(crate) const PLANE_LOAD: usize = 208;
pub(crate) const PLANE_SPOOL: usize = 209;
pub(crate) const BOAT_AGROUND: usize = 210;
/// Situation-dependent pedal effects (pedals.rs).
pub(crate) const EDGE: usize = 211;
pub(crate) const AIR_BRAKES: usize = 212;
/// A flashbang that explodes near the player (dazed.rs): in the grips, and on the light bar.
pub(crate) const HAPTICS_FLASHBANG: usize = 213;
pub(crate) const FLASHBANG_LIGHT: usize = 214;
/// Further pedal effects; the first two apply to motorcycles as well.
pub(crate) const KERBS: usize = 215;
pub(crate) const FLAT_TYRE: usize = 216;
pub(crate) const BIKE_LIFTS: usize = 217;
pub(crate) const BIKE_IDLE: usize = 218;
/// Further gun effects (magic.rs), including those for all guns: consecutive numbers from this one on.
pub(crate) const SCOPE_HEART: usize = 219;
pub(crate) const AUTO_STORY: usize = 220;
pub(crate) const LAUNCHER_STORY: usize = 221;
pub(crate) const MAGAZINE_END: usize = 222;
pub(crate) const SOFT_SHOTS: usize = 223;
pub(crate) const HIT_TICKS: usize = 224;
pub(crate) const WEAK_HANDS: usize = 225;

/// Recoil of the player's guns in the grips (haptics/recoil.rs); the course of a burst; and whether single shots have
/// recoil too.
pub(crate) const HAPTICS_RECOIL: usize = 226;
/// The music of loudspeakers in a room (haptics/clubs.rs).
pub(crate) const HAPTICS_CLUBS: usize = 227;
/// The player's body on getting into and out of a vehicle, in addition to the door (haptics/seat.rs).
pub(crate) const HAPTICS_SEAT: usize = 228;
/// When rain and snow are felt on foot (rain.rs): only while standing, or also while walking and jogging; and only
/// while the camera points up.
pub(crate) const HAPTICS_WHILE: usize = 229;
pub(crate) const HAPTICS_SKY: usize = 230;
/// Scraping along the side of the vehicle (haptics/scrape.rs).
pub(crate) const HAPTICS_SCRAPING: usize = 231;
/// Binoculars, cameras and the zoom of a gun's scope (haptics/small.rs).
pub(crate) const HAPTICS_BINOCULARS: usize = 232;
/// Exclusive-mode output, bypassing Windows' mixer (haptics/route.rs).
pub(crate) const HAPTICS_STRAIGHT: usize = 233;
/// Feeding and petting animals (haptics/animals.rs).
pub(crate) const HAPTICS_ANIMALS: usize = 234;
/// Weights in the gym that are lowered or put away (haptics/weights.rs), footfalls on a treadmill, strokes on a bike
/// (haptics/cardio.rs).
pub(crate) const HAPTICS_GYM: usize = 235;
/// The metal detector (detector.rs): its tones in the grips, and its lamp on the light bar.
pub(crate) const HAPTICS_DETECTOR: usize = 236;
pub(crate) const DETECTOR_LIGHT: usize = 237;
/// Contacts of handled objects: drinks, pills, a fuel nozzle, switches (haptics/items.rs), a vial (haptics/vial.rs), a tattoo
/// machine (haptics/tattoo.rs).
pub(crate) const HAPTICS_THINGS: usize = 238;
/// Flat tyres, rims without a tyre, and tyres that burst (haptics/tyres.rs).
pub(crate) const HAPTICS_TYRES: usize = 239;
/// Hits that the player takes, and a stun gun (haptics/hurt.rs).
pub(crate) const HAPTICS_HURT: usize = 240;
/// Steps on stairs (steps.rs).
pub(crate) const HAPTICS_STAIRS: usize = 241;
/// Fishing: the bite, the reel and the pull of the fish (haptics/fishing.rs).
pub(crate) const HAPTICS_FISHING: usize = 242;
/// Nitrous injection: in the grips (haptics/nitrous.rs), and on R2 (pedals.rs).
pub(crate) const HAPTICS_NITRO: usize = 243;
pub(crate) const NITRO: usize = 244;
/// The turn signals on the light bar (fittings.rs, light.rs).
pub(crate) const SIGNAL_LIGHT: usize = 245;
/// Sharp turns and slides on foot (footing.rs).
pub(crate) const HAPTICS_FOOTING: usize = 246;
/// The resistance of a pedal fades while it is held (rest.rs).
pub(crate) const PEDAL_REST: usize = 247;
/// The strokes of the pedals of a bicycle (cycle.rs).
pub(crate) const BICYCLE_STROKES: usize = 248;
/// Strokes of the paddle in a kayak on R2 and L2 (paddle.rs).
pub(crate) const KAYAK_STROKES: usize = 249;
/// The inflatables: R2 as air in rubber (float.rs).
pub(crate) const RUBBER: usize = 250;
/// The bell and the freewheel of a bicycle in the grips (haptics/hub.rs).
pub(crate) const HAPTICS_BICYCLE: usize = 251;
/// Whether each kind of gun has a strength of its own, and these strengths, in the order of haptics/guns.rs.
pub(crate) const HAPTICS_SHOTS_EACH: usize = 252;
pub(crate) const HAPTICS_SHOTS_PISTOLS: usize = 253;
pub(crate) const HAPTICS_SHOTS_REVOLVERS: usize = 254;
pub(crate) const HAPTICS_SHOTS_SMGS: usize = 255;
pub(crate) const HAPTICS_SHOTS_RIFLES: usize = 256;
pub(crate) const HAPTICS_SHOTS_MACHINE_GUNS: usize = 257;
pub(crate) const HAPTICS_SHOTS_SHOTGUNS: usize = 258;
pub(crate) const HAPTICS_SHOTS_SNIPERS: usize = 259;
pub(crate) const HAPTICS_SHOTS_LAUNCHERS: usize = 260;
/// What follows the first blow of a shot (haptics/recoil.rs).
pub(crate) const HAPTICS_PUNCH: usize = 261;
/// In which gears the engine beats at high revs (revs.rs).
pub(crate) const REV_GEARS: usize = 262;
/// The lever of the handbrake (haptics/fittings.rs).
pub(crate) const HAPTICS_HANDBRAKE: usize = 263;
/// The angle from which on a vehicle that slides sideways is felt (haptics/road.rs).
pub(crate) const HAPTICS_DRIFT: usize = 264;
/// Heartbeat while the player aims in slow motion (haptics/heart.rs).
pub(crate) const HAPTICS_FOCUS: usize = 265;
/// When the lever of the handbrake is felt (handbrake.rs).
pub(crate) const HANDBRAKE_WHEN: usize = 266;
/// The flame of a molotov cocktail on the light bar (haptics/rag.rs), its colour, and the last place in the order of the effects.
pub(crate) const MOLOTOV_LIGHT: usize = 267;
pub(crate) const MOLOTOV_COLOUR: usize = 268;
pub(crate) const PLACE_14: usize = 269;
/// Up to which distance explosions are felt (haptics/blasts.rs).
pub(crate) const EXPLOSIONS_FROM: usize = 270;
/// The light bar while driving: braking makes the colour of the engine speed darker; and the colour of the handbrake
/// (light.rs).
pub(crate) const BRAKE_DIMS: usize = 271;
pub(crate) const HANDBRAKE_LIGHT: usize = 272;
/// The fuel gauge on the player lights, and how it fills up at the pump (gauge.rs).
pub(crate) const FUEL_LIGHTS: usize = 273;
pub(crate) const FUEL_FILLS: usize = 274;
/// The gauge check as the engine starts, and the dark moment of a gear change (light.rs).
pub(crate) const GAUGES: usize = 275;
pub(crate) const GEAR_LIGHT: usize = 276;
/// Brakes that fade when they are hot (heat.rs).
pub(crate) const BRAKE_FADE: usize = 277;
/// The depth at which the water colour is darkest (light.rs).
pub(crate) const WATER_DEPTH: usize = 278;
/// Focus on the light bar, and the last place in the order of the effects.
pub(crate) const FOCUS_COLOUR: usize = 279;
pub(crate) const PLACE_15: usize = 280;
/// The warning in a car that the police know; and the brightness at the edge of the area that the police search (watch.rs).
pub(crate) const KNOWN_CAR: usize = 281;
pub(crate) const SEARCH_EDGE: usize = 282;
/// The heart and the trembling hand while the player aims with low health (haptics/frail.rs).
pub(crate) const HAPTICS_HEART: usize = 283;
/// Lighter triggers of the guns while adrenaline is in effect.
pub(crate) const ADRENALINE_TRIGGERS: usize = 284;
/// The light bar while a stun gun has the player.
pub(crate) const STUN_COLOUR: usize = 285;
/// The speed of the game's time while the menu is open.
pub(crate) const MENU_SLOW: usize = 286;
/// A boat: the title's sounds of the water at its hull; and the hull as it falls back onto the water and in a sharp turn
/// (haptics/hull.rs).
pub(crate) const HAPTICS_HULL: usize = 290;
/// The light bar while the air under water runs out (breath.rs).
pub(crate) const AIR_LIGHT: usize = 291;
/// Single waves under the bow of a boat (haptics/hull.rs).
pub(crate) const HAPTICS_SWELL: usize = 292;
/// The light bar flashes with the headlights of a driver who flashes them at the player (beams.rs).
pub(crate) const FLASHED_AT: usize = 293;
/// The page of the own colours: the one that is selected there, and its three values.
pub(crate) const OWN_COLOUR: usize = 294;
pub(crate) const OWN_HUE: usize = 295;
pub(crate) const OWN_SATURATION: usize = 296;
pub(crate) const OWN_BRIGHTNESS: usize = 297;
/// Which effects the light bar shows ([`among`]).
pub(crate) const LIGHT_SHOWS: usize = 298;
/// One strength for everything on top of the others: the haptics, the triggers ([`felt`]) and the brightness of the light bar.
pub(crate) const OVERALL: usize = 299;
/// The player's car sinks and its engine drowns (sinks.rs), on the light bar.
pub(crate) const SINK_LIGHT: usize = 300;
/// Small knocks of the road get weaker in a row (haptics/habit.rs).
pub(crate) const HAPTICS_HABIT: usize = 301;
/// The five small lights while the game loads (loads.rs).
pub(crate) const LOADING_LIGHT: usize = 302;
/// On the page of the own colours: hue and saturation by a finger on the touchpad.
pub(crate) const OWN_TOUCH: usize = 303;
/// A finger on the touchpad moves the large map (drag.rs).
pub(crate) const MAP_FINGER: usize = 304;
/// Two fingers zoom it, and after a flick it glides on.
pub(crate) const MAP_PINCH: usize = 305;
pub(crate) const MAP_GLIDE: usize = 306;
/// A swipe that counts is felt (haptics/swiped.rs).
pub(crate) const SWIPE_FELT: usize = 307;
/// The player's phone under a finger (thumb.rs).
pub(crate) const PHONE_FINGER: usize = 308;
/// The font of the menu's texts (art.rs).
pub(crate) const FONT: usize = 309;
/// The engine of a stationary vehicle at idle, while the camera is right behind its exhaust (behind.rs, haptics/revving.rs).
pub(crate) const HAPTICS_ENGINE_CLOSE: usize = 310;
/// The sound of the engine at its redline in the grips (revs.rs).
pub(crate) const HAPTICS_ROAR: usize = 311;
/// The small effects are attenuated while many effects are felt within a few seconds (haptics/calm.rs): the rule, 0: off.
pub(crate) const HAPTICS_BALANCE: usize = 312;
/// The rounds of a gun push L2 out while the player aims (barrel.rs).
pub(crate) const BARREL: usize = 313;
/// A hit that the player takes while aiming pushes L2 out for a moment (barrel.rs).
pub(crate) const AIM_JERK: usize = 314;
/// The second stage of L2 while the player holds a gun: Focus (second.rs); where its wall is, and how hard.
pub(crate) const AIM_FOCUS: usize = 315;
pub(crate) const AIM_FOCUS_AT: usize = 316;
pub(crate) const AIM_FOCUS_WALL: usize = 317;
/// What a shot of the recoil feels like (haptics/recoil.rs).
pub(crate) const HAPTICS_STYLE: usize = 318;
/// Whether a drift is felt only as it begins, or for as long as it lasts (haptics/road.rs).
pub(crate) const HAPTICS_LONG: usize = 319;

/// The gas pedal's resistance only while the car pulls away: a choice of [`GAS`].
const PULLING_AWAY: u8 = 3;
/// The title's own two stages: a choice of [`GAS`] and of [`GRIP`].
const GAMES_GAS: u8 = 4;
const GAMES_GRIP: u8 = 5;
/// Weaker than light ([`crate::trigger::FEATHER`]); placed after the two above.
const FEATHER_GAS: u8 = 5;
const FEATHER_GRIP: u8 = 6;
/// A throttle that depends on the type of the vehicle (pedals.rs).
const OWN_GAS: u8 = 6;
const OWN_GRIP: u8 = 7;

/// The names of `light::PALETTE`, then those of the own colours ([`OWN_RGB`]).
const COLOUR_NAMES: &[&str] = &[
    "red", "coral", "orange", "amber", "yellow", "lemon", "lime", "green", "mint", "turquoise", "cyan", "sky blue", "royal blue", "blue", "indigo", "purple", "magenta", "hot pink", "pink", "crimson",
    "white", "warm white", "ice blue", "grey-blue", "lilac", "slate", "off", "custom 1", "custom 2", "custom 3", "custom 4",
];
/// The number of own colours, the last ones of every list of colours.
const OWNS: usize = COLOUR_NAMES.len() - crate::light::PALETTE.len();

/// Position of a colour in [`COLOUR_NAMES`].
const fn colour(name: &str) -> u8 {
    let mut i = 0;
    while i < COLOUR_NAMES.len() {
        let (a, b) = (COLOUR_NAMES[i].as_bytes(), name.as_bytes());
        let mut same = 0;
        while same < a.len() && same < b.len() && a[same] == b[same] {
            same += 1;
        }
        if same == a.len() && same == b.len() {
            return i as u8;
        }
        i += 1;
    }
    panic!("not one of the colours")
}
/// Positions of several colours in [`COLOUR_NAMES`].
const fn colours<const N: usize>(names: &[&str]) -> [u8; N] {
    let mut all = [0; N];
    let mut i = 0;
    while i < N {
        all[i] = colour(names[i]);
        i += 1;
    }
    all
}
/// The light bar's brightness, in steps of 5%.
const LEVELS: &[&str] = &[
    "0%", "5%", "10%", "15%", "20%", "25%", "30%", "35%", "40%", "45%", "50%", "55%", "60%", "65%", "70%", "75%", "80%", "85%", "90%", "95%", "100%",
];
/// The hue of an own colour (degrees).
const HUES: &[&str] = &[
    "0", "5", "10", "15", "20", "25", "30", "35", "40", "45", "50", "55", "60", "65", "70", "75", "80", "85", "90", "95", "100", "105", "110", "115",
    "120", "125", "130", "135", "140", "145", "150", "155", "160", "165", "170", "175", "180", "185", "190", "195", "200", "205", "210", "215", "220", "225", "230", "235",
    "240", "245", "250", "255", "260", "265", "270", "275", "280", "285", "290", "295", "300", "305", "310", "315", "320", "325", "330", "335", "340", "345", "350", "355",
];
/// Position of the lowest brightness of an own colour in [`LEVELS`].
const FAINTEST: usize = 2;
/// The lightning colours (limited to colours that lightning has, and the own ones), and their positions in [`COLOUR_NAMES`].
const BOLT_NAMES: &[&str] = &["white", "sky blue", "blue", "purple", "off", "custom 1", "custom 2", "custom 3", "custom 4"];
const BOLT_COLOURS: [u8; BOLT_NAMES.len()] = colours(BOLT_NAMES);
/// The water colours: the available shades of blue and the own colours, and their positions in [`COLOUR_NAMES`].
const WATER_NAMES: &[&str] = &["cyan", "sky blue", "blue", "custom 1", "custom 2", "custom 3", "custom 4"];
const WATER_COLOURS: [u8; WATER_NAMES.len()] = colours(WATER_NAMES);
/// The light bar effects, in the order of `EFFECTS` in light.rs, from the first place on.
const LIGHTS: &[&str] = &[
    "dying", "low health", "hit markers", "criminal profile", "relationship", "character switch", "focus", "adrenaline", "joint and cocaine", "police chase", "driving", "underwater", "lightning", "flashlight", "molotov",
];
/// The groups of haptics, numbered as in haptics/order.rs; listed in the default order, most important first.
pub(crate) const FELT: &[&str] = &[
    "explosions and crashes", "fights and falls", "gunshots", "weapon handling", "footsteps", "phone and menus", "engine and road", "water and parachute", "rain and snow",
];
const WITH_LAUNCHER: &[&str] = &{
    let mut names = ["launcher's"; COLOUR_NAMES.len() + 1];
    let mut i = 0;
    while i < COLOUR_NAMES.len() {
        names[i + 1] = COLOUR_NAMES[i];
        i += 1;
    }
    names
};

/// Actions of a swipe: those offered by the menu, and one that is only set in the ini, under the name it has there.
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
const RANK_HELP: &str = "One flash for each deed while the criminal profile is this one, three as it becomes this one. Off: nothing is shown.";
const GUN_HELP: &str = "Their shots, and their recoil in the grips. Off: you feel none of them.";

/// The strength of one kind of haptics, in steps of 5%; the overall strength has no "off" and goes up to 200%.
const SHARES: &[&str] = &[
    "off", "5%", "10%", "15%", "20%", "25%", "30%", "35%", "40%", "45%", "50%", "55%", "60%", "65%", "70%", "75%", "80%", "85%", "90%", "95%", "100%",
    "105%", "110%", "115%", "120%", "125%", "130%", "135%", "140%", "145%", "150%", "155%", "160%", "165%", "170%", "175%", "180%", "185%", "190%", "195%", "200%",
    "205%", "210%", "215%", "220%", "225%", "230%", "235%", "240%", "245%", "250%", "255%", "260%", "265%", "270%", "275%", "280%", "285%", "290%", "295%", "300%",
];
/// Choices for rain in a car.
const IN_A_CAR: &[&str] = &["off", "until you drive off", "always"];
/// When the light bar flashes with the headlights of others ([`flashed_now`]).
const FLASHED: &[&str] = &["off", "on foot only", "vehicles only", "always"];
const TOGETHER: &[&str] = SHARES.split_at(1).1.split_at(40).0;
/// The factor that 100% of each kind stands for, relative to the level of the title or of this mod's generator:
/// chosen for a balanced overall result. In the order of haptics/kinds.rs, then the others.
pub(crate) const KINDS_ARE: [f32; crate::haptics::KINDS] = [0.75, 0.5, 0.25, 0.75, 0.25, 0.75, 0.25, 0.25, 0.75, 0.5, 0.25, 0.5, 1.0, 0.25, 0.5, 0.75, 0.2];
/// The menu haptics are five times as loud as the phone haptics, too strong in comparison.
const RUMBLE_IS: f32 = 0.25;
/// The click when the two characters' hands meet: 40% of the title's level.
const HANDS_ARE: f32 = 0.4;
pub(crate) const RAIN_IS: f32 = 0.25;
pub(crate) const FOOTSTEPS_ARE: f32 = 0.25;
pub(crate) const SNOW_IS: f32 = 0.5;
pub(crate) const CRUNCH_IS: f32 = 0.2;

pub(crate) const CHOICES: [Choice; 320] = [
    choice("triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("weapon_strength", "Resistance strength", GUN_STRENGTHS, 2, STRENGTH_HELP),
    choice("weapon_pull", "Firing: R2 resistance", &["off", "light", "by weapon", "unchanged", "at the shot"], 4,
        "By weapon: pistols, rifles and shotguns each feel different. At the shot: that too, and R2 gives way just as the gun fires. Unchanged: as the game has it."),
    choice("weapon_fire", "Firing: R2 buzz", &["off", "light", "normal", "strong", "a kick per shot"], 4,
        "The shaking of R2 while an automatic weapon fires. A kick per shot: one push for each round, of single shots too."),
    choice("weapon_aim", "Aiming: L2 resistance", &["off", "light", "by weapon", "into the sights"], 2,
        "By weapon: heavier weapons are felt earlier in the pull. Into the sights: L2 gives way once as you bring a heavier one up, the stock clicks against your shoulder, and L2 is free while you aim."),
    choice("grenade_click", "Grenade: R2 click", SWITCH, 1, "A small click at the very end of R2, like a pin being pulled."),
    choice("throttle", "Car gas: R2 resistance", &["off", "light", "light, from half", "light, pulling away", "unchanged", "feather, from half", "by car"], OWN_GAS,
        "By car: sports cars, old ones, trucks and electric ones each have their own. From half: the first half of R2 free. Feather: half of light. Pulling away: only until the car is moving fast. Unchanged: as the game has it (requested by YFTX04)."),
    choice("brake", "Brake: L2 resistance", BRAKES[0], OWN_BRAKE, "By car: sports cars, old ones, trucks and electric ones each have their own. All grow the further you press, like a real brake. Feather: about half of light."),
    choice("abs_pulse", "ABS: L2 pulse", PULSES, 1, ABS_HELP),
    choice("reverse", "Reversing: L2 like the gas", SWITCH, 1, "When L2 drives backwards it feels like the gas, not the brake. It has the notch of the speed limiter if you have set a strength for that."),
    choice("menu_size", "Size", &["70%", "80%", "90%", "100%", "110%", "120%", "130%"], 3, "How big this menu is."),
    choice("menu_place", "Position", &["top left", "bottom left", "middle", "top right", "bottom right"], 3, "Where this menu is on the screen."),
    choice("menu_opacity", "Background", &["40%", "60%", "75%", "90%", "100%"], 3, "How solid the menu's background is."),
    choice("menu_picture", "Picture", SWITCH, 1, "The picture at the left of this menu."),
    choice("menu_language", "Language", crate::lang::CODES, 0, "The menu's language. Auto: as in Windows."),
    choice("empty_weapon_click", "No ammo: R2 click", SWITCH, 1, "A small click at the very end of R2 when you aim with no ammo left. While reloading R2 stays free. Off: no click."),
    choice("start_car", "Car start: two clicks", SWITCH, 1, "L2 and R2: light, with two clicks, like a key in the ignition."),
    choice("start_motorcycle", "Motorcycle start: kick", SWITCH, 1, "L2 and R2: a lever pushed by foot, heavier and heavier, then a click."),
    choice("motorcycle_throttle", "Motorcycle gas: R2 resistance", &["off", "light", "medium", "strong", "light, from half", "unchanged", "feather, from half", "by motorcycle"], OWN_GRIP,
        "The spring of the throttle grip, jet skis too. By motorcycle: choppers, sports motorcycles and scooters each have their own. From half: the first half of R2 free. Feather: half of light. Unchanged: as the game has it (requested by YFTX04)."),
    choice("brake_free_travel", "Brake: L2 free travel", &["20%", "30%", "40%", "50%"], 0, FREE_TRAVEL_HELP),
    choice("bicycle_pedals", "Bicycle: R2 resistance", &["off", "light", "light once it rolls"], 1, "Light once it rolls: heavier as you set off, lighter the faster you go."),
    choice("car_strength", "Resistance strength", STRENGTHS, 0, STRENGTH_HELP),
    choice("motorcycle_strength", "Resistance strength", STRENGTHS, 0, STRENGTH_HELP),
    choice("motorcycle_brake", "Brake: L2 resistance", BRAKES[1], OWN_BRAKE,
        "By motorcycle: choppers, sports motorcycles and scooters each have their own. All grow the further you press, like a real brake. Feather: about half of light."),
    choice("motorcycle_abs_pulse", "ABS: L2 pulse", PULSES, 1, ABS_HELP),
    choice("boat_throttle", "Boat: L2 and R2 resistance", &["off", "light", "light, from half", "medium"], 2, "The spring of the throttle lever: ahead on R2, back on L2. From half: the first half of the pull free."),
    choice("boat_engine_buzz", "Engine: R2 buzz", BUZZES, 0, "The engine at full throttle, until you go fast."),
    choice("gym_strength", "Resistance strength", &["off", "light weight baby", "medium", "yeah buddy"], 2, "How heavy the weights and the kettlebell feel. Off: no resistance, only buzzes and jolts."),
    choice("gym_weights", "Weights: L2 and R2 resistance", &["off", "unchanged", "growing"], 2, "Growing: the slower a rep goes up, the harder the next one."),
    choice("gym_kettlebell", "Kettlebell: L2 and R2 resistance", SWITCH, 1, "The game itself gives nothing here."),
    choice("gym_struggle_buzz", "Too heavy: L2 and R2 buzz", BUZZES, 2, "When a weight is too heavy, or your arms get tired."),
    choice("gym_hit_jolt", "Hit by the bar: jolt", BUZZES, 2, "When you let a weight down too fast."),
    choice("gym_leg_jolt", "Leg machines: short jolt", SWITCH, 1, "When you let go of a leg extension and the weight falls back."),
    choice("fishing_rod", "Rod: pull and cast", SWITCH, 1, "R2 is light as you pull the rod back, and is pushed back as you let go for the cast. L2 stays free."),
    choice("fishing_bite", "Bite: jolt", BUZZES, 2, "A light tremble: too early. A strong jolt: press R2."),
    choice("fishing_line_cut", "Cutting the line: two snips", SWITCH, 1, "When you cut the line with circle."),
    choice("plane_levers", "Plane: L2 and R2 resistance", &["off", "light", "medium"], 1, "R2 pushes the throttle forward, L2 back."),
    choice("plane_engine_buzz", "Take-off: R2 buzz", BUZZES, 1, "Plane: the engine at full throttle, until you go fast. Helicopter: the rotor, until just after you lift off."),
    choice("plane_start", "Engine start: R2", SWITCH, 1, "Plane: a lever pushed forward. Helicopter: a switch that clicks."),
    choice("helicopter_up", "Helicopter: R2 resistance", &["off", "light", "medium", "firm"], 1, "The lever at the seat, pulled up to climb."),
    choice("helicopter_down", "Helicopter: L2 resistance", &["off", "light", "medium", "firm"], 1, "The same lever, lowered to descend."),
    choice("speed_limiter", "Speed limiter: R2 notch", &["off", "light", "medium", "firm", "extra firm", "as your launcher"], AS_LAUNCHER,
        "A notch in R2's pull for your finger to rest on, in cars and on motorcycles. Light: as on the PS5. As your launcher: light while its limiter is on. Below the notch R2 has no other effects, not even gear changes, so that your finger does not slip past it. Requested by Negpa."),
    choice("speed_limiter_at", "Speed limiter: notch at", &["30%", "40%", "50%", "60%", "70%", "80%", "90%"], 4, "Where the notch is in R2's pull. 70%: as on the PS5. If your launcher has a speed limiter, its limit ends at the notch, wherever you put it."),
    choice("heavy_brake", "Trucks and buses: brake", &["as a car", "firmer", "much firmer"], 1, "Trucks, buses, construction, fire and army vehicles brake heavier on L2. Not with the brake by car: there they have their own."),
    choice("burnout_buzz", "Wheelspin: R2 buzz", BUZZES, 0, "R2 shakes while the wheels spin, in place or as you drive on snow, mud or a wet road, the harder the further it is pulled. It knocks once as they grip again. Motorcycles too."),
    choice("landing_jolt", "Landing: jolt", BUZZES, 1, "A short thump in both triggers when the car comes down from a jump."),
    choice("damaged_engine", "Damaged engine: R2 coughs", &["off", "rarely", "sometimes", "often"], 0, "Below half its health the engine coughs on the gas, more often the worse it is. Motorcycles too."),
    choice("top_speed_buzz", "Top speed: R2 buzz", &["off", "short", "constant"], 0, "At full gas, when the speed rises no more; motorcycles too. Short: once, and again only after you let off the gas."),
    choice("gear_shift", "Gear change: on the gas", BUZZES, 1, "A gear change on the gas: R2 lets go, snaps back and buzzes, like a gear clicking in. Not below the notch of the speed limiter."),
    choice("gear_shift_braking", "Gear change: while braking", BUZZES, 0, "A gear change while you brake: the same on L2."),
    choice("refuel", "Refuelling: R2", BUZZES, 2, "At the pump, R2 is the lever of the nozzle: loose at first, then it pushes back for as long as you hold it. With a full tank it snaps against your finger and lets go."),
    choice("haptics_fuel", "Refuelling: the fuel", SHARES, 20, "The fuel gurgles in your right hand for as long as it flows, and the valve of the nozzle knocks as it shuts off."),
    choice("motorcycle_gear_shift", "Gear change: on the gas", BUZZES, 1, "A motorcycle's gear change on the gas: the throttle lets go for a moment and snaps back, like a quickshifter's cut."),
    choice("motorcycle_gear_shift_braking", "Gear change: while braking", BUZZES, 0, "A motorcycle's gear change while you brake: the same on L2."),
    choice("rev_limiter_buzz", "Engine in R2: strength", BUZZES, 2, "How hard the engine beats against your finger close to the redline."),
    choice("motorcycle_rev_limiter_buzz", "Engine in R2: strength", BUZZES, 2, "How hard the engine beats against your finger close to the redline."),
    choice("inflatables", "Inflatables: L2 and R2", &["off", "light, from half", "light", "medium", "firm", "buzz", "strong buzz"], 1,
        "The flamingo and the towring. Resistance on both triggers, or a buzz in R2 as you paddle. Off: as the game has it."),
    choice("full_pedal_light", "Full gas or brake: light bar blinks", &["off", "light", "strong"], 0,
        "At full gas or full brake the light bar blinks, each in its own colour. Light: it dims in between. Strong: it goes dark. Turns off \"Engine speed: light bar\"."),
    choice("check_updates", "Check for updates", SWITCH, 1,
        "At start-up, asks GitHub once whether a newer version is out. If so, a short notice is shown in the game."),
    choice("rpm_light", "Engine speed: light bar", &["off", "shift light", "colours", "both"], 3,
        "Shift light: a blink near the redline, while there is a gear to shift up to. Colours: the three below, by the revs. Both: together. Turns off \"Full gas or brake: light bar blinks\"."),
    choice("gas_light_colour", "Full gas: colour", WITH_LAUNCHER, 1 + colour("red"), "The colour it blinks in. Launcher's: the one your launcher shows."),
    choice("brake_light_colour", "Full brake: colour", WITH_LAUNCHER, 1 + colour("white"), "The colour it blinks in. Launcher's: the one your launcher shows."),
    choice("shift_light_colour", "Shift light: colour", COLOUR_NAMES, colour("red"), "The colour the shift light blinks in."),
    choice("revs_low_colour", "Low revs: colour", COLOUR_NAMES, colour("yellow"), "The bar goes from the first of these three colours through the second to the third as the engine speeds up."),
    choice("revs_middle_colour", "Middle revs: colour", COLOUR_NAMES, colour("orange"), "The bar goes from the first of these three colours through the second to the third as the engine speeds up."),
    choice("revs_high_colour", "High revs: colour", COLOUR_NAMES, colour("red"), "The bar goes from the first of these three colours through the second to the third as the engine speeds up."),
    choice("low_health_light", "Low health: light bar pulses", &["off", "under 20%", "under 30%", "under 40%"], 1, "The bar pulses like a heart while your health is below this: the lower it is, the faster. In a vehicle it stops as soon as you recover."),
    choice("low_health_colour", "Low health: colour", COLOUR_NAMES, colour("red"), "The colour it pulses in."),
    choice("police_light", "Police chase: light bar", SWITCH, 1, "Two colours in turn, like their lights: a few quick ones as it begins, then slower, and slower still while they have lost you."),
    choice("police_first_colour", "First colour", COLOUR_NAMES, colour("red"), "The two colours in turn while the police are after you."),
    choice("police_second_colour", "Second colour", COLOUR_NAMES, colour("blue"), "The two colours in turn while the police are after you."),
    choice("flashlight_light", "Flashlight: light bar", SWITCH, 1, "The bar shines steadily while your flashlight is on."),
    choice("flashlight_colour", "Flashlight: colour", COLOUR_NAMES, colour("white"), "The colour while your flashlight is on."),
    choice("light_priority_1", "1st place", LIGHTS, 0, ORDER_HELP),
    choice("light_priority_2", "2nd place", LIGHTS, 1, ORDER_HELP),
    choice("light_priority_3", "3rd place", LIGHTS, 2, ORDER_HELP),
    choice("light_priority_4", "4th place", LIGHTS, 3, ORDER_HELP),
    choice("light_bar_colour", "Default colour", WITH_LAUNCHER, 1 + colour("off"), "The bar's colour when no effect is on. Launcher's: the one your launcher shows."),
    choice("light_bar", "Light bar", &["on", "launcher's", "off"], 0, "On: the effects below. Launcher's: this mod leaves the bar alone. Off: always dark, whatever is set below."),
    choice("wanted_stars", "Wanted stars: small lights", SWITCH, 1, "The five small lights under the touchpad show the stars, dim in the map's outer circle while a crime is only reported. At six the middle one blinks; all blink once the police lose you."),
    choice("sticky_bomb_button", "Sticky bomb: R2 button", SWITCH, 1, "Free, then a click at the very end as the bomb is armed; after it R2 pushes back while you let go, like a button's spring."),
    choice("boat_light", "Boats: light bar", &["off", "engine speed", "speed", "throttle"], 0, "Engine speed, speed: in the colours for low, middle and high revs, under Cars and motorcycles. Throttle: the further you pull, the brighter. Off: the default colour."),
    choice("healed_colour", "Healed to half: colour", COLOUR_NAMES, colour("green"), "Shown for a moment when your health is back at 50% after it was under 40%. Off: nothing is shown."),
    choice("light_priority_5", "5th place", LIGHTS, 4, ORDER_HELP),
    choice("light_priority_6", "6th place", LIGHTS, 5, ORDER_HELP),
    choice("lightning_colour", "Lightning: colour", BOLT_NAMES, 0, "With each flash of lightning in the sky the bar flashes and fades. Off: it does not."),
    choice("adrenaline_colour", "Adrenaline: colour", COLOUR_NAMES, colour("yellow"), "Shown for as long as an adrenaline shot, cocaine or a joint works. Off: nothing is shown."),
    choice("death_colour", "Death: heartbeat colour", COLOUR_NAMES, colour("red"), "Your character's last heartbeats, each pair fainter and later than the one before. Off: nothing is shown."),
    choice("light_bar_brightness", "Brightness", LEVELS, 20, "How bright the light bar is, with an effect or without one. 0%: always dark."),
    choice("storm_dark", "Storm: bar goes dark", SWITCH, 1, "While there is lightning in the sky the default colour goes dark, so the flashes stand out. It is back 20 seconds after the last one."),
    choice("plane_light", "Planes: light bar", &["off", "engine speed", "speed", "throttle", "beacon"], 0, "Engine speed, speed: in the colours for low, middle and high revs, under Cars and motorcycles. Throttle: the further you pull, the brighter. Beacon: a flash a second."),
    choice("helicopter_light", "Helicopters: light bar", &["off", "speed", "throttle", "beacon"], 0, "Speed: in the colours for low, middle and high revs, under Cars and motorcycles. Throttle: the further you pull, the brighter. Beacon: a flash a second."),
    choice("throttle_r2_colour", "Throttle: R2 colour", COLOUR_NAMES, colour("sky blue"), "While R2 is pulled: ahead, or up in a helicopter."),
    choice("throttle_l2_colour", "Throttle: L2 colour", COLOUR_NAMES, colour("orange"), "While L2 is pulled: back, or down in a helicopter."),
    choice("beacon_colour", "Beacon: colour", COLOUR_NAMES, colour("red"), "The colour of its flash. On real aircraft it is red."),
    choice("underwater_light", "Underwater: light bar", SWITCH, 1, "Under water the bar shines in the colour below instead of the default colour."),
    choice("underwater_colour", "Underwater: colour", WATER_NAMES, 0, "The colour of the water."),
    choice("parachute_lines", "Parachute: L2 and R2 resistance", &["off", "light, from half", "light", "medium", "firm"], 1, "L2 pulls the left line down, R2 the right one: heavier the further you pull. From half: the first half of the pull free."),
    choice("parachute_jolt", "Parachute opens: jolt", BUZZES, 2, "A tug in both triggers as the canopy catches the air."),
    choice("kayak", "Kayak: L2 and R2 resistance", &["off", "light, from half", "light", "medium", "firm"], 1,
        "Both triggers push back as you paddle. From half: the first half of the pull free. Off: as the game has it."),
    choice("motorcycle_brake_free_travel", "Brake: L2 free travel", &["20%", "30%", "40%", "50%"], 0, FREE_TRAVEL_HELP),
    choice("revs_low_brightness", "Low revs: brightness", LEVELS, 10, "How bright the bar is at low revs, as a share of its brightness. From the middle revs on it has all of it."),
    choice("jason_colour", "Switch to Jason: colour", COLOUR_NAMES, colour("sky blue"), "Shown for a moment when you switch to this character, load a game with it or come back after dying. Off: nothing is shown."),
    choice("lucia_colour", "Switch to Lucia: colour", COLOUR_NAMES, colour("magenta"), "Shown for a moment when you switch to this character, load a game with it or come back after dying. Off: nothing is shown."),
    choice("character_colour_stays", "Keep the colour", SWITCH, 0, "The character's colour stays, in place of the default colour. Every other effect goes before it."),
    choice("joint_colour", "Joint: colour", COLOUR_NAMES, colour("lime"), "Shown while you smoke it, until it works. Off: nothing is shown."),
    choice("cocaine_colour", "Cocaine: colour", COLOUR_NAMES, colour("white"), "Shown while you take it, until the adrenaline sets in. Off: nothing is shown."),
    choice("downed_colour", "Downed: colour", COLOUR_NAMES, colour("yellow"), "A flash when someone you shot can no longer fight but is alive, like the mark at the crosshair. Off: nothing is shown."),
    choice("killed_colour", "Killed: colour", COLOUR_NAMES, colour("red"), "A flash when you kill someone you aimed at, like the mark at the crosshair. Off: nothing is shown."),
    choice("profile_down_colour", "Down: colour", COLOUR_NAMES, colour("purple"), "The game's purple devil: a violent action. Off: nothing is shown."),
    choice("profile_up_colour", "Up: colour", COLOUR_NAMES, colour("yellow"), "The game's yellow devil: a professional action. Off: nothing is shown."),
    choice("relationship_down_colour", "Relationship down: colour", COLOUR_NAMES, colour("lilac"), "The broken heart: Jason and Lucia drift apart. The colour goes out slowly. Down a whole level: three times. Off: nothing is shown."),
    choice("relationship_up_colour", "Relationship up: colour", COLOUR_NAMES, colour("hot pink"), "The pink heart: Jason and Lucia grow closer. The colour slowly lights up. Up a whole level: three times. Off: nothing is shown."),
    choice("light_priority_7", "7th place", LIGHTS, 6, ORDER_HELP),
    choice("light_priority_8", "8th place", LIGHTS, 7, ORDER_HELP),
    choice("light_priority_9", "9th place", LIGHTS, 8, ORDER_HELP),
    choice("light_priority_10", "10th place", LIGHTS, 9, ORDER_HELP),
    choice("light_priority_11", "11th place", LIGHTS, 10, ORDER_HELP),
    choice("light_priority_12", "12th place", LIGHTS, 11, ORDER_HELP),
    choice("light_priority_13", "13th place", LIGHTS, 12, ORDER_HELP),
    choice("professional_colour", "Professional: colour", COLOUR_NAMES, colour("yellow"), RANK_HELP),
    choice("hardened_colour", "Hardened: colour", COLOUR_NAMES, colour("orange"), RANK_HELP),
    choice("violent_colour", "Violent: colour", COLOUR_NAMES, colour("purple"), RANK_HELP),
    choice("psycho_colour", "Psycho: colour", COLOUR_NAMES, colour("lilac"), RANK_HELP),
    choice("irredeemable_colour", "Irredeemable: colour", COLOUR_NAMES, colour("slate"), "It appears and slowly goes out: as the criminal profile becomes this one, and for each deed while it is. Off: nothing is shown."),
    choice("profile_up_down", "Up and down", SWITCH, 0, "One flash as the profile goes up or down, three as it becomes another one. Turns off the separate colours."),
    choice("profile_colours", "Separate colours", SWITCH, 1, "Each profile has a colour of its own: one flash as the profile goes up or down, three as it becomes another one. Irredeemable appears once and slowly goes out. Turns off \"Up and down\"."),
    choice("hold_hands", "Hold hands: R2 resistance", &["off", "light, from 90%", "light, from 80%", "light, from 70%", "light, from half", "light", "medium"], 1, "A soft squeeze while Jason and Lucia hold hands. From 70%: only at the end of the pull."),
    choice("hold_hands_heartbeat", "Heartbeat: R2", BUZZES, 0, "A heartbeat in R2 for as long as they hold hands."),
    choice("siren_light", "Your own siren: light bar", &["off", "for a moment", "while it is on"], 1, "The two colours in turn. For a moment: a few quick ones as you turn the siren on. While it is on: all the time."),
    choice("swipe_up", "Swipe up", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_down", "Swipe down", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_left", "Swipe left", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_right", "Swipe right", &SWIPES, 0, SWIPE_HELP),
    choice("swipe_length", "Swipe length", &["short", "medium", "long"], 1, "How far the finger has to go. Longer: no swipe by accident."),
    choice("hold_hands_light", "Hold hands: light bar", SWITCH, 1, "Two hearts beat softly while they hold hands: one in Jason's colour, then one in Lucia's, as set for \"Switch to\". Whatever else the bar has to show comes first."),
    choice("haptics", "Haptic feedback", &["launcher's", "on"], 0, "On: the game's own haptics and those of this mod. It needs the USB cable. Turn the vibration in the game's settings and the haptics of your launcher off, or you may feel things twice. Launcher's: this mod plays none."),
    choice("haptics_strength", "Strength", TOGETHER, 19, "How strong all of it is together."),
    choice("haptics_steps", "Landings", SHARES, 20, "After a jump or a fall. The higher, the harder."),
    choice("haptics_fights", "Fights: swings and grabs", SHARES, 20, "The rest of a fight: the swing of an arm, a grab, clothes, and the wind in a free fall. What you hit and what hits you have their own options."),
    choice("haptics_shots", "Gunshots", SHARES, 20, "Every shot, also from a vehicle's own guns. A stun gun crackles in your right hand, for as long as it stuns somebody."),
    choice("haptics_weapon_handling", "Weapon handling", SHARES, 20, "The pump of a shotgun, the bolt of a sniper rifle, reloading, the slide as you load a gun or check its chamber, the pin of a grenade."),
    choice("haptics_explosions", "Explosions", SHARES, 20, "Grenades, rockets, burning vehicles."),
    choice("haptics_engines", "Engines", SHARES, 20, "A car's as you rev it on the spot, with the handbrake or the brake held, not while you drive. Boats and aircraft: as you hear them."),
    choice("haptics_road", "Road and suspension", SHARES, 20, "What the wheels hit, one dry knock each: raised reflectors, joints, kerbs, potholes, rails."),
    choice("haptics_crashes", "Crashes", SHARES, 20, "Vehicles and things that hit each other or break."),
    choice("haptics_doors", "Doors and parts of a car", SHARES, 20, "Getting in and out, and the doors that you open on foot. Boot, bonnet, windows and roof, the switches of the lights and the tick of the indicators. In the tuning shop each part as it goes on."),
    choice("haptics_water", "Water", SHARES, 20, "Swimming, wading, your steps in puddles, and the paddle of a kayak."),
    choice("haptics_weather", "Thunder", SHARES, 0, "Near and far. With the feel \"clear\" only the sharp claps, as a dry crack, and nothing of those that roll."),
    choice("haptics_parachute", "Parachute", SHARES, 20, "The canopy and its lines."),
    choice("haptics_phone", "Phone", SHARES, 20, "The phone, and the weapon wheel."),
    choice("haptics_other", "Everything else", SHARES, 20, "What is none of the others."),
    choice("haptics_rumble", "Classic rumble", SHARES, 0, "The game's old buzz, as on any controller with two motors, played under the haptics. Off: haptics only."),
    choice("haptics_feel", "Feel", &["clear", "soft", "smooth", "detailed", "raw"], 0,
        "Clear is recommended: single, crisp contacts instead of a hum, and most effects of this mod are only there with it. The others are the older ones, from the softest to the game's own."),
    choice("weapon_triggers", "Weapon triggers", &["unchanged", "enhanced"], 1, "Enhanced: this mod's. Unchanged: as without it, so your launcher's own settings for guns work. Vehicles and the rest stay this mod's."),
    choice("haptics_rain", "Rain", SHARES, 20, "Drops on you, on the roof of a car, on a motorcycle."),
    choice("haptics_footsteps", "Steps: walking", SHARES, 0, "Each step you take on level ground, left and right."),
    choice("haptics_snow", "Snow", SHARES, 20, "Soft flakes on you, and on a motorcycle."),
    choice("haptics_crunch", "Steps: in snow", SHARES, 0, "Your steps where snow lies, in place of the strengths for walking and running."),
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
    choice("haptics_jumps", "Jumps", SHARES, 20, "Taking off, and each hand and foot that gets hold as you climb: a fence rattles, a ladder clanks, a wall is dull, wood is hollow."),
    choice("haptics_menus", "Menus", SHARES, 20, "The pause menu and the map."),
    choice("haptics_jogging", "Steps: fast walk", SHARES, 0, "Each step of a fast walk on level ground, left and right."),
    choice("haptics_running", "Steps: running", SHARES, 0, "Each step as you run on level ground, left and right."),
    choice("haptics_hands", "Holding hands", SHARES, 20, "A short click as Jason's and Lucia's hands meet."),
    choice("car_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("motorcycle_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("boat_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("plane_triggers", "Triggers", WHOSE, 2, WHOSE_HELP),
    choice("crash_jolt", "Crash or explosion: L2 and R2 jolt", BUZZES, 0,
        "A jolt in L2 and R2 as you crash, or as something blows up near you, on foot too: as hard as the game has it. Explosions need the haptic feedback."),
    choice("reload_clicks", "Reloading: L2 and R2 clicks", BUZZES, 0,
        "The magazine clicks on L2 and the bolt on R2, just as the haptics have them; a shotgun's pump or a sniper rifle's bolt on L2 after the shot."),
    choice("handbrake_turn_l2", "Handbrake turn: L2 clicks", BUZZES, 0, "Three quick clicks in L2 as you pull the handbrake while you drive. The lever in the grips has its own option: Haptics > Vehicles > Handbrake."),
    choice("haptics_flashlight", "Flashlight", SHARES, 20, "The click of its switch as it goes on, and a lower one as you switch it off or put it away. Nothing else of it is felt."),
    choice("haptics_exhaust", "Exhaust bangs", SHARES, 20, "Dry cracks from behind as you let go of the gas or the gear changes."),
    choice("haptics_passing", "Passing vehicles", SHARES, 20, "The wind of a vehicle that passes you closely, on its side: as you drive, in your car while it stands, and on foot. The closer and the faster, the stronger; the larger, the deeper and longer. As you drive, a post or a wall is a short one."),
    choice("haptics_fists", "Melee: fists and weapons", SHARES, 20, "A weapon, or somebody you ram into a car or a wall, pushes back in both hands. A fist or a kick is felt on its own side: a head is hard, a body dull, metal rings, wood is hollow, glass cracks."),
    choice("haptics_grass", "Tall grass and bushes", SHARES, 20,
        "The blades along your hands and legs as you hurry through it in a crouch, nothing at a slow pace. In a vehicle: bushes, and fields of tall plants."),
    choice("haptics_cutscenes", "Cutscenes", SHARES, 20, "One short click for what happens in a cutscene, as you hear it: a bottle, a hand on a door, a blow, a shot."),
    choice("haptics_throwing", "Throwing", SHARES, 20, "A flick as it leaves your hand, a knock where a knife sticks, a click as you pick it up. Glass that breaks near you, and what falls out of somebody's hand because of you."),
    choice("haptics_ringtones", "Ringtones and messages", SHARES, 20, "Your phone buzzes in the rhythm of its ringtone, also as you choose one on the phone. A message is two dry clicks, with the two notes of its tone."),
    choice("haptics_engine_start", "Engine start", SHARES, 20, "Crisp instead of a rumble: the starter grinds, and the engine catches with a dry kick. Off: just as the game has it."),
    choice("haptics_ground", "Ground under the wheels", SHARES, 0, "Gravel, grass and sand under each front wheel, for as long as you roll over them. Nothing on a road or in snow. Bumps and kerbs do not need it."),
    choice("haptics_slides", "Drifts and skids", SHARES, 20, "The moment your tyres let go, in a drift or with locked wheels. For more than that moment, set the row below to long."),
    choice("haptics_lighter", "Lighter and cigarettes", SHARES, 20,
        "The wheel's scratch, the spark and the lid as your character lights a cigarette, a joint or a molotov, and the flick of the finger that throws the butt away."),
    choice("pistol_special", "Pistols: slide and reset", BUZZES, 2,
        "R2 gives way with the shot, kicks, and clicks where you have let it out far enough to fire again: from there the next pull is short. Semi-automatic rifles too. Strong: stiff until the gun fires."),
    choice("shotgun_special", "Shotguns: pump and barrels", BUZZES, 2,
        "A long, heavy pull that gives way with the shot, a hard kick, and the pump goes back and forth in L2. With two barrels, each has a pull of its own. Strong: stiff until the gun fires."),
    choice("sniper_special", "Sniper rifles: glass and bolt", BUZZES, 2,
        "A light pull up to a thin wall where your finger rests, and that breaks with the shot. Then the bolt works in L2, and a tick says that the gun is ready. Strong: stiff until it fires."),
    choice("helicopter_rotor", "Helicopter: rotor and take-off", BUZZES, 2,
        "Each beat of the rotor as it comes up to speed. R2 gets heavier until the ground lets go, and is light again as you fly ahead."),
    choice("helicopter_skids", "Helicopter: cushion and skids", BUZZES, 2, "Just above the ground the air under the rotor pushes back in L2. Then a tap for each skid, as hard as you come down."),
    choice("helicopter_shudder", "Helicopter: into forward flight", BUZZES, 2, "L2 and R2 shake for a moment as you go from hovering to flying ahead, as real helicopters do."),
    choice("plane_stick_shaker", "Plane: stick shaker", BUZZES, 2,
        "As in an airliner before it stalls: too slow with the nose too high, both rattle, closer and closer together. Nose down, and it is over."),
    choice("boat_waves", "Jumps: propeller and landing", BUZZES, 2, "After a jump R2 falls into nothing until the boat is back in the water. One bang in L2 and R2 as it lands, as hard as it falls. Of many jumps in a row each is weaker. Waves and small hops: nothing."),
    choice("boat_planing", "Setting off: R2 gives way", BUZZES, 2, "R2 gets heavier as the bow comes up, and gives way as the boat gets on top of its own wave."),
    choice("boat_gear", "Ahead and astern: the gear", BUZZES, 2,
        "From ahead to astern L2 is stiff until the engine is slow enough, and gives way as the gear goes in; back again R2. Out of neutral both click."),
    choice("helicopter_shot_down", "Helicopter: shot down", BUZZES, 2,
        "The engine dies in the air: one hard knock, then R2 is slack and L2 stiff. Without the tail rotor they push back in turn as you spin."),
    choice("plane_wheels", "Plane: runway, touchdown, gear", BUZZES, 2,
        "Each joint of the runway, the nose wheel in R2 and the main ones in L2, and nothing at all once you fly. Each knocks as it touches down, and the gear as it locks."),
    choice("plane_load", "Weight in tight turns and dives", BUZZES, 2,
        "The harder you pull out of a dive or into a turn, the heavier R2 gets. Over the top of a loop it weighs nothing. In a plane L2 is the air: the faster you dive, the stiffer it gets."),
    choice("plane_engine_lag", "Plane: engine that needs time", BUZZES, 2, "Press R2 faster than the engine speeds up and you meet a wall that moves away as it comes after you."),
    choice("boat_aground", "Aground: stiff levers", BUZZES, 2, "On a beach or a sandbank L2 and R2 are dead and hard until the boat floats again."),
    choice("edge_of_grip", "Edge of the grip", BUZZES, 2, "Just before the wheels of this car lock on this ground, L2 gets firmer. Just where they begin to spin in this gear, R2 has a wall. Motorcycles: only R2, also where the front wheel comes up."),
    choice("air_brakes", "Trucks and buses: air brakes", BUZZES, 2, "The air goes out of the brakes as you let go of L2: a short flutter that dies away."),
    choice("haptics_flashbang", "Flashbang", SHARES, 20, "After the bang nothing at all for a moment. Then your ears ring over a few heartbeats, and all else comes back weak and dull before it is sharp again: the closer it was, the longer."),
    choice("flashbang_colour", "Flashbang: colour", COLOUR_NAMES, colour("white"), "The bar has this colour at once, and fades back while your ears ring. Off: nothing is shown."),
    choice("kerbs", "Kerbs and potholes", BUZZES, 2, "What the wheels hit goes through your fingers: the front ones in L2, then the rear ones in R2. Motorcycles too."),
    choice("flat_tyre", "Flat tyre", BUZZES, 2, "It flops once for each turn of its wheel, a front one in L2, a rear one in R2. Motorcycles too."),
    choice("motorcycle_wheelies", "Wheelies: wheels up and down", BUZZES, 2, "R2 is light while the front wheel is up, and L2 knocks as it comes down. R2 knocks as the rear wheel comes down."),
    choice("motorcycle_idle", "Choppers: engine idling", BUZZES, 2, "Two uneven beats in R2 while a chopper stands and runs, and your finger rests on it."),
    choice("scope_heartbeat", "Heartbeat in the scope", BUZZES, 2,
        "Your heart beats in L2 while you look through a scope: fast at first, then calmer and fainter until it is gone. A shot brings it back."),
    choice("automatic_special", "Automatic weapons: every round", BUZZES, 2,
        "R2 gives way with the first round and is knocked back by each, none like the one before; a machine gun hammers in R2 and L2 in turn. A click ends a burst. Strong: stiff until the gun fires."),
    choice("launcher_special", "Launchers: shove and rumble", BUZZES, 2,
        "The longest, heaviest pull; for a moment nothing, then a shove in R2 and L2 that rumbles away. A grenade launcher thumps, and the speargun is a band that snaps."),
    choice("magazine_end", "End of a magazine", BUZZES, 2,
        "Over the last rounds the pull gets lighter and automatic fire rattles; with the last one the slide stays back and R2 is loose. The first pull after a reload is heavier. All guns but revolvers."),
    choice("silencer", "Silencer: softer shots", SWITCH, 1, "With a silencer a shot throws R2 back only half as hard, and what you feel most is the slide."),
    choice("hit_ticks", "Hits: felt in L2", BUZZES, 2,
        "As you aim, L2 ticks when your shot hits somebody, harder the more it hurts, and beats twice as he falls; a shot to the head cracks. All guns but revolvers."),
    choice("weak_hands", "Flashbang: weak hands", BUZZES, 2, "For a second after one goes off near you L2 and R2 have no walls and tremble, fainter and fainter. Your own shots are felt as ever."),
    choice("haptics_recoil", "Recoil in the grips", SHARES, 20,
        "Each of your shots is a blow in both of your hands, heavier for a bigger gun, and the sound of your gun rings in them after it. With \"a kick per shot\" R2 kicks at the same moment. Off: the game's own shots."),
    choice("haptics_clubs", "Music in clubs", SHARES, 20,
        "Its bass in both hands: one round push for each beat, longer for a long deep note, stronger near the loudspeakers and on their side. Nothing between the beats, and nothing of a car's radio."),
    choice("haptics_seat", "Getting in and out: clothes and seat", SHARES, 0,
        "What you feel of your character on the way into a vehicle, over to the other seat and out again, and sitting down on a motorcycle. Off: only the doors."),
    choice("haptics_weather_while", "Rain and snow: felt while", &["standing", "walking if you look up", "slowly walking too", "walking too", "jogging too"], 1,
        "Always while you stand. Walking if you look up: as you walk, only while the camera looks above the horizon. Always between your steps, never on one. Never while you run or fight."),
    choice("haptics_weather_look", "Rain and snow: only looking up", &["off", "a little up", "high up"], 0, "Drops and flakes are felt only while the camera looks above the horizon, or well above it. In a vehicle this makes no difference."),
    choice("haptics_scraping", "Scraping along", SHARES, 20,
        "The side of your car along a wall, a rail or another car: a dry, rough grinding in that hand for as long as they touch. Rougher with speed, sharper on metal."),
    choice("haptics_binoculars", "Binoculars, camera and scopes", SHARES, 20,
        "Two soft touches as you lift them to your eyes, a fine tick for each step of the zoom, a firm stop where it ends. The zoom of your phone's camera and of a gun's scope, too."),
    choice("haptics_straight", "Straight to the controller", SWITCH, 1,
        "Bypasses the Windows mixer, so that all haptics are felt sooner. No other sound, voice chat included, can play on the controller meanwhile; with headphones connected to it, the mixer is used automatically."),
    choice("haptics_animals", "Petting and feeding animals", SHARES, 20,
        "A cat purrs in both hands while you pet it. As it eats from your hand: its licks, and a purr between them. A dog: each pat and rub in the hand that does it, and its tail against your leg."),
    choice("haptics_gym", "Gym", SHARES, 20,
        "An impact as a weight comes down or is put away: a bar and its plates, a machine's stack, a kettlebell. Nothing while it is lifted or held. A light step on the treadmill, a soft push for each pedal on the bike. Off: just as the game has it."),
    choice("haptics_detector", "Metal detector", SHARES, 20,
        "A soft, low pulse with each tone while you search: the closer the find, the faster. The older feels play the game's own pulse, at a lower level."),
    choice("detector_light", "Metal detector lamp", &["off", "as its lamp", "no fast flashes"], 2,
        "While you aim it the bar is off and shows its lamp: red, or green with each tone. No fast flashes: fewer than 3 a second. As its lamp: up to 7 a second near a find."),
    choice("haptics_things", "Things in your hands", SHARES, 20,
        "One short moment for each: a bag of chips, a bottle or a can as you open it and as it lands in a bin, each bite into an apple, pills, a vial, a tattoo needle, a fuel nozzle, a switch, a lock you break open, cash. Nothing else while you eat or drink."),
    choice("haptics_tyres", "Flat tyres and rims", SHARES, 20,
        "A flat tyre flops once for each turn of its wheel, on its side, fewer and softer the faster you go. Without a tyre, the bare rim clatters over the road. One bang as a tyre bursts."),
    choice("haptics_hits_taken", "Hits you take", SHARES, 20,
        "One impact for each bullet, blow or blade, stronger in the hand on the side it came from: soft on the body, hard and dry on armour. A stun gun: short stings that change between your hands."),
    choice("haptics_stairs", "Steps: stairs", SHARES, 20, "Each step up or down a staircase: up on the edge of the stair, down with your weight. Whatever is set for level ground."),
    choice("haptics_fishing", "Fishing", SHARES, 20,
        "The rod as it unfolds and folds, the cast, the splash, a light tap as a fish tries the bait, two firm tugs as it bites. Then a click for each step of the reel, the fish's pull on its side, and a splash if you throw it back. Off: just as the game has it."),
    choice("haptics_nitro", "Nitro", SHARES, 20,
        "A blast as it ignites, then the flame at the exhaust, as they sound, weaker towards the end."),
    choice("nitro", "Nitro: R2 push", BUZZES, 0, "R2 is pushed back once as it kicks in, and is heavier for as long as it lasts. Motorcycles too."),
    choice("indicator_light", "Hazard lights: light bar", SWITCH, 1, "The bar lights up amber in time with your hazard lights while you stand still."),
    choice("haptics_footing", "Slides and sharp turns", SHARES, 20,
        "The ground under your outer shoe as you turn sharply at a run, and stones, sand or snow giving way as you slide down a slope."),
    choice("pedal_rest", "Pedals: rest while held", SWITCH, 1, "The resistance fades while you hold a pedal still, and is back as you press again. The brake is light at first and firm at the end."),
    choice("bicycle_strokes", "Bicycle: strokes of the pedals", BUZZES, 2, "Your feet push back in R2, stroke by stroke: harder as you set off, uphill and at a sprint. R2 is free while you coast, and the chain catches with a click."),
    choice("kayak_strokes", "Kayak: strokes of the paddle", BUZZES, 2,
        "The trigger you hold gets firm each time a blade is pulled through the water, and lets go as it comes out. The first strokes are the heaviest."),
    choice("inflatable_rubber", "Inflatables: air in R2", BUZZES, 2,
        "R2 is soft at first and firmer at the end, like air in rubber. It fills a little with each stroke of your hands, gives way as a wave drops you, and bounces once as you run into something. Not together with the buzz."),
    choice("haptics_bicycle", "Bicycle: bell and freewheel", SHARES, 20,
        "The bell under your left thumb, one ring for each press of L3. And while you roll without pedalling, the clicks of the hub, fewer and fewer as you slow down."),
    choice("haptics_shots_each", "Each kind of gun on its own", SWITCH, 0,
        "Each kind has its own strength below, times that of all gunshots. It applies to the recoil in the grips as well."),
    choice("haptics_shots_pistols", "Pistols", SHARES, 20, GUN_HELP),
    choice("haptics_shots_revolvers", "Revolvers", SHARES, 20, GUN_HELP),
    choice("haptics_shots_smgs", "Submachine guns", SHARES, 20, GUN_HELP),
    choice("haptics_shots_rifles", "Rifles", SHARES, 20, GUN_HELP),
    choice("haptics_shots_machine_guns", "Machine guns", SHARES, 20, GUN_HELP),
    choice("haptics_shots_shotguns", "Shotguns", SHARES, 20, GUN_HELP),
    choice("haptics_shots_snipers", "Sniper rifles", SHARES, 20, GUN_HELP),
    choice("haptics_shots_launchers", "Launchers", SHARES, 20, GUN_HELP),
    choice("haptics_punch", "Recoil: punch", SHARES, 20,
        "How much of your gun rings on after the blow: its metal and its echo. More than 100% makes the blow itself longer and heavier too. Off: only the blow."),
    choice("rev_gears", "Engine in R2", &["off", "1st gear and reverse", "only 1st gear", "2nd gear too", "every gear"], 0,
        "Close to the redline the engine beats against your finger, in these gears. At the redline the pedal gives way, and short bursts hammer back. In reverse on L2, on motorcycles too."),
    choice("haptics_handbrake", "Handbrake", SHARES, 20,
        "The clicks of the lever and its stop as you pull the handbrake of a car or a truck, and a knock as you let it go."),
    choice("haptics_drift_angle", "Drift: from which angle", &["3 degrees", "5 degrees", "8 degrees", "10 degrees", "12 degrees", "15 degrees", "20 degrees", "25 degrees", "30 degrees"], 5,
        "How far sideways a car or a motorcycle has to slide before you feel it. With 3 or 5 degrees you also feel fast curves in which the tyres still hold."),
    choice("haptics_focus", "Heartbeat in Focus", &["off", "through a scope", "with every gun", "whenever it is on"], 3,
        "A slow, soft heartbeat in both hands while Focus slows down the time (L3 + R3). It pauses for every shot and reload."),
    choice("haptics_handbrake_when", "Handbrake: when", &["always", "only at a standstill"], 1,
        "Only at a standstill: a handbrake turn while you drive stays silent, only the tyres are felt."),
    choice("light_molotov", "Molotov: light bar", SWITCH, 1,
        "A small flame glows on the bar from the moment your character lights the rag until the bottle is thrown. It needs the haptic feedback, which hears the lighter."),
    choice("light_molotov_colour", "Molotov: colour", COLOUR_NAMES, colour("orange"), "The colour of the flame, at about a third of the bar's brightness."),
    choice("light_priority_14", "14th place", LIGHTS, 13, ORDER_HELP),
    choice("haptics_explosions_from", "Explosions: distance", &["only close by", "any distance"], 0,
        "Only close by: you feel an explosion up to about 17 metres away, which is where it can hurt you, and weaker towards that distance."),
    choice("light_brake", "Braking: light bar", &["off", "dims", "dims + ABS flashes"], 2,
        "The engine speed's colour gets darker the harder you brake. With ABS it goes dark at once and flashes. No shift light while you brake."),
    choice("handbrake_colour", "Handbrake: colour", COLOUR_NAMES, colour("yellow"),
        "While you stand with the handbrake pulled, in place of the colour for low revs. Once the engine speeds up, its colours take over. Off: nothing is shown."),
    choice("fuel_lights", "Fuel: small lights", &["off", "always", "getting in and low"], 0,
        "The five small lights under the touchpad are the fuel gauge, a fifth of the tank each. Under 10% the last one blinks. Getting in and low: for a moment as you get in, and under 20%."),
    choice("refuel_lights", "Refuelling: small lights", SWITCH, 0, "The five small lights fill up one by one for as long as the fuel flows."),
    choice("gauge_check", "Engine start: gauge check", SWITCH, 1,
        "As the engine starts, the bar runs through its colours to the redline and back. The five small lights join in if they show the fuel."),
    choice("gear_light", "Gear change: light bar", SWITCH, 1, "The bar goes dark for an instant with each gear change on the gas."),
    choice("brake_fade", "Hot brakes: L2 gets softer", BUZZES, 2,
        "Hard stops from speed heat the brakes. After a few of them L2 goes further before it pushes back, and is lighter. They cool down again while you do not brake."),
    choice("underwater_depth", "Underwater: darker with depth", &["off", "darkest at 20 m", "darkest at 40 m", "darkest at 60 m"], 2,
        "The bar turns blue as you dive, and then darker the deeper you are."),
    choice("focus_colour", "Focus: colour", COLOUR_NAMES, colour("purple"), "Shown while Focus is on (L3 + R3): the less of it is left, the darker. Off: nothing is shown."),
    choice("light_priority_15", "15th place", LIGHTS, 14, ORDER_HELP),
    choice("known_car_light", "Car the police know: warning", SWITCH, 1, "The police's two colours, three times in quick turn, as you get into a car that the police would recognize."),
    choice("police_search_edge", "Search: brightness at the edge", &["off", "0%", "5%", "10%", "15%", "20%", "25%", "30%", "35%", "40%", "45%", "50%"], 5,
        "While the police search for you, the bar blinks slower and darker the further you are from the middle of the area. Off: the same everywhere."),
    choice("haptics_heartbeats", "Heartbeat: health, adrenaline, death", SHARES, 20, "While you aim with low health, your heart beats in your left hand, faster and faster, and your right hand trembles now and then. One strong beat as adrenaline, cocaine or a joint begins to work. And the last beats as you die, each weaker."),
    choice("adrenaline_triggers", "Adrenaline: lighter triggers", SWITCH, 1, "While an adrenaline shot, cocaine or a joint works, the guns' triggers are as light as with the resistance strength \"weak\"."),
    choice("stun_colour", "Electric shock: colour", COLOUR_NAMES, colour("ice blue"), "The bar crackles in this colour while a stun gun has you. Off: nothing is shown."),
    choice("menu_slow_motion", "Slow motion while the menu is open", &["off", "75% speed", "50% speed", "25% speed", "10% speed"], 4, "How fast the game goes on behind this menu. Triangle (Y, or the key S) switches it on and off on every page."),
    choice("haptics_abs", "ABS", SHARES, 20, "The brakes' own pulse while the ABS works, in one hand after the other."),
    choice("haptics_cough", "Damaged engine: jerks", SHARES, 20, "Each cough of a damaged engine jerks the car, in time with R2. It needs \"Damaged engine: R2 coughs\"."),
    choice("haptics_engine_until", "Engine: felt up to", &["2 km/h", "4 km/h", "6 km/h", "8 km/h", "10 km/h", "15 km/h", "20 km/h", "30 km/h", "50 km/h"], 1,
        "You feel the engine of a car, a truck or a motorcycle as you rev it while you hold the handbrake or the brake. Faster than this, that is gone. Its start and the bangs of its exhaust stay."),
    choice("haptics_boat_landing", "Boats: jumps, sharp turns", SHARES, 20, "One slam as the hull drops back onto the water. In a turn with the handbrake the water rushes up as the stern breaks away, and along the hull while it slides."),
    choice("air_light", "Air runs out", SWITCH, 1, "Under water the bar dims in your last 15 seconds of air and flashes light blue, faster and faster. Red: there is none left."),
    choice("haptics_boat_swell", "Boats: single waves", SHARES, 20, "Now and then the water of a wave rushes along the hull. The bigger the wave, the stronger, and the sooner the next. Calm water: nothing."),
    choice("flashed_at", "Others flash their headlights", FLASHED, 0, "Drivers in front of you flash at you: the bar flashes warm white with their headlights. The nearer they are, the brighter. On foot: those who face you."),
    // The rows of the page of the own colours. The ini has the colours themselves instead ([`OWN_KEYS`]).
    choice("own_colour", "Own colour", &["1", "2", "3", "4"], 0, "The one that the rows below change."),
    choice("own_hue", "Hue", HUES, 2, "0 is red, 120 is green, 240 is blue."),
    choice("own_saturation", "Saturation", LEVELS, 13, "100% is the pure colour, 0% is white."),
    choice("own_brightness", "Brightness", LEVELS.split_at(FAINTEST).1, 18, "How bright it is. For a dark bar there is \"off\"."),
    choice("light_bar_shows", "Effects shown", &["all", "minimal", "action", "driver"], 0,
        "Minimal: police, stars and health. Action: also your hits, Focus, adrenaline, flashbangs and molotovs. Driver: also everything about driving. The presets set this too."),
    choice("overall_strength", "Overall strength", &["gentle", "normal", "strong"], 1,
        "How strong all of it is at once. Gentle: softer haptics, light triggers and a dimmer light bar, for the night and long sessions. Strong: firmer than set in the other sections."),
    choice("sinking_light", "Sinking car", SWITCH, 1, "Your car goes under and its engine drowns: the bar turns to the colour of the water, flickers twice and is dark until you are out."),
    choice("haptics_habit", "Repeats get weaker", SWITCH, 1, "Small knocks in a row, such as raised reflectors, joints and rails: three as they are, then each one a little weaker, but never gone. After a few seconds without them they are back. So are skids, and the waves and jumps of a boat. Potholes, kerbs and speed bumps never get weaker."),
    choice("loading_light", "Loading: running light", SWITCH, 1, "While the game loads, one light runs over the five small ones."),
    choice("own_colour_touchpad", "Mix with the touchpad", SWITCH, 1, "Slide a finger over the touchpad here: across for the hue, up and down for the saturation."),
    choice("map_finger", "Map: move it with a finger", &["off", "slow", "medium", "fast"], 0,
        "On the large map a finger on the touchpad moves the cursor like a mouse, and you feel each tick of the map. Your launcher has to read the DualSense by itself."),
    choice("map_pinch", "Map: zoom with two fingers", SWITCH, 1, "Two fingers apart: closer. Together: further away. You feel each tick here too."),
    choice("map_glide", "Map: glide on", SWITCH, 1, "After a quick flick the map goes on for a moment and slows down. A touch stops it."),
    choice("swipe_felt", "Feel each swipe", SWITCH, 1, "As soon as a swipe counts, it runs from hand to hand in its direction and ends in a click. Too short: you feel nothing."),
    choice("phone_finger", "Phone: use it with a finger", &["off", "on", "on, reversed"], 0,
        "In your phone the selection follows your finger. Press the touchpad to choose, at its left edge to go back. Your launcher has to read the DualSense by itself."),
    choice("menu_font", "Font", &["round", "poster", "art deco"], 0, "The letters of this menu, in the languages with Latin letters. It needs ViceHook 0.15 or newer."),
    choice("haptics_engine_close", "Engine: camera at the exhaust", SHARES, 20, "The engine as it idles, while you stand and the camera is right behind the exhaust pipe, low above the ground. The closer it is, the stronger."),
    choice("haptics_revs_roar", "High revs: engine's roar", SHARES, 0, "A roar in both hands that grows until the gear changes, and one at the limiter. Nothing in the highest gear, nor without gears. On its own, or together with \"Engine in R2\"."),
    choice("haptics_balance", "Balance", &["off", "normal", "strong"], 1, "When a lot happens within a few seconds, the small things step back: steps, clicks, the road, the weather. Blows, shots and crashes keep their full strength."),
    choice("aim_barrel", "Aiming: the barrel climbs", BUZZES, 0, "While you aim, L2 holds the barrel. In a burst it pushes back harder with each round, and settles as you stop. A gun that fires single shots gives one short push for each. Not together with Focus on L2."),
    choice("aim_jerk", "Aiming: a hit jerks L2", BUZZES, 2, "When a bullet or a blow hits you while you aim, the barrel is knocked aside: one short hard push in L2. Not together with Focus on L2."),
    choice("aim_focus", "Aiming: Focus on L2", SWITCH, 0, "L2 gets a second stage: up to its wall you aim, push through it for Focus, ease it and Focus ends while the gun stays up. The less Focus is left, the harder L2 pushes back. It presses L3 + R3 for you. While this is on, \"A hit jerks L2\" and \"The barrel climbs\" do nothing."),
    choice("aim_focus_at", "Focus on L2: wall at", &["30%", "40%", "50%", "60%", "70%"], 2, "How far you pull L2 until you meet the wall. Before it you aim, behind it is Focus."),
    choice("aim_focus_wall", "Focus on L2: wall", &["light", "medium", "firm", "extra firm"], 3, "How hard you have to push to get through, and how hard L2 pushes back as Focus runs out."),
    choice("haptics_recoil_style", "Recoil: style", &["A: dry", "B: deep", "C: deepest"], 1, "A: dry and hard, quick knocks and the ring of metal. B: deeper, one round thump with more bass that goes into your palms. C: the deepest and strongest, the same thump, longer and heavier. You feel a shot as you choose."),
    choice("haptics_drift_length", "Drift: length", &["short", "long"], 0, "Short: only the moment your tyres let go. Long: after it you feel them scrape for as long as the car slides sideways, the harder the wider the angle."),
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

/// The choices of one effect from light to strong, by their names. The longer ones come first.
const SCALES: [&[&str]; 10] = [
    &["light", "medium", "firm", "extra firm"], &["light", "normal", "strong"], &["weak", "medium", "strong"], &["light", "medium", "strong"], &["light", "medium", "firm"],
    &["light weight baby", "medium", "yeah buddy"], &["light", "medium"], &["light", "strong"], &["firmer", "much firmer"],
    &["buzz", "strong buzz"],
];
/// The choices of each option that are such a scale; some options have two of them.
static GRADED: LazyLock<Vec<Vec<Vec<u8>>>> = LazyLock::new(|| {
    CHOICES.iter().map(|c| {
        let mut all: Vec<Vec<u8>> = Vec::new();
        for scale in SCALES {
            let at: Option<Vec<u8>> = scale.iter().map(|name| c.choices.iter().position(|c| c == name).map(|v| v as u8)).collect();
            if let Some(at) = at.filter(|at| !all.iter().flatten().any(|v| at.contains(v))) {
                all.push(at);
            }
        }
        all
    }).collect()
});

/// The choice of an option of the triggers that is in force with the overall strength ([`OVERALL`]): with "gentle" the lightest
/// one of its scale, with "strong" the next stronger one. A choice that is on no scale stays as it is, and so does "off".
pub(crate) fn felt(i: usize) -> u8 {
    let (v, overall) = (value(i), value(OVERALL));
    // The notch of the speed limiter is not part of the overall strength: the lightest one is hardly perceptible.
    if overall == NORMAL_OVERALL || i == LIMITER {
        return v;
    }
    if i == WEAPON_STRENGTH && v == VERY_HARD {
        return if overall < NORMAL_OVERALL { 0 } else { v };
    }
    let on = GRADED[i].iter().find_map(|scale| Some((scale, scale.iter().position(|&at| at == v)?)));
    on.map_or(v, |(scale, at)| if overall < NORMAL_OVERALL { scale[0] } else { scale[(at + 1).min(scale.len() - 1)] })
}
/// The choice "normal" of [`OVERALL`].
const NORMAL_OVERALL: u8 = 1;

/// Position of the value of option `i` on a scale, for its bars in the menu: how many of how many are lit. None: its values, or
/// this one, are on none. Percentages up to 100% have ten bars. Where they go further, there is a bar for each quarter, or for
/// each choice if there are only a few. Levels and other numbers have one for each choice.
pub(crate) fn scale(i: usize) -> Option<(usize, usize)> {
    const STEPS: [&[&str]; 5] = [GUN_STRENGTHS, &["gentle", "normal", "strong"], &["rarely", "sometimes", "often"], &["short", "medium", "long"], &["under 20%", "under 30%", "under 40%"]];
    let (names, v) = (CHOICES[i].choices, value(i));
    let name = names[usize::from(v)];
    let percent = |name: &str| name.strip_suffix('%').and_then(|n| n.parse::<usize>().ok());
    let all: Vec<usize> = names.iter().filter_map(|name| percent(name)).collect();
    if all.len() > 2 {
        let is = if name == "off" { 0 } else { percent(name)? };
        let lit = |each: usize| if is > 0 { (is / each).max(1) } else { 0 };
        return Some(match all.iter().max().copied().unwrap_or(0) {
            ..=100 => (lit(10), 10),
            _ if all.len() <= 12 => (all.iter().filter(|&&n| n <= is).count(), all.len()),
            most => (lit(25), most / 25),
        });
    }
    // Numbers with a unit.
    if names.len() > 2 && names.iter().all(|name| name.split_once(' ').is_some_and(|(n, _)| n.parse::<usize>().is_ok())) {
        return Some((usize::from(v) + 1, names.len()));
    }
    let steps = STEPS.iter().filter_map(|steps| steps.iter().map(|step| names.iter().position(|name| name == step).map(|at| at as u8)).collect::<Option<Vec<u8>>>());
    let mut scales = steps.chain(GRADED[i].iter().cloned());
    if name == "off" {
        return scales.next().map(|scale| (0, scale.len()));
    }
    scales.find_map(|scale| Some((scale.iter().position(|&at| at == v)? + 1, scale.len())))
}

/// Whether the light bar shows the effect that option `i` belongs to ([`LIGHT_SHOWS`]). The options that apply to the whole bar
/// belong to every choice.
fn among(i: usize) -> bool {
    let matters = matches!(i, POLICE_LIGHT | POLICE_FIRST | POLICE_SECOND | SEARCH_EDGE | KNOWN_CAR | STARS | WEAK_LIGHT | WEAK_COLOUR | HEALED | DEATH | AIR_LIGHT);
    let fights = || matches!(i, DOWNED | KILLED | FOCUS_COLOUR | ADRENALINE | JOINT | COCAINE | FLASHBANG_LIGHT | STUN_COLOUR | MOLOTOV_LIGHT | MOLOTOV_COLOUR);
    let driving = || {
        matches!(
            i,
            PEDAL_LIGHT | LIGHT_GAS | LIGHT_BRAKE | RPM_LIGHT | LIGHT_SHIFT..=LIGHT_HIGH | LOW_LEVEL | GAUGES | GEAR_LIGHT | BRAKE_DIMS
                | HANDBRAKE_LIGHT | SIGNAL_LIGHT | FLASHED_AT | SINK_LIGHT | FUEL_LIGHTS | FUEL_FILLS | BOAT_LIGHT | PLANE_LIGHT | HELI_LIGHT | THROTTLE_R2 | THROTTLE_L2 | BEACON | SIREN
        )
    };
    let whole = || matches!(i, LIGHT_BAR | LIGHT_BASE | LIGHT_LEVEL | LIGHT_SHOWS | PLACE_1..=PLACE_4 | PLACE_5 | PLACE_6 | PLACE_7..=PLACE_13 | PLACE_14 | PLACE_15 | OWN_COLOUR..=OWN_BRIGHTNESS | OWN_TOUCH);
    match value(LIGHT_SHOWS) {
        0 => true,
        1 => matters || whole(),
        2 => matters || fights() || whole(),
        _ => matters || driving() || whole(),
    }
}

/// Pairs of options that exclude each other: turning one on turns the other off.
const PAIRS: [(usize, usize); 2] = [
    // The light bar with the gas or brake pedal fully pressed, and the light bar by engine speed (0.2.5).
    (PEDAL_LIGHT, RPM_LIGHT),
    // Only one of the two can be on.
    (UP_DOWN, EACH_PROFILE),
];

/// Whether option `i` is on, for [`PAIRS`].
pub(crate) fn is_on(i: usize) -> bool {
    value(i) != 0
}

/// Options turned off by a choice, with their previous values.
pub(crate) type Off = Vec<(usize, u8)>;

/// Turns off what excludes option `i` (see [`PAIRS`]). Returns those that were on.
fn others_off(i: usize) -> Off {
    if !is_on(i) {
        return Off::new();
    }
    let others = PAIRS.iter().filter_map(|&(a, b)| if i == a { Some(b) } else if i == b { Some(a) } else { None });
    others.filter(|&j| is_on(j)).map(|j| (j, VALUES[j].swap(0, Relaxed))).collect()
}

/// Restores the options turned off by a choice, if they are still off.
pub(crate) fn give_back(off: &Off) {
    off.iter().filter(|o| !is_on(o.0)).for_each(|&(i, v)| VALUES[i].store(v, Relaxed));
}

/// [`TRIGGERS`] and the similar options: this mod's effects.
const ENHANCED: u8 = 2;

/// The switch of the vehicle type that this option belongs to; two where motorcycles use the cars' option.
pub(crate) fn whose(i: usize) -> Option<&'static [usize]> {
    Some(match i {
        LIMITER | LIMITER_AT | LIMIT | COUGH | BURNOUT | EDGE | KERBS | FLAT_TYRE | NITRO | PEDAL_REST | REV_GEARS => &[CARS, BIKES],
        CAR_STRENGTH | GAS | REVERSE | BRAKE | BRAKE_FROM | ABS | HEAVY_BRAKE | START_CAR | GEAR_SHIFT | GEAR_BRAKE | REV_LIMIT | LANDING | HANDBRAKE
        | AIR_BRAKES => &[CARS],
        BRAKE_FADE => &[CARS, BIKES],
        BIKE_STRENGTH | GRIP | BIKE_BRAKE | BIKE_BRAKE_FROM | BIKE_ABS | START_BIKE | BIKE_GEAR_SHIFT | BIKE_GEAR_BRAKE | BIKE_REV_LIMIT | PEDALS
        | BIKE_LIFTS | BIKE_IDLE | BICYCLE_STROKES => &[BIKES],
        BOAT_GAS | BOAT_ENGINE | KAYAK | INFLATABLE | KAYAK_STROKES | RUBBER => &[BOATS],
        // Jet skis use the motorcycles' options.
        BOAT_WAVES | BOAT_HUMP | BOAT_GEAR | BOAT_AGROUND => &[BOATS, BIKES],
        AIR_START | LEVERS | PLANE_ENGINE | HELI_UP | HELI_DOWN | HELI_ROTOR | HELI_SKIDS | HELI_SHUDDER | HELI_LOST | PLANE_STALL | PLANE_WHEELS | PLANE_LOAD | PLANE_SPOOL => &[AIRCRAFT],
        _ => return None,
    })
}

/// The other option that must be on for option `i` to have an effect now; None: it already has one. The
/// menu does not allow an option without effect to be changed (the place of the notch while there is none). Below a switch that is
/// off ([`folded`]), it is that switch.
pub(crate) fn needs(i: usize) -> Option<usize> {
    let o = options();
    let (works, other) = match i {
        _ if whose(i).is_some_and(|of| of.iter().all(|&of| value(of) != ENHANCED)) => (false, whose(i)?[0]),
        // The place of all notches. L2 has one only where R2 of a car has one.
        LIMITER_AT => (o.notch > 0 || o.bike_notch > 0, LIMITER),
        BRAKE_FROM => (o.brake > 0, BRAKE),
        // With the brake by car, these vehicles have one of their own.
        HEAVY_BRAKE => (o.brake > 0 && value(BRAKE) != OWN_BRAKE, BRAKE),
        REV_LIMIT | BIKE_REV_LIMIT => (value(REV_GEARS) > 0, REV_GEARS),
        BIKE_BRAKE_FROM => (o.bike_brake > 0, BIKE_BRAKE),
        GYM | KETTLEBELL => (o.gym_strength != Intensity::Off, GYM_STRENGTH),
        GYM_LEGS => (o.gym_hit > 0, GYM_HIT),
        // The bar shows the own colour that is being changed, also where it has the launcher's colour otherwise.
        OWN_COLOUR..=OWN_BRIGHTNESS | OWN_TOUCH => (value(LIGHT_BAR) != 2, LIGHT_BAR),
        _ if on_the_bar(i) && !lights() => (false, LIGHT_BAR),
        _ if on_the_bar(i) && !among(i) => (false, LIGHT_SHOWS),
        LIGHT_GAS | LIGHT_BRAKE => (value(PEDAL_LIGHT) != 0, PEDAL_LIGHT),
        LIGHT_SHIFT => (matches!(value(RPM_LIGHT), 1 | 3), RPM_LIGHT),
        // The boats' and the aircraft's engine speed and speed have the same three colours.
        LIGHT_LOW..=LIGHT_HIGH | LOW_LEVEL => (value(RPM_LIGHT) >= 2 || crafts(&["engine speed", "speed"]), RPM_LIGHT),
        THROTTLE_R2 | THROTTLE_L2 => (crafts(&["throttle"]), BOAT_LIGHT),
        BEACON => (crafts(&["beacon"]), PLANE_LIGHT),
        WEAK_COLOUR => (value(WEAK_LIGHT) != 0, WEAK_LIGHT),
        BRAKE_DIMS | GEAR_LIGHT => (value(RPM_LIGHT) >= 2, RPM_LIGHT),
        // The small lights take part if they show the fuel.
        GAUGES => (value(RPM_LIGHT) >= 2 || value(FUEL_LIGHTS) != 0, RPM_LIGHT),
        SEARCH_EDGE => (value(POLICE_LIGHT) != 0, POLICE_LIGHT),
        POLICE_FIRST | POLICE_SECOND => (value(POLICE_LIGHT) != 0 || value(SIREN) != 0 && among(SIREN), POLICE_LIGHT),
        TORCH_COLOUR => (value(TORCH_LIGHT) != 0, TORCH_LIGHT),
        // Derived from the title's sounds, which are read only with the haptics on.
        MOLOTOV_LIGHT | MOLOTOV_COLOUR if !haptics() => (false, HAPTICS),
        MOLOTOV_COLOUR => (value(MOLOTOV_LIGHT) != 0, MOLOTOV_LIGHT),
        WATER_COLOUR | WATER_DEPTH => (value(WATER_LIGHT) != 0, WATER_LIGHT),
        SWIPE_FAR => (swipes(), SWIPE_UP),
        // The map is recognized by its sounds, in the haptics.
        MAP_FINGER => (haptics() && crate::haptics::is_new(), if haptics() { HAPTICS_FEEL } else { HAPTICS }),
        MAP_PINCH | MAP_GLIDE => (value(MAP_FINGER) != 0 && haptics() && crate::haptics::is_new(), MAP_FINGER),
        SWIPE_FELT if swipes() => (haptics() && crate::haptics::is_new(), if haptics() { HAPTICS_FEEL } else { HAPTICS }),
        SWIPE_FELT => (false, SWIPE_UP),
        STAYS => (has_colour(JASON) || has_colour(LUCIA), JASON),
        // The storm effect darkens the default colour or the one that replaces it.
        STORM_DARK => (has_colour(LIGHT_BASE) || value(STAYS) != 0 && (has_colour(JASON) || has_colour(LUCIA)), LIGHT_BASE),
        // An effect of the triggers, numbered among the options of the haptics.
        NITRO => return None,
        HAPTICS_STRENGTH..=HAPTICS_FEEL | HAPTICS_RAIN..=HAPTICS_PRIORITY | HAPTICS_STRAIGHT => (haptics(), HAPTICS),
        FELT_1..=FELT_9 if haptics() => (value(HAPTICS_PRIORITY) != 0, HAPTICS_PRIORITY),
        FELT_1..=FELT_9 => (false, HAPTICS),
        // In an open car, snow is felt as well.
        HAPTICS_CLOSED if haptics() => (value(HAPTICS_RAIN) != 0, HAPTICS_RAIN),
        HAPTICS_OPEN if haptics() => (value(HAPTICS_RAIN) != 0 || value(HAPTICS_SNOW) != 0, HAPTICS_RAIN),
        HAPTICS_CLOSED..=HAPTICS_HANDS => (haptics(), HAPTICS),
        HANDBRAKE_WHEN if haptics() && crate::haptics::is_new() => (value(HAPTICS_HANDBRAKE) != 0, HAPTICS_HANDBRAKE),
        EXPLOSIONS_FROM if haptics() && crate::haptics::is_new() => (value(HAPTICS_EXPLOSIONS) != 0, HAPTICS_EXPLOSIONS),
        HANDBRAKE_WHEN | EXPLOSIONS_FROM => (false, if haptics() { HAPTICS_FEEL } else { HAPTICS }),
        HAPTICS_DRIFT | HAPTICS_LONG if haptics() && crate::haptics::is_new() => (value(HAPTICS_SLIDES) != 0, HAPTICS_SLIDES),
        HAPTICS_ENGINE_UNTIL | HAPTICS_ENGINE_CLOSE | HAPTICS_ROAR if haptics() && crate::haptics::is_new() => (value(HAPTICS_ENGINES) != 0, HAPTICS_ENGINES),
        HAPTICS_HABIT if haptics() && crate::haptics::is_new() => (value(HAPTICS_ROAD) != 0, HAPTICS_ROAD),
        HAPTICS_BALANCE if haptics() && crate::haptics::is_new() => (true, HAPTICS),
        HAPTICS_HULL | HAPTICS_SWELL if haptics() && crate::haptics::is_new() => (true, HAPTICS),
        HAPTICS_DRIFT | HAPTICS_LONG | HAPTICS_ENGINE_UNTIL | HAPTICS_ENGINE_CLOSE | HAPTICS_ROAR | HAPTICS_HULL | HAPTICS_SWELL | HAPTICS_HABIT | HAPTICS_BALANCE => (false, if haptics() { HAPTICS_FEEL } else { HAPTICS }),
        // The strength of the doors applies to this effect too.
        HAPTICS_SEAT if haptics() => (value(HAPTICS_DOORS) != 0, HAPTICS_DOORS),
        HAPTICS_SEAT => (false, HAPTICS),
        HAPTICS_WHILE | HAPTICS_SKY if haptics() && crate::haptics::is_new() => (value(HAPTICS_RAIN) != 0 || value(HAPTICS_SNOW) != 0, HAPTICS_RAIN),
        HAPTICS_WHILE | HAPTICS_SKY => (false, if haptics() { HAPTICS_FEEL } else { HAPTICS }),
        HAPTICS_CLUBS => (haptics(), HAPTICS),
        HAPTICS_RECOIL | HAPTICS_STYLE | HAPTICS_PUNCH if haptics() && crate::haptics::is_new() => (value(HAPTICS_SHOTS) != 0, HAPTICS_SHOTS),
        // It follows the pulse on R2.
        HAPTICS_COUGH if haptics() && crate::haptics::is_new() => (value(COUGH) != 0, COUGH),
        HAPTICS_HEART | HAPTICS_ABS | HAPTICS_COUGH if !haptics() => (false, HAPTICS),
        HAPTICS_HEART | HAPTICS_ABS | HAPTICS_COUGH => (crate::haptics::is_new(), HAPTICS_FEEL),
        HAPTICS_TORCH..=HAPTICS_LIGHTER | HAPTICS_FLASHBANG | HAPTICS_RECOIL..=HAPTICS_CLUBS | HAPTICS_SCRAPING..=HAPTICS_GYM | HAPTICS_THINGS..=HAPTICS_NITRO | HAPTICS_FOOTING | HAPTICS_BICYCLE | HAPTICS_PUNCH | HAPTICS_STYLE | HAPTICS_HANDBRAKE | HAPTICS_FOCUS | HAPTICS_FUEL if haptics() => (crate::haptics::is_new(), HAPTICS_FEEL),
        HAPTICS_TORCH..=HAPTICS_LIGHTER | HAPTICS_FLASHBANG | HAPTICS_RECOIL..=HAPTICS_CLUBS | HAPTICS_SCRAPING..=HAPTICS_GYM | HAPTICS_THINGS..=HAPTICS_NITRO | HAPTICS_FOOTING | HAPTICS_BICYCLE | HAPTICS_PUNCH | HAPTICS_STYLE | HAPTICS_HANDBRAKE | HAPTICS_FOCUS | HAPTICS_FUEL => (false, HAPTICS),
        HAPTICS_DETECTOR => (haptics(), HAPTICS),
        // The strength of the gunshots applies to the title's own and to the recoil.
        HAPTICS_SHOTS_EACH..=HAPTICS_SHOTS_LAUNCHERS if haptics() => (value(HAPTICS_SHOTS) != 0, HAPTICS_SHOTS),
        HAPTICS_SHOTS_EACH..=HAPTICS_SHOTS_LAUNCHERS => (false, HAPTICS),
        // Derived from the title's haptic sounds, which are read only with the haptics on.
        RELOAD if !haptics() => (false, HAPTICS),
        WEAPON_STRENGTH | PULL | FIRE | EMPTY | AIM | GRENADE | STICKY | RELOAD | BARREL | AIM_JERK | AIM_FOCUS..=AIM_FOCUS_WALL | PISTOL_STORY..=SNIPER_STORY | SCOPE_HEART..=WEAK_HANDS | ADRENALINE_TRIGGERS => (o.guns, GUNS),
        _ => (true, i),
    };
    if works && folded(i) { under(i) } else { (!works).then_some(other) }
}

/// The option that keeps option `i` from having an effect now, although `i` is on: the two exclude each other.
pub(crate) fn rests(i: usize) -> Option<usize> {
    matches!(i, BARREL | AIM_JERK if value(i) != 0 && aim_focus()).then_some(AIM_FOCUS)
}

/// The option that option `i` depends on, if its row is below that one in the menu: it is there only while `i` has an effect (menu.rs), and the selected
/// value of `i` is kept.
pub(crate) fn under(i: usize) -> Option<usize> {
    Some(match i {
        AIM_FOCUS_AT | AIM_FOCUS_WALL => AIM_FOCUS,
        LIMITER_AT => LIMITER,
        BRAKE_FROM | HEAVY_BRAKE => BRAKE,
        BIKE_BRAKE_FROM => BIKE_BRAKE,
        REV_LIMIT | BIKE_REV_LIMIT => REV_GEARS,
        GYM | KETTLEBELL => GYM_STRENGTH,
        HAPTICS_RECOIL => HAPTICS_SHOTS,
        HAPTICS_STYLE | HAPTICS_PUNCH => HAPTICS_RECOIL,
        HAPTICS_SHOTS_PISTOLS..=HAPTICS_SHOTS_LAUNCHERS => HAPTICS_SHOTS_EACH,
        HANDBRAKE_WHEN => HAPTICS_HANDBRAKE,
        HAPTICS_LONG => HAPTICS_SLIDES,
        HAPTICS_COUGH => COUGH,
        LIGHT_GAS | LIGHT_BRAKE => PEDAL_LIGHT,
        LIGHT_SHIFT | LIGHT_LOW | LIGHT_MIDDLE | LIGHT_HIGH => RPM_LIGHT,
        THROTTLE_R2 | THROTTLE_L2 | BEACON => HELI_LIGHT,
        POLICE_FIRST | POLICE_SECOND | SEARCH_EDGE => POLICE_LIGHT,
        WEAK_COLOUR => WEAK_LIGHT,
        TORCH_COLOUR => TORCH_LIGHT,
        MOLOTOV_COLOUR => MOLOTOV_LIGHT,
        WATER_COLOUR => WATER_LIGHT,
        STAYS => LUCIA,
        PROFILE_UP | PROFILE_DOWN => UP_DOWN,
        PROFESSIONAL..=IRREDEEMABLE => EACH_PROFILE,
        _ => return None,
    })
}

/// Whether option `i` has no effect because the switch above it ([`under`]) is off, without a reason of its own in [`needs`].
pub(crate) fn folded(i: usize) -> bool {
    matches!(
        i,
        AIM_FOCUS_AT | AIM_FOCUS_WALL | HAPTICS_STYLE | HAPTICS_PUNCH | HAPTICS_SHOTS_PISTOLS..=HAPTICS_SHOTS_LAUNCHERS | PROFILE_UP | PROFILE_DOWN
            | PROFESSIONAL..=IRREDEEMABLE
    ) && under(i).is_some_and(|switch| value(switch) == 0)
}

/// Whether the value of option `i` is the user's own: neither its default nor set by the selected entry of a row that
/// sets a group of options.
pub(crate) fn own(i: usize) -> bool {
    changed(i) && !crate::presets::sets(i)
}

/// The value that the option required by `i` ([`needs`]) has to have, if being on is not sufficient. The row for it, or
/// one of several such rows, is above `i` on the same page, or the first one of the parent page.
pub(crate) fn needs_as(i: usize) -> Option<&'static str> {
    if matches!(needs(i), Some(LIGHT_BAR | LIGHT_SHOWS)) {
        return None;
    }
    Some(match i {
        LIGHT_SHIFT => "shift light",
        LIGHT_LOW..=LIGHT_HIGH | LOW_LEVEL => "colours",
        BRAKE_DIMS | GAUGES | GEAR_LIGHT => "colours",
        THROTTLE_R2 | THROTTLE_L2 => "throttle",
        BEACON => "beacon",
        _ if needs(i) == Some(GUNS) => "enhanced",
        _ if matches!(needs(i), Some(CARS..=AIRCRAFT)) => "enhanced",
        _ if needs(i) == Some(HAPTICS_FEEL) => "clear",
        _ => return None,
    })
}

/// All options of the light bar's pages except its switch, which is the first one there.
pub(crate) fn on_the_bar(i: usize) -> bool {
    matches!(i, PEDAL_LIGHT | RPM_LIGHT..=LIGHT_BASE | STARS | BOAT_LIGHT..=WATER_COLOUR | LOW_LEVEL..=EACH_PROFILE | SIREN | HANDS_LIGHT | FLASHBANG_LIGHT | DETECTOR_LIGHT | SIGNAL_LIGHT | MOLOTOV_LIGHT..=PLACE_14
            | BRAKE_DIMS..=GEAR_LIGHT | WATER_DEPTH..=SEARCH_EDGE | STUN_COLOUR | AIR_LIGHT | FLASHED_AT..=LIGHT_SHOWS | SINK_LIGHT | LOADING_LIGHT | OWN_TOUCH)
}

/// Whether the light bar shows one of these for a boat, a plane or a helicopter.
fn crafts(by: &[&str]) -> bool {
    [BOAT_LIGHT, PLANE_LIGHT, HELI_LIGHT].iter().any(|&i| by.contains(&CHOICES[i].choices[usize::from(value(i))]))
}

/// Whether option `i` does not have its default. The row that selects an own colour stands for this colour, and the rows of its
/// values are compared with those of its default.
pub(crate) fn changed(i: usize) -> bool {
    let n = selected();
    match OWN_VALUES.iter().position(|&own| own == i) {
        Some(k) => value(i) != closest(OWN_DEFAULTS[n])[k],
        None if i == OWN_COLOUR => OWN_RGB[n].load(Relaxed) != OWN_DEFAULTS[n],
        None => value(i) != CHOICES[i].default,
    }
}

/// Resets the option to its default. Returns whether anything changed, and what was turned off by that.
pub(crate) fn to_default(i: usize) -> (bool, Off) {
    let (n, was) = (selected(), changed(i));
    match OWN_VALUES.iter().position(|&own| own == i) {
        // One that has its default already is not set: a colour that lies between the steps stays as it is.
        Some(k) if was => set(i, closest(OWN_DEFAULTS[n])[k]),
        Some(_) => {}
        None if i == OWN_COLOUR => {
            OWN_RGB[n].store(OWN_DEFAULTS[n], Relaxed);
            show_own();
        }
        None => VALUES[i].store(CHOICES[i].default, Relaxed),
    }
    let off = others_off(i);
    (was || !off.is_empty(), off)
}

/// Two configurable orders, each set as a whole: every entry has exactly one place. The light bar effects
/// and the haptics groups: the options for the places, and the entries in them.
const ORDERS: [(&[usize], &[&str]); 2] = [
    (&[PLACE_1, PLACE_2, PLACE_3, PLACE_4, PLACE_5, PLACE_6, PLACE_7, PLACE_8, PLACE_9, PLACE_10, PLACE_11, PLACE_12, PLACE_13, PLACE_14, PLACE_15], LIGHTS),
    (&[FELT_1, FELT_2, FELT_3, FELT_4, FELT_5, FELT_6, FELT_7, FELT_8, FELT_9], FELT),
];
pub(crate) const BY_LIGHT: usize = 0;
pub(crate) const BY_FEEL: usize = 1;
/// The entry in each place. In a shorter order, the unused places contain their own number, which no entry has.
pub(crate) type Order = [u8; LIGHTS.len()];

/// The order that option `i` is a place of, and the number of the place; None: not a place.
pub(crate) fn place(i: usize) -> Option<(usize, usize)> {
    ORDERS.iter().enumerate().find_map(|(of, (places, _))| places.iter().position(|&p| p == i).map(|n| (of, n)))
}

/// The entry in each place of the order `of`.
pub(crate) fn order(of: usize) -> Order {
    std::array::from_fn(|n| ORDERS[of].0.get(n).map_or(n as u8, |&p| value(p)))
}

/// The options of all places that share an entry in `order`: for the first entry that occurs more than once.
pub(crate) fn twice(of: usize, order: &Order) -> Vec<usize> {
    let has = |v: u8| (0..order.len()).filter(move |&n| order[n] == v);
    order.iter().find(|&&v| has(v).count() > 1).map(|&v| has(v).filter_map(|n| ORDERS[of].0.get(n).copied()).collect()).unwrap_or_default()
}

/// Whether the entry in place `n` of `order` occurs in another place too.
pub(crate) fn again(order: &Order, n: usize) -> bool {
    order.iter().filter(|&&v| v == order[n]).count() > 1
}

/// The entries that are in none of the places.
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

/// A complete order from an ini in which entries are missing or duplicated: each entry keeps its saved place if it has
/// one, and each of the others is placed directly after the entry that precedes it by default.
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

/// Sets the whole order at once. Every entry must occur exactly once.
pub(crate) fn set_order(of: usize, order: Order) {
    debug_assert!(twice(of, &order).is_empty());
    ORDERS[of].0.iter().zip(order).for_each(|(&p, v)| VALUES[p].store(v, Relaxed));
}

/// Resets everything to the state of a first start.
pub(crate) fn reset() {
    VISE_OVERLAY.store(false, Relaxed);
    (0..CHOICES.len()).for_each(|i| {
        to_default(i);
    });
    VALUES[OWN_COLOUR].store(0, Relaxed);
    set_own([None; OWNS], true);
    let (key, pad) = crate::inputs::defaults();
    crate::inputs::set_key(key);
    crate::inputs::set_pad(pad);
    crate::presets::forget();
    *asked() = Asked::Never;
}

/// The menu's size, as a factor.
pub(crate) fn menu_size() -> f32 {
    0.7 + 0.1 * f32::from(value(SIZE))
}

/// The menu background's alpha, 0 to 255.
pub(crate) fn menu_alpha() -> u32 {
    [102, 153, 191, 230, 255][usize::from(value(OPACITY)).min(4)]
}

/// Moves an option to its next or previous choice. Returns what was turned off by that (see [`PAIRS`]). Not for places:
/// see [`put`].
pub(crate) fn step(i: usize, by: i32) -> Off {
    let n = CHOICES[i].choices.len() as i32;
    let mut to = (i32::from(value(i)) + by).rem_euclid(n);
    // A swipe that is only set in the ini is offered only if there is one, and Berserk's actions only while that mod is
    // loaded.
    let there = crate::fire::runs();
    let left_out = |to: i32| swipe_of(i).is_some_and(|dir| to == n - 1 && crate::swipe::own(dir) == Act::Off || !there && OFFERED.get(to as usize).is_some_and(|o| o.1.is_berserks()));
    while by != 0 && left_out(to) {
        to = (to + by.signum()).rem_euclid(n);
    }
    set(i, to as u8);
    others_off(i)
}

/// Sets option `i` to its choice `v`, without regard to [`PAIRS`].
pub(crate) fn set(i: usize, v: u8) {
    VALUES[i].store(v, Relaxed);
    if i == OWN_COLOUR {
        show_own();
    } else if OWN_VALUES.contains(&i) {
        mix_own();
    }
}

/// The direction of the swipe that option `i` configures; None: another option.
pub(crate) fn swipe_of(i: usize) -> Option<Dir> {
    Dir::ALL.get(i.checked_sub(SWIPE_UP)?).copied()
}

/// The action of a swipe in that direction.
pub(crate) fn swipe(dir: Dir) -> Act {
    OFFERED.get(usize::from(value(SWIPE_UP + dir as usize))).map_or_else(|| crate::swipe::own(dir), |o| o.1)
}

/// Whether a swipe in any direction has an action.
pub(crate) fn swipes() -> bool {
    Dir::ALL.into_iter().any(|dir| swipe(dir) != Act::Off)
}

/// The minimum distance of a swipe.
pub(crate) fn swipe_far() -> i32 {
    crate::swipe::FAR[usize::from(value(SWIPE_FAR)).min(crate::swipe::FAR.len() - 1)]
}

/// How the large map follows the fingers on the touchpad. None: not at all.
pub(crate) fn map_follows() -> Option<crate::drag::Follows> {
    /// Speed of a finger (mm/s) at which the map moves as fast as it can.
    const FULL: [f32; 3] = [170.0, 100.0, 60.0];
    let of = usize::from(value(MAP_FINGER)).checked_sub(1)?;
    let full = FULL.get(of).copied().filter(|_| haptics())?;
    Some(crate::drag::Follows { full, zooms: value(MAP_PINCH) != 0, glides: value(MAP_GLIDE) != 0 })
}

/// Whether the list follows a finger on the touchpad in the player's phone, instead of the selection. None: a finger does nothing there.
pub(crate) fn phone_finger() -> Option<bool> {
    let of = value(PHONE_FINGER);
    (of != 0).then_some(of == 2)
}

/// Whether a swipe that counts is felt.
pub(crate) fn swipe_felt() -> bool {
    value(SWIPE_FELT) != 0
}

/// The name of choice `v` of option `i` in the ini and in the log.
fn name_of(i: usize, v: u8) -> String {
    match (CHOICES[i].choices[usize::from(v)], swipe_of(i)) {
        (OWN, Some(dir)) => crate::swipe::own_name(dir),
        (name, _) => name.to_owned(),
    }
}

/// Assigns the action with this name to the swipe of option `i`. Returns false, without a change, if there is none.
pub(crate) fn set_swipe(i: usize, name: &str) -> bool {
    let does = swipe_of(i).and_then(|dir| crate::swipe::by_name(dir, name));
    does.inspect(|&v| VALUES[i].store(v as u8, Relaxed)).is_some()
}

pub(crate) fn swipe_name(dir: Dir) -> String {
    let i = SWIPE_UP + dir as usize;
    name_of(i, value(i))
}

// ---- Own colours -----------------------------------------------------------

/// Their keys in the ini, which has them as #RRGGBB.
const OWN_KEYS: [&str; OWNS] = ["own_colour_1", "own_colour_2", "own_colour_3", "own_colour_4"];
/// Rose gold, sea green, lavender and deep violet, which the palette does not have.
const OWN_DEFAULTS: [u32; OWNS] = [0xFF7559, 0x0F6625, 0xBF80FF, 0x440066];
/// The own colours as 0xRRGGBB: levels of the LEDs, as in the palette.
static OWN_RGB: [AtomicU32; OWNS] = {
    let mut all = [const { AtomicU32::new(0) }; OWNS];
    let mut n = 0;
    while n < OWNS {
        all[n] = AtomicU32::new(OWN_DEFAULTS[n]);
        n += 1;
    }
    all
};
/// The values of the menu that each of them was made of. They apply for as long as they result in that colour: a grey has no hue
/// of its own, and a dark or pale colour only an approximate one.
static MADE_OF: [[AtomicU8; 3]; OWNS] = [const { [const { AtomicU8::new(0) }; 3] }; OWNS];
/// The rows with the values of the selected own colour.
const OWN_VALUES: [usize; 3] = [OWN_HUE, OWN_SATURATION, OWN_BRIGHTNESS];
/// The option of which the light bar shows the colour: its number, counted from 1 (0: none).
static PICKED: AtomicUsize = AtomicUsize::new(0);

/// Colour `v` of [`COLOUR_NAMES`]: one of the palette or an own one.
fn rgb(v: u8) -> [u8; 3] {
    let own = |n: usize| levels(OWN_RGB[n.min(OWNS - 1)].load(Relaxed));
    let palette = &crate::light::PALETTE;
    palette.get(usize::from(v)).copied().unwrap_or_else(|| own(usize::from(v) - palette.len()))
}

fn levels(rgb: u32) -> [u8; 3] {
    let [_, r, g, b] = rgb.to_be_bytes();
    [r, g, b]
}

/// The own colour that is selected on its page, from 0.
fn selected() -> usize {
    usize::from(value(OWN_COLOUR)).min(OWNS - 1)
}

/// The colour with these choices of [`OWN_VALUES`].
fn mixed([hue, saturation, brightness]: [u8; 3]) -> u32 {
    let share = |v: usize| v as f32 / (LEVELS.len() - 1) as f32;
    let [r, g, b] = crate::light::mixed(f32::from(hue) * 360.0 / HUES.len() as f32, share(saturation.into()), share(usize::from(brightness) + FAINTEST));
    u32::from_be_bytes([0, r, g, b])
}

/// The choices of [`OWN_VALUES`] that are closest to a colour.
fn closest(rgb: u32) -> [u8; 3] {
    let [hue, saturation, brightness] = crate::light::made_of(levels(rgb));
    let step = |share: f32| (share * (LEVELS.len() - 1) as f32).round() as usize;
    let hue = (hue * HUES.len() as f32 / 360.0).round() as usize % HUES.len();
    [hue, step(saturation), step(brightness).max(FAINTEST) - FAINTEST].map(|v| v as u8)
}

/// The rows get the values of the selected colour. The colour stays as it is, also if it lies between their steps.
fn show_own() {
    let n = selected();
    let (is, was) = (OWN_RGB[n].load(Relaxed), MADE_OF[n].each_ref().map(|v| v.load(Relaxed)));
    let now = if mixed(was) == is { was } else { closest(is) };
    OWN_VALUES.into_iter().zip(now).for_each(|(i, v)| VALUES[i].store(v, Relaxed));
}

/// The selected colour gets the values of the rows.
fn mix_own() {
    let (n, now) = (selected(), OWN_VALUES.map(value));
    MADE_OF[n].iter().zip(now).for_each(|(of, v)| of.store(v, Relaxed));
    OWN_RGB[n].store(mixed(now), Relaxed);
}

/// Whether a finger on the touchpad mixes the selected colour on its page.
pub(crate) fn own_touch() -> bool {
    value(OWN_TOUCH) != 0 && needs(OWN_TOUCH).is_none()
}

/// The selected colour gets the hue and the saturation of a position on the touchpad, across from the left and down from the top (0 to
/// 1); its brightness stays. Returns whether that changes it.
pub(crate) fn own_at([across, down]: [f32; 2]) -> bool {
    let hue = ((across * HUES.len() as f32) as usize).min(HUES.len() - 1);
    let saturation = ((1.0 - down) * (LEVELS.len() - 1) as f32).round() as usize;
    let to = [(OWN_HUE, hue as u8), (OWN_SATURATION, saturation.min(LEVELS.len() - 1) as u8)];
    let changes = to.iter().any(|&(i, v)| value(i) != v);
    if changes {
        to.iter().for_each(|&(i, v)| VALUES[i].store(v, Relaxed));
        mix_own();
    }
    changes
}

/// Sets the own colours that are given; `all`: the others get their defaults.
fn set_own(to: [Option<u32>; OWNS], all: bool) {
    for (n, rgb) in to.into_iter().enumerate() {
        if let Some(rgb) = rgb.or(all.then_some(OWN_DEFAULTS[n])) {
            OWN_RGB[n].store(rgb, Relaxed);
        }
    }
    show_own();
}

/// A colour as the ini has it, and read from there: in upper or lower case, also without the #.
fn hex(rgb: u32) -> String {
    format!("#{rgb:06X}")
}
fn from_hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    let ok = digits.len() == 6 && digits.bytes().all(|c| c.is_ascii_hexdigit());
    u32::from_str_radix(digits, 16).ok().filter(|_| ok)
}

/// All of them, as in the ini.
#[cfg(test)]
pub(crate) fn own_colours() -> [String; OWNS] {
    OWN_RGB.each_ref().map(|rgb| hex(rgb.load(Relaxed)))
}

/// From now on the light bar shows the colour of option `i` and nothing else ([`picked`]); None: no longer.
pub(crate) fn pick(i: Option<usize>) {
    PICKED.store(i.map_or(0, |i| i + 1), Relaxed);
}

/// The colour that the light bar shows instead of everything else: that of the option which is selected in the menu, as its effect
/// has it at its brightest. For the brightness of low revs it is their colour. None: no such option is selected, or its colour is
/// "off" or the launcher's.
pub(crate) fn picked() -> Option<[u8; 3]> {
    let i = PICKED.load(Relaxed).checked_sub(1)?;
    let of = if i == LOW_LEVEL { LIGHT_LOW } else { i };
    colour_of(of).filter(|rgb| *rgb != [0; 3])?;
    Some(if of == MOLOTOV_COLOUR { crate::light::brightest_flame(lit(of)) } else { lit(of) })
}

/// The colour of option `i` as its effect has it: that of low revs has a brightness of its own, besides that of the bar.
fn lit(i: usize) -> [u8; 3] {
    let rgb = colour_of(i).unwrap_or_default();
    if i == LIGHT_LOW { crate::light::dim(rgb, value(LOW_LEVEL).min(20) * 5) } else { rgb }
}

/// The colour that option `i` has now; black: off. None: it is no option of a colour, or the colour is the launcher's.
pub(crate) fn colour_of(i: usize) -> Option<[u8; 3]> {
    if i == OWN_COLOUR {
        return Some(levels(OWN_RGB[selected()].load(Relaxed)));
    }
    let choices = CHOICES[i].choices;
    let name = choices.get(usize::from(value(i))).filter(|_| choices.last() == COLOUR_NAMES.last())?;
    COLOUR_NAMES.iter().position(|of| of == name).map(|v| rgb(v as u8))
}

// ---- What the triggers read ------------------------------------------------

pub(crate) fn style() -> Style {
    [Style::Off, Style::Game, Style::Enhanced][usize::from(value(STYLE)).min(2)]
}

fn strength(i: usize) -> Intensity {
    [Intensity::Weak, Intensity::Medium, Intensity::Strong, Intensity::Hard][usize::from(felt(i)).min(3)]
}

/// The resistance of the guns that is in force: the configured one, or the weak one while adrenaline is in effect.
fn weapon_strength() -> Intensity {
    if crate::feel::eased() { Intensity::Weak } else { strength(WEAPON_STRENGTH) }
}

/// The trigger effects configured for aircraft and boats (craft.rs).
pub(crate) fn craft() -> crate::craft::Set {
    let value = felt;
    let [rotor, skids, shudder, lost] = [HELI_ROTOR, HELI_SKIDS, HELI_SHUDDER, HELI_LOST].map(value);
    let [stall, wheels, load, spool] = [PLANE_STALL, PLANE_WHEELS, PLANE_LOAD, PLANE_SPOOL].map(value);
    let [waves, hump, gear, aground] = [BOAT_WAVES, BOAT_HUMP, BOAT_GEAR, BOAT_AGROUND].map(value);
    crate::craft::Set { rotor, skids, shudder, lost, stall, wheels, load, spool, waves, hump, gear, aground }
}

pub(crate) fn options() -> Options {
    use crate::trigger::{FEATHER, GAMES};
    // The choices as they are in force with the overall strength.
    let value = felt;
    // As the launcher has it: the notch of the PS5, and none on L2, where the limit does not apply.
    let notch = |bike| match value(LIMITER) { AS_LAUNCHER => u8::from(crate::title::limited(bike)), n => n };
    // Vehicles without pedals of their own have those of the earlier defaults: `usual`, or light from half of the travel on.
    let brake = |i, usual| match value(i) { 0 => 0, 1 => FEATHER, OWN_BRAKE => usual, n => n - 1 };
    let on = |i| value(i) != 0;
    Options {
        guns: on(GUNS),
        vehicles: [CARS, BIKES, BOATS, AIRCRAFT].map(value),
        weapons: value(PULL),
        bursts: value(FIRE),
        aim: value(AIM),
        strength: [weapon_strength(), strength(CAR_STRENGTH), strength(BIKE_STRENGTH)],
        brake: brake(BRAKE, 2),
        brake_from: value(BRAKE_FROM),
        bike_brake_from: value(BIKE_BRAKE_FROM),
        abs: value(ABS),
        bike_brake: brake(BIKE_BRAKE, 1),
        throttle: match value(GAS) {
            PULLING_AWAY => 0,
            GAMES_GAS => GAMES,
            FEATHER_GAS => FEATHER,
            OWN_GAS => 2,
            gas => gas,
        },
        bike_abs: value(BIKE_ABS),
        throw_click: on(GRENADE),
        climb: value(BARREL),
        jerk: value(AIM_JERK),
        sticky: on(STICKY),
        reverse: on(REVERSE),
        empty_click: value(EMPTY) != 0,
        start_car: on(START_CAR),
        start_bike: on(START_BIKE),
        bike_throttle: match value(GRIP) { GAMES_GRIP => GAMES, FEATHER_GRIP => FEATHER, OWN_GRIP => 4, grip => grip },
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
        notch: notch(false),
        notch_zone: 3 + value(LIMITER_AT),
        reverse_notch: match value(LIMITER) { AS_LAUNCHER => 0, n => n },
        heavy_brake: value(HEAVY_BRAKE),
        burnout: value(BURNOUT),
        handbrake: value(HANDBRAKE),
        jolt: value(CRASH_JOLT),
        reload: value(RELOAD),
        landing: value(LANDING),
        cough: value(COUGH),
        bike_notch: notch(true),
        bike_launch: 0,
        back_launch: 0,
        gear_shift: value(GEAR_SHIFT),
        gear_brake: value(GEAR_BRAKE),
        refuel: value(REFUEL),
        bike_gear_shift: value(BIKE_GEAR_SHIFT),
        bike_gear_brake: value(BIKE_GEAR_BRAKE),
        limit: value(LIMIT),
        rev_limit: if value(REV_GEARS) > 0 { value(REV_LIMIT) } else { 0 },
        bike_rev_limit: if value(REV_GEARS) > 0 { value(BIKE_REV_LIMIT) } else { 0 },
        rev_gears: value(REV_GEARS).saturating_sub(1),
        kayak: value(KAYAK),
        inflatable: value(INFLATABLE),
        rubber: value(RUBBER),
        specials: {
            let mut specials = [0; crate::magic::HOW_MANY];
            use crate::magic as m;
            for (at, i) in [
                (m::SEMI, PISTOL_STORY), (m::SHOTGUN, SHOTGUN_STORY), (m::SNIPER, SNIPER_STORY), (m::PULSE, SCOPE_HEART), (m::AUTOMATIC, AUTO_STORY), (m::LAUNCHER, LAUNCHER_STORY),
                (m::MAGAZINE, MAGAZINE_END), (m::SILENCER, SOFT_SHOTS), (m::STRIKES, HIT_TICKS), (m::DAZED, WEAK_HANDS),
            ] {
                specials[at] = value(i);
            }
            specials
        },
        drive: crate::pedals::Set {
            edge: value(EDGE),
            own: [value(BRAKE) == OWN_BRAKE, value(GAS) == OWN_GAS],
            bike_own: [value(BIKE_BRAKE) == OWN_BRAKE, value(GRIP) == OWN_GRIP],
            air: value(AIR_BRAKES),
            kerbs: value(KERBS),
            flat: value(FLAT_TYRE),
            lifts: value(BIKE_LIFTS),
            idle: value(BIKE_IDLE),
            nitrous: value(NITRO),
            rest: on(PEDAL_REST),
        },
    }
}

/// Whether the light bar's effects are shown at all: `light_bar` on.
fn lights() -> bool {
    value(LIGHT_BAR) == 0
}

/// Whether the light bar shows the effect of option `i`, as far as the options for the whole bar are concerned.
fn shines(i: usize) -> bool {
    lights() && among(i)
}

/// The light bar with the gas or brake fully pressed: 0 off, 1 dimmed, 2 dark. Kept out of [`Options`], as it is not a
/// trigger effect.
pub(crate) fn pedal_light() -> u8 {
    if shines(PEDAL_LIGHT) { value(PEDAL_LIGHT) } else { 0 }
}

/// The light bar by engine speed: 0 off, 1 the shift light, 2 the colours, 3 both.
pub(crate) fn rpm_light() -> u8 {
    if shines(RPM_LIGHT) { value(RPM_LIGHT) } else { 0 }
}

/// Whether the gear of the vehicle is needed for a gear change on L2 or R2, or on the light bar, which does not depend on the
/// effects of the triggers.
pub(crate) fn gears() -> bool {
    let o = options();
    o.gear_shift > 0 || o.gear_brake > 0 || o.bike_gear_shift > 0 || o.bike_gear_brake > 0 || rpm_light() >= 2 && value(GEAR_LIGHT) != 0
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
    let v = usize::from(value(i)).checked_sub(1).filter(|_| shines(i))?;
    of.get(v).copied()
}

/// The colours configured for the light bar.
pub(crate) fn light_look() -> crate::light::Look {
    let of = |i: usize| rgb(value(i));
    let or_theirs = |i: usize| value(i).checked_sub(1).map(rgb);
    crate::light::Look {
        gas: or_theirs(LIGHT_GAS),
        brake: or_theirs(LIGHT_BRAKE),
        throttle: [of(THROTTLE_L2), of(THROTTLE_R2)],
        beacon: of(BEACON),
        shift: of(LIGHT_SHIFT),
        revs: [LIGHT_LOW, LIGHT_MIDDLE, LIGHT_HIGH].map(lit),
        weak: of(WEAK_COLOUR),
        healed: of(HEALED),
        who: [of(JASON), of(LUCIA)],
        bolt: rgb(BOLT_COLOURS[usize::from(value(BOLT)).min(BOLT_COLOURS.len() - 1)]),
        adrenaline: of(ADRENALINE),
        joint: of(JOINT),
        cocaine: of(COCAINE),
        flash: FLASHES.map(of),
        // A character whose colour is off has its default one here.
        hearts: [JASON, LUCIA].map(|i| rgb(if has_colour(i) { value(i) } else { CHOICES[i].default })),
        death: of(DEATH),
        dazed: of(FLASHBANG_LIGHT),
        exact: detector_light() == Some(crate::detector::Follows::Exactly),
        police: [POLICE_FIRST, POLICE_SECOND].map(of),
        torch: of(TORCH_COLOUR),
        flame: of(MOLOTOV_COLOUR),
        braking: brake_light(),
        handbrake: handbrake_light().then(|| of(HANDBRAKE_LIGHT)),
        gauges: shines(GAUGES) && value(GAUGES) != 0,
        cuts: shines(GEAR_LIGHT) && value(GEAR_LIGHT) != 0,
        depth: [None, Some(20.0), Some(40.0), Some(60.0)][usize::from(value(WATER_DEPTH)).min(3)],
        air: crate::light::AIR,
        water: rgb(WATER_COLOURS[usize::from(value(WATER_COLOUR)).min(WATER_COLOURS.len() - 1)]),
        focus: of(FOCUS_COLOUR),
        stun: of(STUN_COLOUR),
        edge: value(SEARCH_EDGE).checked_sub(1).map(|n| n.min(10) * 5),
        base: who_stays(crate::watch::lucia()).or(light_base()),
        bright: light_level(),
        order: order(BY_LIGHT).map(|v| crate::light::EFFECTS[usize::from(v).min(LIGHTS.len() - 1)]),
    }
}

/// How braking changes the colour of the engine speed; None: not at all.
fn brake_light() -> Option<crate::light::Braking> {
    let flashes = value(BRAKE_DIMS) == 2;
    (shines(BRAKE_DIMS) && value(BRAKE_DIMS) != 0 && rpm_light() >= 2).then_some(crate::light::Braking { flashes })
}

/// Whether the light bar has to know when the ABS works, even if neither L2 nor the haptics show it.
pub(crate) fn abs_light() -> bool {
    brake_light().is_some_and(|b| b.flashes)
}

/// Whether the light bar shows the handbrake of a stationary vehicle.
pub(crate) fn handbrake_light() -> bool {
    shines(HANDBRAKE_LIGHT) && has_colour(HANDBRAKE_LIGHT)
}

/// When the player lights show the fuel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fuel {
    Always,
    /// For a moment after getting in, and while there is little left.
    Low,
}

pub(crate) fn fuel_lights() -> Option<Fuel> {
    [None, Some(Fuel::Always), Some(Fuel::Low)][usize::from(value(FUEL_LIGHTS)).min(2)].filter(|_| shines(FUEL_LIGHTS))
}

/// Whether the player lights fill up while the vehicle is refuelled.
pub(crate) fn refuel_lights() -> bool {
    shines(FUEL_FILLS) && value(FUEL_FILLS) != 0
}

/// Whether L2 has Focus as its second stage (second.rs).
pub(crate) fn aim_focus() -> bool {
    value(AIM_FOCUS) != 0 && value(GUNS) != 0
}

/// The wall in front of that stage: its place, 0 (at 30% of the travel) to 4 (at 70%), and its strength, 0 (light) to 3.
pub(crate) fn aim_focus_wall() -> (u8, u8) {
    (value(AIM_FOCUS_AT), value(AIM_FOCUS_WALL))
}

/// Whether the light bar shows Focus.
pub(crate) fn focus_light() -> bool {
    shines(FOCUS_COLOUR) && has_colour(FOCUS_COLOUR)
}

/// Whether the light bar warns of a car that the police know.
pub(crate) fn known_car_light() -> bool {
    shines(KNOWN_CAR) && value(KNOWN_CAR) != 0
}

/// Whether the light bar shows that a stun gun has the player.
pub(crate) fn stun_light() -> bool {
    shines(STUN_COLOUR) && has_colour(STUN_COLOUR)
}

/// The speed of the game while the menu is open; None: unchanged.
pub(crate) fn menu_speed() -> Option<f32> {
    [None, Some(0.75), Some(0.5), Some(0.25), Some(0.1)][usize::from(value(MENU_SLOW)).min(4)]
}

/// Switches the slow motion of the menu off, or on again with its last speed. Returns whether it is on now.
pub(crate) fn switch_menu_speed() -> bool {
    static LAST: AtomicU8 = AtomicU8::new(0);
    let is = value(MENU_SLOW);
    if is == 0 {
        let last = LAST.load(Relaxed);
        set(MENU_SLOW, if last == 0 { CHOICES[MENU_SLOW].default } else { last });
    } else {
        LAST.store(is, Relaxed);
        set(MENU_SLOW, 0);
    }
    is == 0
}

/// How strongly hot brakes fade: 0 not at all, 1 light, 2 normal, 3 strong. The overall strength does not apply: the more the
/// brakes fade, the lighter L2 is.
pub(crate) fn brake_fade() -> u8 {
    value(BRAKE_FADE)
}

/// Whether the triggers of the guns are lighter while adrenaline is in effect.
pub(crate) fn adrenaline_triggers() -> bool {
    value(GUNS) != 0 && value(ADRENALINE_TRIGGERS) != 0
}

/// The light bar's brightness in percent; unchanged where the light bar is not controlled by the mod.
fn light_level() -> u8 {
    if lights() { value(LIGHT_LEVEL).min(20) * 5 / if value(OVERALL) < NORMAL_OVERALL { 2 } else { 1 } } else { 100 }
}

/// Whether the default colour goes dark during lightning.
pub(crate) fn storm_dark() -> bool {
    shines(STORM_DARK) && value(STORM_DARK) != 0
}

/// Whether the light bar shows the water colour.
pub(crate) fn wet_light() -> bool {
    shines(WATER_LIGHT) && value(WATER_LIGHT) != 0
}

/// Whether the light bar flashes with the headlights of a driver who flashes them at the player.
pub(crate) fn flashed_light() -> bool {
    shines(FLASHED_AT) && value(FLASHED_AT) != 0
}

/// Whether it does so now: in a vehicle (`driving`), or on foot.
pub(crate) fn flashed_now(driving: bool) -> bool {
    flashed_light() && matches!((value(FLASHED_AT), driving), (1, false) | (2, true) | (3, _))
}

/// Whether the light bar flashes while the air under water runs out.
pub(crate) fn air_light() -> bool {
    shines(AIR_LIGHT) && value(AIR_LIGHT) != 0
}

/// The light bar colour while the player is under water (`under`); None: the player is not, or the light bar does not show it.
pub(crate) fn water_light(now: &crate::feel::Now, under: bool) -> Option<[u8; 3]> {
    let colour = WATER_COLOURS[usize::from(value(WATER_COLOUR)).min(WATER_COLOURS.len() - 1)];
    (under && wet_light() && !now.paused).then(|| rgb(colour))
}

/// Whether the light bar shows that the engine of the player's car has drowned.
pub(crate) fn sinking_light() -> bool {
    shines(SINK_LIGHT) && value(SINK_LIGHT) != 0
}

/// Whether a light runs over the player lights while the title loads.
pub(crate) fn loading_light() -> bool {
    shines(LOADING_LIGHT) && value(LOADING_LIGHT) != 0
}

/// The light bar's colour while no effect is active; None: the launcher's own.
fn light_base() -> Option<[u8; 3]> {
    match value(LIGHT_BAR) {
        0 => value(LIGHT_BASE).checked_sub(1).map(rgb),
        1 => None,
        _ => Some([0; 3]),
    }
}

/// The strokes of the pedals of a bicycle on R2 (0 off, 1 light, 2 normal, 3 strong).
pub(crate) fn bicycle_strokes() -> u8 {
    felt(BICYCLE_STROKES)
}

/// The light bar effect while the siren of the player's own vehicle is on.
/// 0 off, 1 briefly when the siren is turned on, 2 for as long as it is on.
pub(crate) fn siren_light() -> u8 {
    if shines(SIREN) { value(SIREN) } else { 0 }
}

/// Whether the light bar shows the heartbeat while the two characters hold hands.
pub(crate) fn hands_light() -> bool {
    shines(HANDS_LIGHT) && value(HANDS_LIGHT) != 0
}

/// Whether the light bar shows a police chase.
pub(crate) fn police_light() -> bool {
    shines(POLICE_LIGHT) && value(POLICE_LIGHT) != 0
}

/// Whether the light bar shows the turn signals.
pub(crate) fn signal_light() -> bool {
    shines(SIGNAL_LIGHT) && value(SIGNAL_LIGHT) != 0
}

/// Whether the player lights show the wanted stars.
pub(crate) fn stars() -> bool {
    shines(STARS) && value(STARS) != 0
}

/// Whether the light bar shows that the flashlight is on.
pub(crate) fn torch_light() -> bool {
    shines(TORCH_LIGHT) && value(TORCH_LIGHT) != 0
}

/// Whether the light bar shows the flame of a molotov cocktail.
pub(crate) fn molotov_light() -> bool {
    shines(MOLOTOV_LIGHT) && value(MOLOTOV_LIGHT) != 0
}

/// The share of health (percent) below which the light bar pulses; None: off.
pub(crate) fn weak_light() -> Option<i32> {
    [None, Some(20), Some(30), Some(40)][usize::from(value(WEAK_LIGHT)).min(3)].filter(|_| shines(WEAK_LIGHT))
}

/// The light bar effect when the player is healed to half health.
pub(crate) fn healed_light() -> bool {
    shines(HEALED) && has_colour(HEALED)
}

/// Whether the light bar flashes with lightning.
pub(crate) fn bolt_light() -> bool {
    shines(BOLT) && has_colour(BOLT)
}

/// The colour of the character being played, if it is configured to stay in place of the default colour.
pub(crate) fn who_stays(lucia: Option<bool>) -> Option<[u8; 3]> {
    let lucia = lucia.filter(|&lucia| value(STAYS) != 0 && who_light(lucia))?;
    Some(rgb(value(if lucia { LUCIA } else { JASON })))
}

/// The light bar effect when the player switches to Jason or to Lucia.
pub(crate) fn who_light(lucia: bool) -> bool {
    let i = if lucia { LUCIA } else { JASON };
    shines(i) && has_colour(i)
}

/// The light bar effect while the player smokes a joint, and for a short time afterwards.
pub(crate) fn joint_light() -> bool {
    shines(JOINT) && has_colour(JOINT)
}

/// In the order of `Flash` in light.rs.
const FLASHES: [usize; crate::light::Flash::ALL.len()] = [DOWNED, KILLED, PROFILE_DOWN, PROFILE_UP, LOVE_DOWN, LOVE_UP, PROFESSIONAL, HARDENED, VIOLENT, PSYCHO, IRREDEEMABLE];

/// Whether the light bar flashes for this event, which the game also marks on the screen.
pub(crate) fn flash_light(flash: crate::light::Flash) -> bool {
    let i = FLASHES[flash as usize];
    shines(i) && has_colour(i) && !folded(i)
}

/// The light bar effect while the player takes cocaine, until it starts to work.
pub(crate) fn cocaine_light() -> bool {
    shines(COCAINE) && has_colour(COCAINE)
}

/// Whether the light bar shows the effect of an adrenaline shot.
pub(crate) fn adrenaline_light() -> bool {
    shines(ADRENALINE) && has_colour(ADRENALINE)
}

/// Whether the light bar shows a flashbang that explodes near the player.
pub(crate) fn flashbang_light() -> bool {
    shines(FLASHBANG_LIGHT) && has_colour(FLASHBANG_LIGHT)
}

/// How the light bar follows the lamp of the metal detector; None: not at all.
pub(crate) fn detector_light() -> Option<crate::detector::Follows> {
    use crate::detector::Follows::*;
    [None, Some(Exactly), Some(Slowly)][usize::from(value(DETECTOR_LIGHT)).min(2)].filter(|_| shines(DETECTOR_LIGHT))
}

/// Whether the light bar shows the player's death.
pub(crate) fn death_light() -> bool {
    shines(DEATH) && has_colour(DEATH)
}

/// Whether a colour is selected, and not "off".
fn has_colour(i: usize) -> bool {
    CHOICES[i].choices[usize::from(value(i))] != "off"
}

/// Whether the mod controls the light bar at all.
pub(crate) fn any_light() -> bool {
    picked().is_some() || pedal_light() != 0 || rpm_light() != 0 || sinking_light() || loading_light() || flashed_light() || handbrake_light() || fuel_lights().is_some() || refuel_lights() || focus_light() || known_car_light() || stun_light() || lights() && [BOAT_LIGHT, PLANE_LIGHT, HELI_LIGHT].iter().any(|&i| value(i) != 0) || police_light() || siren_light() != 0 || hands_light() || torch_light() || molotov_light() || stars() || who_light(false) || who_light(true) || joint_light() || cocaine_light() || lights() && crate::light::Flash::ALL.into_iter().any(flash_light) || weak_light().is_some() || healed_light() || bolt_light() || adrenaline_light() || death_light() || flashbang_light() || signal_light() || detector_light().is_some() || light_base().is_some() || light_level() < 100 || storm_dark() || wet_light()
}

/// Whether GitHub is queried for a newer version at start-up (update.rs).
pub(crate) fn check_updates() -> bool {
    value(CHECK_UPDATES) != 0
}

/// Whether the game's own haptics are played on the controller.
pub(crate) fn haptics() -> bool {
    value(HAPTICS) != 0
}

/// The factor that a choice of [`SHARES`] stands for.
fn share(i: usize) -> f32 {
    f32::from(value(i)) / 20.0
}

/// The option with the strength of a kind.
fn kind_of(k: usize) -> usize {
    if k <= HAPTICS_OTHER - HAPTICS_STEPS { HAPTICS_STEPS + k } else { HAPTICS_FALLS + k - (HAPTICS_OTHER - HAPTICS_STEPS + 1) }
}

pub(crate) fn haptics_kinds() -> [f32; crate::haptics::KINDS] {
    std::array::from_fn(|k| KINDS_ARE[k] * share(kind_of(k)))
}

/// The strength of each kind for the feel "clear": there each sound has its own reference level (haptics/level.rs),
/// which these factors are applied to.
pub(crate) fn haptics_shares() -> [f32; crate::haptics::KINDS] {
    std::array::from_fn(|k| share(kind_of(k)))
}

/// The engines in the grips: the title's own sounds.
pub(crate) fn haptics_engines() -> f32 {
    share(HAPTICS_ENGINES)
}

/// Water in the grips: swimming, wading and steps in puddles.
pub(crate) fn haptics_water() -> f32 {
    share(HAPTICS_WATER)
}

/// The hull of a boat as it falls onto the water after a jump and in a sharp turn (haptics/hull.rs).
pub(crate) fn haptics_hull() -> f32 {
    share(HAPTICS_HULL)
}

/// Single waves under the bow of a boat.
pub(crate) fn haptics_swell() -> f32 {
    share(HAPTICS_SWELL)
}

/// Level of the strokes of a kayak's paddle on the triggers (paddle.rs), 0 to 3.
pub(crate) fn kayak_strokes() -> u8 {
    felt(KAYAK_STROKES)
}

/// The number of the selected feel in haptics/soft.rs (`FEELS`), where "clear", the first choice, is the last one.
pub(crate) fn haptics_feel() -> usize {
    let count = CHOICES[HAPTICS_FEEL].choices.len();
    (usize::from(value(HAPTICS_FEEL)) + count - 1) % count
}

/// Strength of the ordinary rumble within the haptics.
pub(crate) fn haptics_rumble() -> f32 {
    RUMBLE_IS * share(HAPTICS_RUMBLE)
}

/// Strength of the generated rain.
pub(crate) fn haptics_rain() -> f32 {
    RAIN_IS * share(HAPTICS_RAIN)
}

/// When rain is felt in a car, with the roof closed or open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InACar {
    Off,
    Standing,
    Always,
}

pub(crate) fn haptics_in_a_car(open: bool) -> InACar {
    [InACar::Off, InACar::Standing, InACar::Always][usize::from(value(if open { HAPTICS_OPEN } else { HAPTICS_CLOSED })).min(2)]
}

/// The gaits with which rain and snow are felt on foot: 0 only standing, 1 also walking slowly, 2 also walking, 3 also
/// jogging; and whether everything but standing counts only while the player looks up.
pub(crate) fn haptics_weather_while() -> (usize, bool) {
    match value(HAPTICS_WHILE) {
        0 => (0, false),
        1 => (2, true),
        n => (usize::from(n) - 1, false),
    }
}

/// The minimum camera pitch for rain and snow (degrees above the horizon). None: any.
pub(crate) fn haptics_looks_up() -> Option<f32> {
    [None, Some(3.0), Some(15.0)][usize::from(value(HAPTICS_SKY)).min(2)]
}

/// Strength of the generated snowfall.
pub(crate) fn haptics_snow() -> f32 {
    SNOW_IS * share(HAPTICS_SNOW)
}

/// Strength of steps on snow, the same for all gaits.
pub(crate) fn haptics_in_snow() -> f32 {
    share(HAPTICS_CRUNCH)
}

/// Strength of the crunching snow under the feet.
pub(crate) fn haptics_crunch() -> f32 {
    CRUNCH_IS * share(HAPTICS_CRUNCH)
}

/// Strength of steps on stairs, up and down, the same for all gaits.
pub(crate) fn haptics_stairs() -> f32 {
    share(HAPTICS_STAIRS)
}

/// Sharp turns and slides on foot (haptics/footing.rs).
pub(crate) fn haptics_footing() -> f32 {
    share(HAPTICS_FOOTING)
}

/// The bell and the freewheel of a bicycle (haptics/hub.rs).
pub(crate) fn haptics_bicycle() -> f32 {
    share(HAPTICS_BICYCLE)
}

/// Overall gain of the player's footsteps; 0 if none of them is enabled: on level ground, on stairs, in snow, in puddles.
pub(crate) fn haptics_footsteps() -> f32 {
    let stairs = haptics_stairs() > 0.0 && crate::haptics::is_new();
    if haptics() && (haptics_gaits() != [0.0; 4] || haptics_in_snow() > 0.0 || haptics_water() > 0.0 || stairs) { FOOTSTEPS_ARE } else { 0.0 }
}

/// Strength of each gait on level ground relative to [`haptics_footsteps`], in the order of haptics/feet.rs. All are off
/// by default: continuous steps mask everything else that is felt on foot.
pub(crate) fn haptics_gaits() -> [f32; 4] {
    [HAPTICS_FOOTSTEPS, HAPTICS_FOOTSTEPS, HAPTICS_JOG, HAPTICS_SPRINT].map(share)
}

/// Strength of a generated crash (haptics/crash.rs): that of the title's crashes, which it replaces.
pub(crate) fn haptics_crash() -> f32 {
    share(HAPTICS_CRASHES)
}

/// Strength of scraping along a wall, a rail or another vehicle (haptics/scrape.rs).
pub(crate) fn haptics_scraping() -> f32 {
    share(HAPTICS_SCRAPING)
}

/// Strengths of the generated vehicle effects (haptics/road.rs, haptics/engine.rs): the ground under the wheels,
/// sliding tyres, the ABS, bumps, which use the strength of the title's own; and the bangs of the exhaust.
pub(crate) fn haptics_vehicle() -> [f32; 5] {
    [HAPTICS_GROUND, HAPTICS_SLIDES, HAPTICS_ABS, HAPTICS_ROAD, HAPTICS_EXHAUST].map(share)
}

/// Strength of vehicles, posts and walls that the player passes, or that pass the player (passing.rs).
pub(crate) fn haptics_passing() -> f32 {
    share(HAPTICS_PASSING)
}

/// Strength of the click when the two characters' hands meet (haptics/kinds.rs).
pub(crate) fn haptics_hands() -> f32 {
    HANDS_ARE * share(HAPTICS_HANDS)
}

/// Strength of an engine start: how far the title's own sound is attenuated, and the level of the generated pulses
/// (haptics/starter.rs).
pub(crate) fn haptics_start() -> f32 {
    share(HAPTICS_START)
}

/// Strength of the player's body on getting into and out of a vehicle, in addition to the door: clothes and seat
/// (haptics/seat.rs).
pub(crate) fn haptics_seat() -> f32 {
    share(HAPTICS_SEAT)
}

/// Strength of the lighter used for a cigarette, a joint or the rag of a bottle (haptics/clicks.rs).
pub(crate) fn haptics_lighter() -> f32 {
    share(HAPTICS_LIGHTER)
}

/// Strength of the character's heart: on death and after adrenaline (haptics/heart.rs), and while aiming with low health, together with the
/// trembling hand (haptics/frail.rs).
pub(crate) fn haptics_heart() -> f32 {
    share(HAPTICS_HEART)
}

/// The share of health (percent) below which it counts as low there: that of the light bar, or 20 without one.
pub(crate) fn weak_share() -> i32 {
    [20, 20, 30, 40][usize::from(value(WEAK_LIGHT)).min(3)]
}

/// With which guns the heartbeat in Focus is felt (focus.rs): 0 none, 1 through a scope, 2 with every gun.
pub(crate) fn haptics_focus() -> u8 {
    value(HAPTICS_FOCUS)
}

/// Strength of the effects for feeding and petting animals (haptics/animals.rs).
pub(crate) fn haptics_animals() -> f32 {
    share(HAPTICS_ANIMALS)
}

/// Strength of contacts of handled objects (haptics/items.rs).
pub(crate) fn haptics_things() -> f32 {
    share(HAPTICS_THINGS)
}

/// Strength of parts that are bought in the vehicle workshop (haptics/shop.rs): that of the parts of a vehicle.
pub(crate) fn haptics_tuning() -> f32 {
    share(HAPTICS_DOORS)
}

/// Nitrous injection in the grips (haptics/nitrous.rs).
pub(crate) fn haptics_nitro() -> f32 {
    share(HAPTICS_NITRO)
}

/// The jerks of a misfiring engine (haptics/cough.rs).
pub(crate) fn haptics_cough() -> f32 {
    share(HAPTICS_COUGH)
}

/// The speed at which the engine is no longer felt (m/s).
pub(crate) fn haptics_engine_until() -> f32 {
    const EACH: [f32; 9] = [2.0, 4.0, 6.0, 8.0, 10.0, 15.0, 20.0, 30.0, 50.0];
    EACH[usize::from(value(HAPTICS_ENGINE_UNTIL)).min(EACH.len() - 1)] / 3.6
}

/// The engine at idle while the camera is right behind the exhaust of the vehicle, relative to [`haptics_engines`].
pub(crate) fn haptics_engine_close() -> f32 {
    if value(HAPTICS_ENGINES) == 0 { 0.0 } else { share(HAPTICS_ENGINE_CLOSE) }
}

/// The roar of the engine before a gear change (haptics/roar.rs). Off with the engines.
pub(crate) fn haptics_roar() -> f32 {
    if value(HAPTICS_ENGINES) == 0 { 0.0 } else { share(HAPTICS_ROAR) }
}

/// The fuel at the pump in the grips (haptics/fuel.rs).
pub(crate) fn haptics_fuel() -> f32 {
    share(HAPTICS_FUEL)
}

/// Whether explosions are felt at any distance.
pub(crate) fn explosions_from_afar() -> bool {
    value(EXPLOSIONS_FROM) != 0
}

/// Whether the lever of the handbrake is felt at a standstill only.
pub(crate) fn handbrake_stands() -> bool {
    value(HANDBRAKE_WHEN) != 0
}

/// The angle from which on a vehicle that slides sideways is felt: index of the choice (haptics/road.rs has the angles).
pub(crate) fn haptics_drift() -> usize {
    usize::from(value(HAPTICS_DRIFT))
}

/// Whether a drift is felt for as long as it lasts (haptics/road.rs).
pub(crate) fn haptics_long() -> bool {
    value(HAPTICS_LONG) != 0
}

/// Damaged tyres (haptics/tyres.rs).
pub(crate) fn haptics_tyres() -> f32 {
    share(HAPTICS_TYRES)
}

/// Hits that the player takes, and a stun gun (haptics/hurt.rs).
pub(crate) fn haptics_hurt() -> f32 {
    share(HAPTICS_HURT)
}

/// All gunshots: the title's, the recoil (haptics/recoil.rs), and what the player's own stun gun adds to them (haptics/hurt.rs).
pub(crate) fn haptics_shots() -> f32 {
    share(HAPTICS_SHOTS)
}

pub(crate) fn haptics_flashbang() -> f32 {
    share(HAPTICS_FLASHBANG)
}

/// Strengths of the player's small actions, in the order of haptics/small.rs.
pub(crate) fn haptics_small() -> [f32; crate::haptics::small::SMALL] {
    [HAPTICS_TORCH, HAPTICS_FISTS, HAPTICS_THROWS, HAPTICS_CALLS, HAPTICS_BINOCULARS, HAPTICS_DETECTOR].map(share)
}

/// Strength of the metal detector's tones, for every feel.
pub(crate) fn haptics_detector() -> f32 {
    share(HAPTICS_DETECTOR)
}

/// Strengths of the controls and moving parts of a vehicle, in the order of haptics/fittings.rs: all but the handbrake have that of the doors.
pub(crate) fn haptics_fittings() -> [f32; crate::haptics::fittings::FITTINGS] {
    [HAPTICS_DOORS, HAPTICS_DOORS, HAPTICS_DOORS, HAPTICS_HANDBRAKE].map(share)
}

/// Strength of landings (haptics/body.rs).
pub(crate) fn haptics_landings() -> f32 {
    share(HAPTICS_STEPS)
}

/// Strength of the haptics in the gym (haptics/weights.rs, haptics/cardio.rs).
pub(crate) fn haptics_gym() -> f32 {
    share(HAPTICS_GYM)
}

/// Fishing (haptics/fishing.rs).
pub(crate) fn haptics_fishing() -> f32 {
    share(HAPTICS_FISHING)
}

/// How far the small effects are attenuated while many effects are felt (haptics/calm.rs), 0: not at all.
pub(crate) fn haptics_balance() -> u8 {
    value(HAPTICS_BALANCE)
}

/// Whether small knocks of the road get weaker in a row (haptics/habit.rs).
pub(crate) fn haptics_habit() -> bool {
    value(HAPTICS_HABIT) != 0
}

/// Strength of plants that brush against the player in tall grass and bushes (grass.rs).
pub(crate) fn haptics_grass() -> f32 {
    share(HAPTICS_GRASS)
}

/// Strength of the contacts while climbing (haptics/climb.rs): that of the jumps.
pub(crate) fn haptics_climbing() -> f32 {
    share(HAPTICS_JUMPS)
}

/// Strength of the recoil of each round (haptics/recoil.rs) in relation to that of the gunshots, and of what follows its blow in relation to it.
pub(crate) fn haptics_recoil() -> f32 {
    share(HAPTICS_RECOIL)
}
pub(crate) fn haptics_punch() -> f32 {
    share(HAPTICS_PUNCH)
}
/// Which of its styles a shot has.
pub(crate) fn haptics_recoil_style() -> usize {
    value(HAPTICS_STYLE).into()
}
/// Whether the haptics use exclusive mode while nothing else needs the controller's audio device.
pub(crate) fn haptics_straight() -> bool {
    value(HAPTICS_STRAIGHT) != 0
}
/// Whether each kind of gun has a strength of its own.
pub(crate) fn haptics_each_gun() -> bool {
    value(HAPTICS_SHOTS_EACH) != 0
}

/// Strength of the kind of gun with this number (haptics/guns.rs), applied to its shots and to its recoil in addition to
/// the strength of each. 1 for a number that no kind has, and while the kinds have no strengths of their own.
pub(crate) fn haptics_gun(kind: usize) -> f32 {
    if kind < crate::haptics::guns::GUNS && haptics_each_gun() { share(HAPTICS_SHOTS_PISTOLS + kind) } else { 1.0 }
}

/// Strength of the contacts in a cutscene (haptics/scenes.rs).
pub(crate) fn haptics_scenes() -> f32 {
    share(HAPTICS_SCENES)
}

/// Strength of the music of loudspeakers (haptics/clubs.rs).
pub(crate) fn haptics_clubs() -> f32 {
    share(HAPTICS_CLUBS)
}

/// The group in each place, most important first (haptics/order.rs); None: no group is attenuated in favour of another.
pub(crate) fn haptics_order() -> Option<[u8; crate::haptics::GROUPS]> {
    let order = order(BY_FEEL);
    (value(HAPTICS_PRIORITY) != 0).then(|| std::array::from_fn(|n| order[n]))
}

/// The strength of all haptics together, with the overall strength of the mod; 1.0 = 100%.
pub(crate) fn haptics_strength() -> f32 {
    f32::from(value(HAPTICS_STRENGTH) + 1) / 20.0 * [0.7, 1.0, 1.3][usize::from(value(OVERALL)).min(2)]
}

// ---- New and changed options, marked after an update ----------------------

/// A mark that an option has in the menu until it has been viewed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mark {
    New,
    /// The default or the meaning of the choices has changed; an older ini keeps its value.
    Changed,
}

/// Options added or changed by each release compared with the previous one, oldest first. If the ini was written by an
/// older version than the release, the menu shows the mark. A first start shows none.
const MARKS: [(usize, Mark, &str); 318] = [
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
    (ABS, Mark::New, "0.2.5"),
    (BRAKE_FROM, Mark::New, "0.2.5"),
    (BIKE_BRAKE_FROM, Mark::New, "0.2.5"),
    (CHUTE, Mark::New, "0.2.5"),
    (CHUTE_JOLT, Mark::New, "0.2.5"),
    (HANDS, Mark::Changed, "0.2.7"),
    (HANDS_LIGHT, Mark::New, "0.2.7"),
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
    // Defaults lowered to the lightest level of the buzz.
    (GAS, Mark::Changed, "1.0.0"),
    (BRAKE, Mark::Changed, "1.0.0"),
    (GRIP, Mark::Changed, "1.0.0"),
    (BIKE_BRAKE, Mark::Changed, "1.0.0"),
    (REV_LIMIT, Mark::Changed, "1.0.0"),
    (BIKE_REV_LIMIT, Mark::Changed, "1.0.0"),
    (BURNOUT, Mark::Changed, "1.0.0"),
    (LANDING, Mark::Changed, "1.0.0"),
    // New choices for existing options, and new options.
    (LIMITER, Mark::Changed, "1.0.0"),
    (PULL, Mark::Changed, "1.0.0"),
    (FIRE, Mark::Changed, "1.0.0"),
    (AIM, Mark::New, "1.0.0"),
    (GAS, Mark::New, "1.0.0"),
    (GRIP, Mark::New, "1.0.0"),
    (BRAKE, Mark::New, "1.0.0"),
    (BIKE_BRAKE, Mark::New, "1.0.0"),
    (ABS, Mark::New, "1.0.0"),
    (BIKE_ABS, Mark::New, "1.0.0"),
    (CRASH_JOLT, Mark::New, "1.0.0"),
    (RELOAD, Mark::New, "1.0.0"),
    (HANDBRAKE, Mark::New, "1.0.0"),
    (HAPTICS_TORCH, Mark::New, "1.0.0"),
    (HAPTICS_EXHAUST, Mark::New, "1.0.0"),
    (HAPTICS_PASSING, Mark::New, "1.0.0"),
    (HAPTICS_FISTS, Mark::New, "1.0.0"),
    (HAPTICS_GRASS, Mark::New, "1.0.0"),
    (HAPTICS_SCENES, Mark::New, "1.0.0"),
    (HAPTICS_THROWS, Mark::New, "1.0.0"),
    (HAPTICS_CALLS, Mark::New, "1.0.0"),
    (HAPTICS_START, Mark::New, "1.0.0"),
    (HAPTICS_GROUND, Mark::New, "1.0.0"),
    (HAPTICS_SLIDES, Mark::New, "1.0.0"),
    (HAPTICS_LIGHTER, Mark::New, "1.0.0"),
    (PISTOL_STORY, Mark::New, "1.0.0"),
    (SHOTGUN_STORY, Mark::New, "1.0.0"),
    (SNIPER_STORY, Mark::New, "1.0.0"),
    (HELI_ROTOR, Mark::New, "1.0.0"),
    (HELI_SKIDS, Mark::New, "1.0.0"),
    (HELI_SHUDDER, Mark::New, "1.0.0"),
    (PLANE_STALL, Mark::New, "1.0.0"),
    (BOAT_WAVES, Mark::New, "1.0.0"),
    (BOAT_HUMP, Mark::New, "1.0.0"),
    (BOAT_GEAR, Mark::New, "1.0.0"),
    (HELI_LOST, Mark::New, "1.0.0"),
    (PLANE_WHEELS, Mark::New, "1.0.0"),
    (PLANE_LOAD, Mark::New, "1.0.0"),
    (PLANE_SPOOL, Mark::New, "1.0.0"),
    (BOAT_AGROUND, Mark::New, "1.0.0"),
    (EDGE, Mark::New, "1.0.0"),
    (AIR_BRAKES, Mark::New, "1.0.0"),
    (HAPTICS_FLASHBANG, Mark::New, "1.0.0"),
    (FLASHBANG_LIGHT, Mark::New, "1.0.0"),
    (KERBS, Mark::New, "1.0.0"),
    (FLAT_TYRE, Mark::New, "1.0.0"),
    (BIKE_LIFTS, Mark::New, "1.0.0"),
    (BIKE_IDLE, Mark::New, "1.0.0"),
    (SCOPE_HEART, Mark::New, "1.0.0"),
    (AUTO_STORY, Mark::New, "1.0.0"),
    (LAUNCHER_STORY, Mark::New, "1.0.0"),
    (MAGAZINE_END, Mark::New, "1.0.0"),
    (SOFT_SHOTS, Mark::New, "1.0.0"),
    (HIT_TICKS, Mark::New, "1.0.0"),
    (WEAK_HANDS, Mark::New, "1.0.0"),
    (HAPTICS_RECOIL, Mark::New, "1.0.0"),
    (HAPTICS_CLUBS, Mark::New, "1.0.0"),
    (HAPTICS_SEAT, Mark::New, "1.0.0"),
    (HAPTICS_WHILE, Mark::New, "1.0.0"),
    (HAPTICS_SKY, Mark::New, "1.0.0"),
    (HAPTICS_SCRAPING, Mark::New, "1.0.0"),
    (HAPTICS_BINOCULARS, Mark::New, "1.0.0"),
    (HAPTICS_STRAIGHT, Mark::New, "1.0.0"),
    (HAPTICS_ANIMALS, Mark::New, "1.0.0"),
    (HAPTICS_GYM, Mark::New, "1.0.0"),
    (HAPTICS_DETECTOR, Mark::New, "1.0.0"),
    (DETECTOR_LIGHT, Mark::New, "1.0.0"),
    (HAPTICS_THINGS, Mark::New, "1.0.0"),
    (HAPTICS_TYRES, Mark::New, "1.0.0"),
    (HAPTICS_HURT, Mark::New, "1.0.0"),
    (HAPTICS_STAIRS, Mark::New, "1.0.0"),
    (HAPTICS_CRUNCH, Mark::Changed, "1.0.0"),
    (HAPTICS_FEEL, Mark::Changed, "1.0.0"),
    (HAPTICS_RUMBLE, Mark::Changed, "1.0.0"),
    (HAPTICS_WEATHER, Mark::Changed, "1.0.0"),
    (HANDS_LIGHT, Mark::Changed, "1.0.0"),
    (HAPTICS_FISHING, Mark::New, "1.0.0"),
    (SIGNAL_LIGHT, Mark::New, "1.0.0"),
    (ROD, Mark::Changed, "1.0.0"),
    (BITE, Mark::Changed, "1.0.0"),
    (HAPTICS_NITRO, Mark::New, "1.0.0"),
    (NITRO, Mark::New, "1.0.0"),
    (HAPTICS_FOOTING, Mark::New, "1.0.0"),
    (PEDAL_REST, Mark::New, "1.0.0"),
    (BICYCLE_STROKES, Mark::New, "1.0.0"),
    (KAYAK_STROKES, Mark::New, "1.0.0"),
    (RUBBER, Mark::New, "1.0.0"),
    (HAPTICS_BICYCLE, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_EACH, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_PISTOLS, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_REVOLVERS, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_SMGS, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_RIFLES, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_MACHINE_GUNS, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_SHOTGUNS, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_SNIPERS, Mark::New, "1.0.0"),
    (HAPTICS_SHOTS_LAUNCHERS, Mark::New, "1.0.0"),
    (HAPTICS_PUNCH, Mark::New, "1.0.0"),
    (REV_GEARS, Mark::New, "1.0.0"),
    (HAPTICS_HANDBRAKE, Mark::New, "1.0.0"),
    (HAPTICS_DRIFT, Mark::New, "1.0.0"),
    (HAPTICS_FOCUS, Mark::New, "1.0.0"),
    (HANDBRAKE_WHEN, Mark::New, "1.0.0"),
    (EXPLOSIONS_FROM, Mark::New, "1.0.0"),
    (REFUEL, Mark::Changed, "1.0.0"),
    (HAPTICS_FUEL, Mark::New, "1.0.0"),
    (MOLOTOV_LIGHT, Mark::New, "1.0.0"),
    (MOLOTOV_COLOUR, Mark::New, "1.0.0"),
    (PLACE_14, Mark::New, "1.0.0"),
    (BRAKE_DIMS, Mark::New, "1.0.0"),
    (HANDBRAKE_LIGHT, Mark::New, "1.0.0"),
    (FUEL_LIGHTS, Mark::New, "1.0.0"),
    (FUEL_FILLS, Mark::New, "1.0.0"),
    (GAUGES, Mark::New, "1.0.0"),
    (GEAR_LIGHT, Mark::New, "1.0.0"),
    (BRAKE_FADE, Mark::New, "1.0.0"),
    (WATER_DEPTH, Mark::New, "1.0.0"),
    (FOCUS_COLOUR, Mark::New, "1.0.0"),
    (PLACE_15, Mark::New, "1.0.0"),
    (KNOWN_CAR, Mark::New, "1.0.0"),
    (SEARCH_EDGE, Mark::New, "1.0.0"),
    (HAPTICS_HEART, Mark::New, "1.0.0"),
    (ADRENALINE_TRIGGERS, Mark::New, "1.0.0"),
    (STUN_COLOUR, Mark::New, "1.0.0"),
    (MENU_SLOW, Mark::New, "1.0.0"),
    (FONT, Mark::New, "1.0.0"),
    (HAPTICS_ABS, Mark::New, "1.0.0"),
    (HAPTICS_COUGH, Mark::New, "1.0.0"),
    (HAPTICS_ENGINE_UNTIL, Mark::New, "1.0.0"),
    (HAPTICS_ENGINE_CLOSE, Mark::New, "1.0.0"),
    (HAPTICS_ROAR, Mark::New, "1.0.0"),
    (HAPTICS_HULL, Mark::New, "1.0.0"),
    (AIR_LIGHT, Mark::New, "1.0.0"),
    (HAPTICS_SWELL, Mark::New, "1.0.0"),
    (FLASHED_AT, Mark::New, "1.0.0"),
    (OWN_COLOUR, Mark::New, "1.0.0"),
    (OWN_HUE, Mark::New, "1.0.0"),
    (OWN_SATURATION, Mark::New, "1.0.0"),
    (OWN_BRIGHTNESS, Mark::New, "1.0.0"),
    (LIGHT_SHOWS, Mark::New, "1.0.0"),
    (OVERALL, Mark::New, "1.0.0"),
    (SINK_LIGHT, Mark::New, "1.0.0"),
    (HAPTICS_HABIT, Mark::New, "1.0.0"),
    (LOADING_LIGHT, Mark::New, "1.0.0"),
    (OWN_TOUCH, Mark::New, "1.0.0"),
    (MAP_FINGER, Mark::New, "1.0.0"),
    (MAP_PINCH, Mark::New, "1.0.0"),
    (MAP_GLIDE, Mark::New, "1.0.0"),
    (SWIPE_FELT, Mark::New, "1.0.0"),
    (PHONE_FINGER, Mark::New, "1.0.0"),
    (PICTURE, Mark::New, "1.0.0"),
    (WEAK_LIGHT, Mark::Changed, "1.0.0"),
    (PROFILE_UP, Mark::Changed, "1.0.0"),
    (LOVE_DOWN, Mark::Changed, "1.0.0"),
    (JOINT, Mark::Changed, "1.0.0"),
    (LIGHT_BRAKE, Mark::Changed, "1.0.0"),
    (EACH_PROFILE, Mark::Changed, "1.0.0"),
    (UP_DOWN, Mark::Changed, "1.0.0"),
    (LOW_LEVEL, Mark::Changed, "1.0.0"),
    (HAPTICS_BALANCE, Mark::New, "1.0.0"),
    (BARREL, Mark::New, "1.0.0"),
    (AIM_JERK, Mark::New, "1.0.0"),
    (AIM_FOCUS, Mark::New, "1.0.0"),
    (AIM_FOCUS_AT, Mark::New, "1.0.0"),
    (AIM_FOCUS_WALL, Mark::New, "1.0.0"),
    (HAPTICS_STYLE, Mark::New, "1.0.0"),
    (HAPTICS_LONG, Mark::New, "1.0.0"),
];

/// Options that are marked and have not been viewed in the menu yet: `unseen` in the ini.
static UNSEEN: [AtomicBool; CHOICES.len()] = [const { AtomicBool::new(false) }; CHOICES.len()];

/// The mark of option `i` in its latest release, whether viewed or not.
pub(crate) fn marked(i: usize) -> Option<Mark> {
    MARKS.iter().rev().find(|m| m.0 == i).map(|m| m.1)
}

/// The mark of option `i` as long as it has not been viewed.
pub(crate) fn mark(i: usize) -> Option<Mark> {
    if UNSEEN[i].load(Relaxed) { marked(i) } else { None }
}

/// Registers that the option has been viewed in the menu. Returns whether it had a mark until now.
pub(crate) fn see(i: usize) -> bool {
    UNSEEN[i].swap(false, Relaxed)
}

/// What an ini contains about the version that wrote it.
#[derive(Default)]
struct Wrote {
    /// None: older than 0.2.5, which did not write a version.
    version: Option<[u32; 3]>,
    unseen: Vec<usize>,
    /// Options with a valid value.
    has: Vec<usize>,
    asked: Asked,
}

/// Options of 1.0.0 that are on at a first start and change what the triggers and the grips did before: the special
/// effects of the triggers, the pedals that rest, the strokes on R2, and the recoil. After an update from an older version
/// they are off, and marked as new. Before 0.3.0 (`from`) there were no haptics that the recoil could change, so it has its
/// default as they do.
fn off_after_an_update(from: [u32; 3]) -> impl Iterator<Item = usize> {
    let recoil = [HAPTICS_RECOIL].into_iter().filter(move |_| from >= [0, 3, 0]);
    crate::presets::special_options().chain([PEDAL_REST, BICYCLE_STROKES, KAYAK_STROKES, RUBBER]).chain(recoil)
}

/// Applies an ini at start-up.
fn start(text: &str) -> Wrote {
    let wrote = read(text);
    let version = wrote.version.unwrap_or_default();
    if version < [0, 4, 0] {
        off_after_an_update(version).filter(|i| !wrote.has.contains(i)).for_each(|i| VALUES[i].store(0, Relaxed));
    }
    wrote
}

/// Determines the marks to be shown, and whether the menu asks about new defaults. Without an ini: none, as it is a first
/// start. With an ini: those of releases newer than the version that wrote it, and those listed as unseen.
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
    // A question that is not answered yet stays open for later versions with the same defaults.
    let older = |w: &Wrote| w.version.unwrap_or_default() < RETUNED && !matches!(w.asked, Asked::Answered(v) if v >= RETUNED);
    *asked() = wrote.map_or(Asked::Never, |w| if older(w) { Asked::Open(0) } else { w.asked });
}

#[cfg(test)]
pub(crate) fn as_if_loaded(text: Option<&str>) {
    pending(text.map(start).as_ref());
}

/// Applies lines of an ini on top of the current values.
#[cfg(test)]
pub(crate) fn read_for_tests(lines: &str) {
    read(lines);
}

/// Saves and loads the current values.
#[cfg(test)]
pub(crate) fn as_if_saved_and_loaded() {
    as_if_loaded(Some(&text()));
}

// ---- New defaults after an update -----------------------------------------

/// The latest release whose defaults were tuned anew. The ini of an older one keeps its values, and the menu asks whether
/// to use the new defaults instead.
const RETUNED: [u32; 3] = [1, 0, 0];
/// The number of times that the menu asks without getting an answer.
const TIMES: u8 = 3;
/// Options that the new defaults leave as they are. Those of the menu and of the touchpad and the own colours have nothing to do
/// with the tuning; the menu's key and pad buttons stay as well. The default of the haptics' switch leaves them to the launcher,
/// which would turn off those of this mod where they are on.
const PERSONAL: [usize; 24] = [FONT, MAP_FINGER, MAP_PINCH, MAP_GLIDE, SWIPE_FELT, PHONE_FINGER, OWN_COLOUR, OWN_HUE, OWN_SATURATION, OWN_BRIGHTNESS, OWN_TOUCH, LANGUAGE, PICTURE, SIZE, PLACE, OPACITY, MENU_SLOW, CHECK_UPDATES, SWIPE_UP, SWIPE_DOWN, SWIPE_LEFT, SWIPE_RIGHT, SWIPE_FAR, HAPTICS];

/// The state of that question: `new_defaults` in the ini.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Asked {
    /// Nothing to ask: a first start, or an ini of a version with the same defaults.
    #[default]
    Never,
    /// Not answered yet, and how many times it was asked.
    Open(u8),
    /// The version that it was answered for.
    Answered([u32; 3]),
}

static ASKED: Mutex<Asked> = Mutex::new(Asked::Never);
fn asked() -> MutexGuard<'static, Asked> {
    ASKED.lock().unwrap_or_else(|e| e.into_inner())
}

impl Asked {
    fn parse(value: &str) -> Asked {
        let of = |word: &str| value.strip_prefix(word).map(str::trim);
        let open = of("asked").and_then(|n| n.parse().ok()).map(Asked::Open);
        open.or_else(|| of("answered").and_then(crate::update::parse).map(Asked::Answered)).unwrap_or_default()
    }

    fn line(self) -> String {
        match self {
            Asked::Never => String::new(),
            Asked::Open(times) => format!("new_defaults = asked {times}\r\n"),
            Asked::Answered([a, b, c]) => format!("new_defaults = answered {a}.{b}.{c}\r\n"),
        }
    }
}

/// The options that the new defaults set.
fn tuned() -> impl Iterator<Item = usize> {
    (0..CHOICES.len()).filter(|i| !PERSONAL.contains(i))
}

/// Whether the menu asks about the new defaults when it is opened: there is no answer yet, and one of them differs from
/// the current value.
pub(crate) fn asks() -> bool {
    matches!(*asked(), Asked::Open(times) if times < TIMES) && tuned().any(|i| value(i) != CHOICES[i].default)
}

/// [`asks`] at the moment when the menu is opened, which is counted. If the current values are the new defaults already,
/// the question is settled: a later change does not bring it up.
pub(crate) fn ask() -> bool {
    let asks = asks();
    let mut asked = asked();
    match *asked {
        Asked::Open(times) if asks => *asked = Asked::Open(times + 1),
        Asked::Open(times) if times < TIMES => *asked = Asked::Never,
        _ => {}
    }
    asks
}

/// Registers the answer. `new`: the new defaults are applied; otherwise all values stay.
pub(crate) fn answer(new: bool) {
    if new {
        tuned().for_each(|i| {
            to_default(i);
        });
        crate::presets::forget();
    }
    *asked() = Asked::Answered(crate::update::parse(env!("CARGO_PKG_VERSION")).unwrap_or(RETUNED));
    tracing::info!("settings: {}; {}", if new { "the new defaults are applied" } else { "the new defaults are declined" }, crate::presets::summary());
}

// ---- The file -------------------------------------------------------------

static FILE: OnceLock<PathBuf> = OnceLock::new();

/// A local UI preference. Loading another player's effect profile must not
/// re-enable shortcuts reserved by other VISE plugins.
pub(crate) static VISE_OVERLAY: AtomicBool = AtomicBool::new(false);

const HEAD: &str = "\
; Enhanced DualSense
; The menu writes this file. Change it here with the game closed.
;
; menu_key: F1 to F24, A to Z, 0 to 9, Num 0 to Num 9, Home, End, Insert, Delete,
;   Page Up, Page Down, Tab, Space, Pause..., a key code such as 0xDC, or off.
;   Your launcher may use some of F1 to F11 itself.
; menu_pad: buttons joined with +; hold the first ones, press the last one. Or off.
;   Up Down Left Right, Cross Circle Square Triangle, L1 R1 L2 R2 L3 R3,
;   Create Options Touchpad. Xbox: A B X Y, LB RB LT RT LS RS, View Menu.
;   Examples: R1 + Down, L2 + Square, Touchpad
; swipe_up, swipe_down, swipe_left, swipe_right: what a finger over the touchpad presses. As the menu
;   has it (off, Berserk: on/off, Berserk: next fire rate, switch character, Focus, D-pad up, Square, L1...), or buttons as above
;   (the first ones are held, the last one is pressed a moment later), or a key: key F8, key B.
; menu_language: kept for a later version. In this one the menu is in English.
; check_updates: on asks GitHub once at start-up whether a newer version is out (nothing is downloaded); off never asks.
; own_colour_1 to own_colour_4: the colours custom 1 to custom 4, as #RRGGBB: how bright the red, green and blue diodes of the bar
;   are. On a screen the same number looks different; the menu shows what the bar looks like.
; preset_own, trigger_specials_own: your own values, kept while you use a preset or one level for all trigger specials.
;   Those that are not listed have their default.
; version: the version that wrote this file. unseen: what the menu still marks as new or changed.
; new_defaults: how many times the menu has asked whether to use the defaults of a new version, or for which version you
;   have answered.
; Profiles are copies of this file in the folder EnhancedTriggers profiles next to it. The menu shows their file names.
";

/// Whether the ini has the option. The rows of the own colours only show and change what it has under [`OWN_KEYS`].
fn in_the_ini(i: usize) -> bool {
    i != OWN_COLOUR && !OWN_VALUES.contains(&i)
}

/// The text of the file for the current values.
pub(crate) fn text() -> String {
    let mut out = HEAD.replace('\n', "\r\n");
    out.push_str(&format!("version = {}\r\n", env!("CARGO_PKG_VERSION")));
    if VISE_OVERLAY.load(Relaxed) {
        out.push_str("vise_overlay = on\r\n");
    }
    out.push_str(&format!("menu_key = {}\r\nmenu_pad = {}\r\n\r\n", crate::inputs::key().0, crate::inputs::pad().0));
    for (i, c) in CHOICES.iter().enumerate().filter(|(i, _)| in_the_ini(*i)) {
        out.push_str(&format!("{} = {}\r\n", c.key, name_of(i, value(i))));
    }
    for (key, rgb) in OWN_KEYS.iter().zip(&OWN_RGB) {
        out.push_str(&format!("{key} = {}\r\n", hex(rgb.load(Relaxed))));
    }
    out.push_str(&crate::presets::lines());
    let unseen: Vec<&str> = (0..CHOICES.len()).filter(|&i| mark(i).is_some()).map(|i| CHOICES[i].key).collect();
    if !unseen.is_empty() {
        out.push_str(&format!("\r\nunseen = {}\r\n", unseen.join(", ")));
    }
    out.push_str(&asked().line());
    out
}

/// Keys of options of earlier versions that do not exist any more: their lines are ignored.
const GONE: [&str; 17] = [
    "air_free", "flash_brightness", "hold_hands_light_brightness", "kickdown_click", "menu_colours", "motorcycle_kickdown",
    "motorcycle_limiter", "motorcycle_limiter_at", "police_brightness", "relationship_brightness", "reverse_notch", "reverse_notch_at",
    "rpm_brightness", "shift_light_blink", "underwater_boat", "underwater_swimming", "wheel_free",
];

/// The keys and values of an ini.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let lines = text.lines().map(str::trim).filter(|l| !l.starts_with([';', '#']));
    lines.filter_map(|line| line.split_once('=')).map(|(key, val)| (key.trim(), val.trim()))
}

/// Applies the values in `text`; unknown keys and values leave the default.
fn read(text: &str) -> Wrote {
    apply(text, false)
}

/// The menu's language and position, which a profile does not change.
const STAY: [usize; 2] = [LANGUAGE, PLACE];

/// Applies a profile (profiles.rs), an ini that need not be complete: options that are not in it get their defaults. The
/// marks and the question about new defaults stay as they are.
pub(crate) fn take(profile: &str) {
    let was = (crate::inputs::key().0, crate::inputs::pad().0);
    apply(profile, true);
    // With neither a key nor pad buttons, the menu could not be opened any more.
    if crate::inputs::key().1 == 0 && crate::inputs::pad().1 == (0, 0) {
        crate::inputs::set_key(&was.0);
        crate::inputs::set_pad(&was.1);
    }
}

/// Whether `profile` is an ini of this mod: at least one option has a valid value.
pub(crate) fn is_ini(profile: &str) -> bool {
    let option = |key: &str, val: &str| CHOICES.iter().enumerate().any(|(i, c)| c.key == key && c.choices.contains(&val) && in_the_ini(i));
    lines(profile).any(|(key, val)| option(key, val) || OWN_KEYS.contains(&key) && from_hex(val).is_some())
}

/// Whether [`take`] would change nothing with `profile`. `now`: the result of [`text`]. A value that is spelled in
/// another way than there counts as a different one.
pub(crate) fn same(now: &str, profile: &str) -> bool {
    let has: HashMap<&str, &str> = lines(profile).collect();
    let own = OWN_DEFAULTS.map(hex);
    let default = |key: &str| match key {
        "menu_key" => Some(crate::inputs::defaults().0),
        "menu_pad" => Some(crate::inputs::defaults().1),
        _ if OWN_KEYS.contains(&key) => OWN_KEYS.iter().zip(&own).find(|own| *own.0 == key).map(|own| own.1.as_str()),
        _ => CHOICES.iter().find(|c| c.key == key).map(|c| c.choices[usize::from(c.default)]),
    };
    let apart = |key: &str| ["version", "unseen", "new_defaults", "vise_overlay"].contains(&key) || STAY.iter().any(|&i| CHOICES[i].key == key);
    lines(now).filter(|line| !apart(line.0)).all(|(key, val)| has.get(key).copied().or_else(|| default(key)) == Some(val))
}

/// `alone`: options that `text` does not have get their defaults instead of keeping their values, and [`STAY`] are not
/// changed at all.
fn apply(text: &str, alone: bool) -> Wrote {
    let mut wrote = Wrote::default();
    // Whether `text` has a valid key and valid pad buttons for the menu.
    let mut inputs = [false; 2];
    // Options removed in 0.2.5: the buzz at the end of the brake travel, for cars and motorcycles, and the switch for
    // pulling away.
    let (mut end_buzz, mut abs, mut away) = ([None; 2], [false; 2], false);
    // Options removed in 1.0.0: the vibration of the pump on R2, and the lever of the nozzle in its place.
    let (mut pump, mut lever) = (None, None);
    let mut own = [None; OWNS];
    // The unused places of an order keep their own number.
    let mut saved = ORDERS.map(|(places, _)| std::array::from_fn(|n| (n >= places.len()).then_some(n as u8)));
    for (key, val) in lines(text) {
        if key == "vise_overlay" {
            if !alone { VISE_OVERLAY.store(val == "on", Relaxed); }
            continue;
        }
        if key == "version" {
            wrote.version = crate::update::parse(val);
            continue;
        }
        if key == "unseen" {
            wrote.unseen = val.split(',').filter_map(|k| CHOICES.iter().position(|c| c.key == k.trim())).collect();
            continue;
        }
        if key == "new_defaults" {
            wrote.asked = Asked::parse(val);
            continue;
        }
        if key == "menu_key" || key == "menu_pad" {
            let ok = if key == "menu_key" { crate::inputs::set_key(val) } else { crate::inputs::set_pad(val) };
            inputs[usize::from(key == "menu_pad")] |= ok;
            if !ok {
                tracing::warn!("settings: {key} = {val} is not known; kept the default");
            }
            continue;
        }
        if GONE.contains(&key) {
            continue;
        }
        if let Some(n) = OWN_KEYS.iter().position(|&own| own == key) {
            own[n] = from_hex(val).or_else(|| {
                tracing::warn!("settings: {key} = {val} is no colour (#RRGGBB); the default is used");
                Some(OWN_DEFAULTS[n])
            });
            continue;
        }
        let option = CHOICES.iter().position(|c| c.key == key).filter(|&i| in_the_ini(i) && !(alone && STAY.contains(&i)));
        if let Some(i) = option.filter(|&i| swipe_of(i).is_some()) {
            if set_swipe(i, val) {
                wrote.has.push(i);
            } else {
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
            "refuel_buzz" => pump = BUZZES.iter().position(|&b| b == val),
            "refuel_lever" => lever = ["off", "light", "medium", "firm"].iter().position(|&l| l == val),
            _ => {}
        }
        // Names used by older versions.
        let val = match (key, val) {
            ("gym_strength", "weak") => "light weight baby",
            ("gym_strength", "strong") => "yeah buddy",
            // Up to 0.2.1 there was also a weak click, which did not differ perceptibly.
            ("empty_weapon_click", "weak") => "on",
            // A switch up to 0.2.4.
            ("bicycle_pedals", "on") => "light",
            // Up to 0.2.4: the same choices under other names.
            ("damaged_engine", "normally") => "sometimes",
            // Up to 0.3.0 the notch had two strengths, this one and firm.
            ("speed_limiter", "on") => "medium",
            // Up to 0.2.5.
            (_, "hits") if key.starts_with("light_priority_") => "hit markers",
            // The angles before they were given in degrees.
            ("haptics_drift_angle", "low") => "10 degrees",
            ("haptics_drift_angle", "medium") => "15 degrees",
            ("haptics_drift_angle", "high") => "25 degrees",
            _ => val,
        };
        if let Some(i) = option
            && let Some(v) = CHOICES[i].choices.iter().position(|&c| c == val)
        {
            VALUES[i].store(v as u8, Relaxed);
            wrote.has.push(i);
            if let Some((of, n)) = place(i) {
                saved[of][n] = Some(v as u8);
            }
        }
    }
    if alone {
        // After the lines, not before them: other threads read the options meanwhile, and one that is on before and after
        // must not be off in between.
        (0..CHOICES.len()).filter(|i| !wrote.has.contains(i) && !STAY.contains(i)).for_each(|i| VALUES[i].store(CHOICES[i].default, Relaxed));
        let (key, pad) = crate::inputs::defaults();
        if !inputs[0] {
            crate::inputs::set_key(key);
        }
        if !inputs[1] {
            crate::inputs::set_pad(pad);
        }
    }
    set_own(own, alone);
    // The ABS option replaces the buzz: off if that was off, strong if that was strong.
    for (i, at) in [ABS, BIKE_ABS].into_iter().enumerate() {
        if let Some(v @ (0 | 3)) = end_buzz[i].filter(|_| !abs[i]) {
            VALUES[at].store(v as u8, Relaxed);
        }
    }
    // That switch had an effect only while R2 had no other resistance.
    if away && value(GAS) == 0 && matches!(value(LIMITER), 0 | AS_LAUNCHER) {
        VALUES[GAS].store(PULLING_AWAY, Relaxed);
    }
    // The lever has the level of the one that was on; with both on, that of the lever, which was the one that took effect.
    // The vibration was on by default.
    if (pump.is_some() || lever.is_some()) && !wrote.has.contains(&REFUEL) {
        let level = lever.filter(|&l| l > 0).or(pump).map_or(CHOICES[REFUEL].default, |v| v as u8);
        VALUES[REFUEL].store(level, Relaxed);
    }
    others_off(UP_DOWN);
    if !others_off(RPM_LIGHT).is_empty() {
        tracing::info!("settings: full_pedal_light and rpm_light were both on; the light bar shows one, so full_pedal_light is off");
    }
    // A duplicated entry in a manually edited file, or a file from a version with fewer effects.
    for (of, saved) in saved.into_iter().enumerate() {
        let saved_any = (0..ORDERS[of].0.len()).any(|n| saved[n].is_some());
        if !twice(of, &order(of)).is_empty() || saved.iter().any(Option::is_none) {
            set_order(of, whole(saved));
            if saved_any {
                tracing::info!("settings: the {} order did not have everything once: the others are put in", ["light bar's", "haptics'"][of]);
            }
        }
    }
    crate::presets::read(text);
    wrote
}

/// The path of another file in the same folder.
pub(crate) fn beside(name: &str) -> Option<PathBuf> {
    Some(FILE.get()?.with_file_name(name))
}

/// Whether an ini has no line with a value: a file that was cut off, for example as the power failed, can be empty or consist of
/// zeros. It is no ini of an old version.
fn is_empty(text: &str) -> bool {
    !text.lines().any(|line| line.contains('='))
}

/// Reads `path`.
pub(crate) fn load(path: PathBuf) {
    let read = std::fs::read(&path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let first = read.as_ref().map_or_else(|e| e.kind() == std::io::ErrorKind::NotFound, |text| is_empty(text));
    let wrote = match read {
        _ if first => None,
        Ok(text) => Some(start(&text)),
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
    if asks() {
        tracing::info!("settings: written by a version with other defaults; the menu asks whether to use the new ones");
    }
    tracing::info!("settings: {}", crate::presets::summary());
    let _ = FILE.set(path);
    if first {
        // Written at the first start, so that the menu key can be changed in the file.
        save();
    }
}

/// Writes the current settings to an ini: to a temporary file that is complete on the disk before it replaces the old one, so
/// that neither a crash nor a loss of power leaves an incomplete file.
pub(crate) fn write(path: &Path) -> std::io::Result<()> {
    writes(path, &text())
}

fn writes(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("ini.tmp");
    let whole = |mut file: std::fs::File| file.write_all(text.as_bytes()).and_then(|()| file.sync_all());
    let done = std::fs::File::create(&tmp).and_then(whole).and_then(|()| std::fs::rename(&tmp, path));
    done.inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The text that is still to be written with the line about it for the log, and whether [`saves`] runs.
static SAVES: Mutex<(Option<(String, String)>, bool)> = Mutex::new((None, false));
static SAVED: Condvar = Condvar::new();

/// Saves the values. A thread of its own writes the file: while the disk is busy that takes up to half a second, for which the title would
/// stand still.
pub(crate) fn save() {
    if let Some(path) = FILE.get() {
        save_to(path);
    }
}

fn save_to(path: &'static Path) {
    let mut to = SAVES.lock().unwrap_or_else(|e| e.into_inner());
    to.0 = Some((text(), crate::presets::summary()));
    if !std::mem::replace(&mut to.1, true) {
        drop(to);
        if std::thread::Builder::new().name("ini".into()).spawn(|| saves(path)).is_err() {
            saves(path);
        }
    }
}

/// Writes what is to be written, until nothing is left.
fn saves(path: &Path) {
    // The module is not unloaded meanwhile.
    let _inside = crate::unload::Inside::enter();
    loop {
        let next = {
            let mut to = SAVES.lock().unwrap_or_else(|e| e.into_inner());
            to.1 = to.0.is_some();
            to.0.take()
        };
        let Some((text, about)) = next else { return SAVED.notify_all() };
        match writes(path, &text) {
            Ok(()) => tracing::info!("settings: saved; {about}"),
            Err(e) => tracing::warn!("settings: not saved: {e}"),
        }
    }
}

/// Waits until everything is written, but not longer than this. Called at the end of the program as well, when another thread can be gone
/// with the lock.
pub(crate) fn finishes(longest: Duration) {
    if let Ok(to) = SAVES.try_lock() {
        let _ = SAVED.wait_timeout_while(to, longest, |to| to.1);
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn a_file_that_was_cut_off_is_no_old_ini() {
        assert!(["", "\0\0\0\0\0\0", "; settings\r\n"].into_iter().all(is_empty));
        assert!(!is_empty("brake = firm\r\n") && !is_empty(&text()));
        // What is written is whole, and nothing else is left in the folder.
        let dir = std::env::temp_dir().join(format!("ini-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("one.ini");
        assert!((0..2).all(|_| write(&path).is_ok()));
        assert!(!is_empty(&std::fs::read_to_string(&path).unwrap()) && std::fs::read_dir(&dir).unwrap().count() == 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file is written by another thread: the last of several changes is in it, and the end of the game waits for it.
    #[test]
    fn the_last_change_is_in_the_file() {
        let path: &Path = Box::leak(std::env::temp_dir().join(format!("saved-{}.ini", std::process::id())).into_boxed_path());
        for level in [1, 2, 0, 3, 1] {
            set(REFUEL, level);
            save_to(path);
        }
        finishes(Duration::from_secs(10));
        let is = std::fs::read_to_string(path).unwrap();
        assert!(is == text() && !SAVES.lock().unwrap().1);
        reset();
        assert_ne!(is, text());
        let _ = std::fs::remove_file(path);
    }

    /// Until 1.0.0 there were two options for R2 at the pump, of which one could be on: its level is that of the lever. With
    /// both off the lever is off.
    #[test]
    fn an_older_ini_has_its_level_at_the_pump() {
        let is = || (name_of(REFUEL, value(REFUEL)), options().refuel);
        reset();
        assert_eq!(is(), ("normal".to_owned(), 2));
        for (old, level) in [
            ("refuel_buzz = normal\r\nrefuel_lever = off\r\n", 2),
            ("refuel_buzz = strong\r\nrefuel_lever = off\r\n", 3),
            ("refuel_buzz = off\r\nrefuel_lever = light\r\n", 1),
            ("refuel_buzz = off\r\nrefuel_lever = medium\r\n", 2),
            ("refuel_buzz = off\r\nrefuel_lever = firm\r\n", 3),
            ("refuel_buzz = off\r\nrefuel_lever = off\r\n", 0),
            ("refuel_buzz = normal\r\nrefuel_lever = light\r\n", 1),
            ("refuel_buzz = light\r\n", 1),
            ("refuel_buzz = off\r\n", 0),
            ("refuel_lever = off\r\n", 2),
            ("refuel_lever = firm\r\n", 3),
            ("refuel_buzz = loud\r\nrefuel_lever = 5\r\n", 2),
            // The present option decides if it is there.
            ("refuel = light\r\nrefuel_buzz = off\r\nrefuel_lever = firm\r\n", 1),
            ("refuel_buzz = strong\r\nrefuel = off\r\n", 0),
        ] {
            reset();
            read(old);
            assert_eq!(is(), (CHOICES[REFUEL].choices[level].to_owned(), level as u8), "{old}");
            // The same as a profile, which gives the options that it does not have their defaults.
            set(REFUEL, 3);
            take(old);
            assert_eq!(usize::from(value(REFUEL)), level, "{old}");
            // It is saved under its present name only.
            let kept = text();
            assert!(kept.contains(&format!("\r\nrefuel = {}\r\n", is().0)) && !kept.contains("refuel_buzz") && !kept.contains("refuel_lever"), "{kept}");
        }
        reset();
    }

    /// The speed limiter notch and the gas pedal resistance can be active together,
    /// each with its own setting.
    #[test]
    fn a_notch_and_the_gas_pedals_resistance() {
        reset();
        let all = || [GAS, LIMITER].map(value);
        assert_eq!((all(), options().notch), ([OWN_GAS, AS_LAUNCHER], 0), "without a launcher that has it there is no notch by default");
        read("throttle = light, from half\r\n");
        assert_eq!((step(LIMITER, -3), all()), (vec![], [2, 2]));
        assert_eq!((step(GAS, -1), all(), options().throttle, options().notch, options().reverse_notch), (vec![], [1, 2], 1, 2, 2));
        assert_eq!((step(GAS, 2), options().slow_throttle, all()), (vec![], true, [3, 2]));
        assert_eq!((to_default(GAS), all()), ((true, vec![]), [OWN_GAS, 2]));
        read("throttle = light\r\nspeed_limiter = on\r\n");
        assert_eq!((all(), options().notch, options().throttle), ([1, 2], 2, 1));
        reset();
    }

    /// Choices are saved by name: an existing brake setting is kept although "feather" was inserted before it; the new choices reach
    /// the triggers, and new options are off by default.
    #[test]
    fn the_new_choices_of_the_triggers() {
        use crate::trigger as t;
        reset();
        let of = |line: &str| {
            reset();
            read(line);
            assert!(text().contains(&format!("\r\n{line}\r\n")), "{line}");
            options()
        };
        for (name, is) in [("off", 0), ("feather", t::FEATHER), ("light", 1), ("medium", 2), ("firm", 3)] {
            assert_eq!([of(&format!("brake = {name}")).brake, of(&format!("motorcycle_brake = {name}")).bike_brake], [is; 2], "{name}");
        }
        for (name, is) in [("off", 0), ("light", 1), ("light, from half", 2), ("light, pulling away", 0), ("unchanged", t::GAMES), ("feather, from half", t::FEATHER)] {
            assert_eq!(of(&format!("throttle = {name}")).throttle, is, "{name}");
        }
        for (name, is) in [("off", 0), ("light", 1), ("medium", 2), ("strong", 3), ("light, from half", 4), ("unchanged", t::GAMES), ("feather, from half", t::FEATHER)] {
            assert_eq!(of(&format!("motorcycle_throttle = {name}")).bike_throttle, is, "{name}");
        }
        // Pedals that depend on the type of the vehicle, each on its own; the others have a medium brake (on motorcycles a light
        // one) and a throttle that is light from half of the travel on.
        let own = |o: Options| (o.drive.own, o.drive.bike_own);
        assert_eq!((own(of("throttle = by car")), own(of("throttle = light")), own(of("brake = off"))), (([true; 2], [true; 2]), ([true, false], [true; 2]), ([false, true], [true; 2])));
        assert_eq!((own(of("motorcycle_throttle = off")), own(of("motorcycle_brake = firm"))), (([true; 2], [true, false]), ([true; 2], [false, true])));
        let o = of("brake = by car");
        assert_eq!((o.brake, o.throttle, o.bike_brake, o.bike_throttle), (2, 2, 1, 4));
        assert_eq!((of("weapon_pull = at the shot").weapons, of("weapon_fire = a kick per shot").bursts, of("weapon_aim = into the sights").aim), (t::AT_THE_SHOT, t::KICKS, t::INTO_THE_SIGHTS));
        assert_eq!((of("abs_pulse = on the brake").abs, of("motorcycle_abs_pulse = on the brake").bike_abs), (t::ON_THE_BRAKE, t::ON_THE_BRAKE));
        assert_eq!((of("crash_jolt = strong").jolt, of("reload_clicks = light").reload, of("handbrake_turn_l2 = normal").handbrake, of("burnout_buzz = strong").burnout), (3, 1, 2, 3));
        reset();
        let o = options();
        assert_eq!((o.jolt, o.reload, o.handbrake, o.burnout), (0, 0, 0, 0));
        // The reload clicks depend on the haptics and on the weapon effects.
        assert_eq!((needs(RELOAD), needs_as(RELOAD), needs(CRASH_JOLT)), (Some(HAPTICS), None, None));
        step(HAPTICS, 1);
        assert_eq!(needs(RELOAD), None);
        step(GUNS, -1);
        assert_eq!((needs(RELOAD), needs_as(RELOAD)), (Some(GUNS), Some("enhanced")));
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

    /// Options removed in 0.2.5: the buzz at the end of the brake travel and pulling away as a switch. Their values are
    /// carried over to the options that replaced them.
    #[test]
    fn what_was_chosen_for_the_old_ones_is_kept() {
        let of = |text: &str| {
            reset();
            read(text);
            let o = options();
            assert_eq!((o.bike_abs, o.pedals), (1, 1), "the motorcycle's and the pedals are not touched by it");
            (o.abs, o.throttle, o.slow_throttle)
        };
        assert_eq!(of(""), (1, 2, false), "light, as configured");
        for (buzz, abs) in [("off", 0), ("light", 1), ("normal", 1), ("strong", 3)] {
            assert_eq!(of(&format!("brake_buzz = {buzz}\r\n")).0, abs, "{buzz}: its default is the new one's");
        }
        assert_eq!(of("brake_buzz = on\r\n").0, 1, "a switch up to 0.1.13");
        assert_eq!(of("brake_buzz = off\r\nabs_pulse = strong\r\n").0, 3, "the value of its own option counts");
        assert_eq!(of("abs_pulse = off\r\nbrake_buzz = strong\r\n").0, 0);
        // The same for motorcycles, independently; and the bicycle pedals were a switch.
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
        // The same choices under other names, up to 0.2.4.
        read("damaged_engine = normally\r\n");
        assert!(options().cough == 2 && text().contains("\r\ndamaged_engine = sometimes\r\n"));
        reset();
        // The angles of a drift under their former names; and the default.
        assert_eq!(CHOICES[HAPTICS_DRIFT].choices[haptics_drift()], "15 degrees");
        for (name, degrees) in [("low", "10 degrees"), ("medium", "15 degrees"), ("high", "25 degrees"), ("3 degrees", "3 degrees")] {
            read(&format!("haptics_drift_angle = {name}\r\n"));
            assert!(CHOICES[HAPTICS_DRIFT].choices[haptics_drift()] == degrees && text().contains(&format!("\r\nhaptics_drift_angle = {degrees}\r\n")), "{name}");
        }
        // The speed at which the engine is gone is the one in the name of the choice.
        for (i, name) in CHOICES[HAPTICS_ENGINE_UNTIL].choices.iter().enumerate() {
            read(&format!("haptics_engine_until = {name}\r\n"));
            assert!(value(HAPTICS_ENGINE_UNTIL) as usize == i && format!("{:.0} km/h", 3.6 * haptics_engine_until()) == *name, "{name}");
        }
        reset();
        assert!((haptics_engine_until() - 4.0 / 3.6).abs() < 1e-6);
    }

    /// Options that exclude each other, and those that rest while another one is on, name each other in their help texts.
    #[test]
    fn options_that_exclude_each_other_name_each_other() {
        let names = |i: usize, other: usize| CHOICES[i].help.to_lowercase().contains(&CHOICES[other].label.rsplit(": ").next().unwrap().to_lowercase());
        for (a, b) in PAIRS {
            assert!(names(a, b) && names(b, a), "{}, {}", CHOICES[a].key, CHOICES[b].key);
        }
        reset();
        (0..CHOICES.len()).for_each(|i| VALUES[i].store(1, Relaxed));
        let resting: Vec<(usize, usize)> = (0..CHOICES.len()).filter_map(|i| Some((i, rests(i)?))).collect();
        assert_eq!(resting.len(), 2);
        for (i, other) in resting {
            assert!(names(i, other) && names(other, i), "{}, {}", CHOICES[i].key, CHOICES[other].key);
        }
        reset();
    }

    /// Every option that the menu declares ineffective has no effect, whatever else is selected; and no other option is
    /// declared ineffective.
    #[test]
    fn what_needs_another_does_nothing_without_it() {
        use crate::feel::{Now, wanted};
        use crate::ride::{Kind, Rolls};
        use crate::trigger::Trigger;
        let brake = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);
        let off = Some(Trigger::Off);
        // Driving, braking, reversing; and slow.
        let mut nows = Vec::new();
        for kind in [Kind::Other, Kind::Motorcycle] {
            for (titles, rolls) in [([Some(brake), off], Rolls::Forward), ([off, off], Rolls::Back)] {
                for bits in 0..8u8 {
                    let on = |n: u8| bits >> n & 1 != 0;
                    let heavy = on(1) && kind == Kind::Other;
                    let drive = crate::pedals::Now { sort: if heavy { crate::pedals::Sort::Heavy } else { Default::default() }, ..Default::default() };
                    nows.push(Now { titles, rolls, kind, in_vehicle: true, slow: on(0), heavy, drive, pulls: [if on(2) { 255 } else { 90 }, 200], ..Now::default() });
                }
            }
        }
        let felt = || {
            let o = options();
            nows.iter().map(|now| wanted(now, Style::Enhanced, o)).collect::<Vec<_>>()
        };
        let does = |i: usize| {
            let was = value(i);
            let all: Vec<_> = (0..CHOICES[i].choices.len()).map(|v| { VALUES[i].store(v as u8, Relaxed); felt() }).collect();
            VALUES[i].store(was, Relaxed);
            all.iter().any(|a| *a != all[0])
        };
        let these = [LIMITER_AT, BRAKE_FROM, HEAVY_BRAKE, BIKE_BRAKE_FROM];
        let others = [GAS, LIMITER, REVERSE, BRAKE, BIKE_BRAKE, GRIP];
        let mut dice = 0x9E37_79B9_7F4A_7C15u64;
        let mut seen = [[0u32; 2]; 4];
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
        // By default, the place of the notch waits for the notch, and trucks have a brake of their own.
        assert_eq!(these.map(needs), [Some(LIMITER), None, Some(BRAKE), None]);
        // The named option is the one that makes them effective.
        for i in these {
            reset();
            [GAS, REVERSE, BRAKE, BIKE_BRAKE].iter().for_each(|&o| VALUES[o].store(0, Relaxed));
            let mut steps = 0;
            while let Some(other) = needs(i) {
                let strongest = if other == LIMITER { AS_LAUNCHER - 1 } else if i == HEAVY_BRAKE { OWN_BRAKE - 1 } else { CHOICES[other].choices.len() as u8 - 1 };
                VALUES[other].store(strongest, Relaxed);
                steps += 1;
                assert!(steps < 4, "{}", CHOICES[i].key);
            }
            assert!(steps > 0);
        }
        reset();
    }

    /// By default the notch is that of the PS5 while the layer has a speed limiter, and there is none with any other layer. L2 has none.
    #[test]
    fn the_notch_follows_the_launcher() {
        reset();
        let notches = || { let o = options(); [o.notch, o.bike_notch, o.reverse_notch] };
        for (limited, is) in [(false, [0, 0, 0]), (true, [1, 1, 0])] {
            crate::title::as_if_limited(limited);
            assert_eq!(notches(), is);
            assert_eq!(needs(LIMITER_AT), Some(LIMITER).filter(|_| !limited));
        }
        // A strength of the user's own applies with every layer, and so does "off".
        read("speed_limiter = firm\r\n");
        assert_eq!(notches(), [3; 3]);
        read("speed_limiter = off\r\n");
        assert_eq!(notches(), [0; 3]);
        crate::title::as_if_limited(false);
        reset();
    }

    /// The strengths of the notch, and those of older versions: on, and firm.
    #[test]
    fn the_strengths_of_the_notch() {
        for (i, name) in ["off", "light", "medium", "firm", "extra firm"].into_iter().enumerate() {
            reset();
            read(&format!("speed_limiter = {name}\r\n"));
            let o = options();
            assert_eq!([o.notch, o.bike_notch, o.reverse_notch].map(usize::from), [i; 3], "{name}: motorcycles and L2 as cars and R2");
        }
        for (old, is) in [("on", "medium"), ("firm", "firm")] {
            reset();
            read(&format!("speed_limiter = {old}\r\n"));
            assert!(text().contains(&format!("\r\nspeed_limiter = {is}\r\n")), "{old}");
        }
        reset();
    }

    #[test]
    fn the_name_of_a_notch_states_its_position() {
        reset();
        assert_eq!(options().notch_zone, crate::trigger::NOTCH_AT, "as the title has it");
        for name in CHOICES[LIMITER_AT].choices {
            read(&format!("speed_limiter_at = {name}\r\n"));
            assert_eq!(format!("{}0%", options().notch_zone), *name);
        }
        reset();
    }

    /// The options of a first start: `Options::default()`, which has no special effects, and these.
    fn first() -> Options {
        let mut specials = [2; crate::magic::HOW_MANY];
        specials[crate::magic::SILENCER] = 1;
        let drive = crate::pedals::Set { edge: 2, own: [true; 2], bike_own: [true; 2], air: 2, kerbs: 2, flat: 2, lifts: 2, idle: 2, nitrous: 0, rest: true };
        let strength = [crate::trigger::Intensity::Strong, crate::trigger::Intensity::Weak, crate::trigger::Intensity::Weak];
        Options { weapons: 4, bursts: 4, burnout: 0, rev_limit: 0, bike_rev_limit: 0, strength, specials, drive, ..Options::default() }
    }

    #[test]
    fn the_file_gives_back_what_was_chosen() {
        assert_eq!((options(), style()), (first(), Style::Enhanced));
        step(BRAKE, -1);
        step(STYLE, -1);
        let kept = text();
        assert!(kept.contains("brake = firm\r\n") && kept.contains("triggers = unchanged\r\n"), "{kept}");
        reset();
        // A file written by 0.1.13: removed options and former switches give the default.
        read("strength = weak\r\nbrake_buzz = on\r\nhard_start_buzz = on\r\n");
        assert_eq!(options(), first());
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
        // Up to 0.2.1 the empty click had a weak choice, which is now "on".
        read("empty_weapon_click = off\r\n");
        assert!(!options().empty_click);
        read("empty_weapon_click = weak\r\n");
        assert!(options().empty_click && text().contains("empty_weapon_click = on\r\n"));
        reset();
        read("brake = nonsense\r\njunk\r\n= \r\n");
        assert_eq!(options(), first());
        read(&kept);
        assert_eq!((options().brake, style()), (3, Style::Game));
        reset();
        // The light bar's blinking: off by default; a saved value is kept.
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
        // The update check: on by default; "off" is kept.
        assert!(check_updates() && text().contains("\r\ncheck_updates = on\r\n"));
        read("check_updates = off\r\n");
        assert!(!check_updates() && text().contains("\r\ncheck_updates = off\r\n"));
        reset();
        assert!(check_updates());
        for (i, c) in CHOICES.iter().enumerate() {
            assert!(usize::from(value(i)) < c.choices.len());
        }
    }

    /// The action of a swipe: off by default; as selected in the menu, or as set in the ini only.
    #[test]
    fn a_swipe_does_what_the_menu_or_the_ini_says() {
        use crate::pad::{L2, X};
        reset();
        assert!(!swipes() && Dir::ALL.into_iter().all(|d| swipe(d) == Act::Off));
        assert_eq!((needs(SWIPE_FAR), swipe_far()), (Some(SWIPE_UP), 360));
        assert!(text().contains("\r\nswipe_up = off\r\nswipe_down = off\r\nswipe_left = off\r\nswipe_right = off\r\nswipe_length = medium\r\n"));
        // Without Berserk, the menu offers none of its actions.
        crate::fire::tests::lent(None);
        let all: Vec<String> = (0..OFFERED.len() - 3).map(|_| { step(SWIPE_LEFT, 1); swipe_name(Dir::Left) }).collect();
        assert_eq!((all[0].as_str(), all.last().unwrap().as_str(), all.iter().any(|n| n.contains("Berserk"))), ("switch character", "off", false));
        [1, -1].into_iter().for_each(|by| _ = step(SWIPE_LEFT, by));
        assert_eq!(swipe_name(Dir::Left), "off");
        // A previously selected action remains until it is changed.
        read("swipe_left = Berserk: next fire rate\r\n");
        assert_eq!((swipe_name(Dir::Left).as_str(), text().contains("\r\nswipe_left = Berserk: next fire rate\r\n")), ("Berserk: next fire rate", true));
        step(SWIPE_LEFT, -1);
        assert_eq!(swipe_name(Dir::Left), "off");
        // With Berserk, in both directions of the menu: the ini's own action is not offered if there is none.
        crate::fire::tests::lent(Some((1, 1, 0)));
        let all: Vec<String> = (0..OFFERED.len()).map(|_| { step(SWIPE_LEFT, 1); swipe_name(Dir::Left) }).collect();
        assert_eq!((all[0].as_str(), all[1].as_str(), all[2].as_str(), all[3].as_str(), all.last().unwrap().as_str()), ("Berserk: on/off", "Berserk: next fire rate", "Berserk: previous fire rate", "switch character", "off"));
        step(SWIPE_LEFT, -1);
        assert_eq!((swipe_name(Dir::Left).as_str(), needs(SWIPE_FAR)), ("Options", None));
        crate::fire::tests::lent(None);
        // The ini: other spellings of actions that the menu offers, and actions that it does not offer.
        read("swipe_up = D-Pad UP\r\nswipe_down = L2 + Square\r\nswipe_left = key F8\r\nswipe_right = unknown\r\nswipe_length = long\r\n");
        assert_eq!(Dir::ALL.map(swipe), [Act::Pad { hold: 0, press: crate::pad::UP }, Act::Pad { hold: L2, press: X }, Act::Key(0x77), Act::Off]);
        assert_eq!((Dir::ALL.map(swipe_name), swipe_far()), (["D-pad up", "L2 + Square", "key F8", "off"].map(str::to_owned), 540));
        let kept = text();
        assert!(kept.contains("\r\nswipe_up = D-pad up\r\nswipe_down = L2 + Square\r\nswipe_left = key F8\r\nswipe_right = off\r\nswipe_length = long\r\n"), "{kept}");
        // The ini's own action remains among the choices of the menu.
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

    /// The light bar on, without any effect, and with the launcher's colours.
    fn lit() {
        reset();
        for i in [LIGHT_BAR, LIGHT_BASE, LIGHT_GAS, LIGHT_BRAKE, RPM_LIGHT, WEAK_LIGHT, TORCH_LIGHT, POLICE_LIGHT, SIREN, STARS, STORM_DARK, WATER_LIGHT, DETECTOR_LIGHT, SIGNAL_LIGHT, HANDS_LIGHT, MOLOTOV_LIGHT, BRAKE_DIMS, FUEL_LIGHTS, FUEL_FILLS, GAUGES, GEAR_LIGHT, WATER_DEPTH, KNOWN_CAR, SEARCH_EDGE, FLASHED_AT, SINK_LIGHT, LOADING_LIGHT] {
            VALUES[i].store(0, Relaxed);
        }
        [HEALED, BOLT, ADRENALINE, DEATH, FLASHBANG_LIGHT, STUN_COLOUR, FOCUS_COLOUR, HANDBRAKE_LIGHT, JASON, LUCIA, JOINT, COCAINE, DOWNED, KILLED, PROFILE_DOWN, PROFILE_UP, LOVE_DOWN, LOVE_UP, PROFESSIONAL, HARDENED, VIOLENT, PSYCHO, IRREDEEMABLE].iter().for_each(|&i| VALUES[i].store(CHOICES[i].choices.iter().position(|&c| c == "off").unwrap() as u8, Relaxed));
        assert!(!any_light());
    }

    /// The own colours are the last choices of every list of colours, after the names that were there before. The ini has them as
    /// #RRGGBB: any value is kept as it is, one that is no colour is replaced by the default.
    #[test]
    fn every_list_of_colours_ends_with_the_own_ones() {
        reset();
        let own = ["custom 1", "custom 2", "custom 3", "custom 4"];
        for c in CHOICES.iter().filter(|c| c.key.ends_with("_colour") && c.key != CHOICES[OWN_COLOUR].key) {
            let (before, last) = c.choices.split_at(c.choices.len() - OWNS);
            assert!(last == own && !before.iter().any(|name| own.contains(name)), "{}", c.key);
            assert!(before.last() == Some(&"off") || std::ptr::eq(c, &CHOICES[WATER_COLOUR]), "{}", c.key);
        }
        let defaults = ["#FF7559", "#0F6625", "#BF80FF", "#440066"].map(str::to_owned);
        let lines = |to: &[String; OWNS]| (1..).zip(to).map(|(n, rgb)| format!("own_colour_{n} = {rgb}\r\n")).collect::<String>();
        assert!(own_colours() == defaults && text().contains(&lines(&defaults)), "{}", text());
        assert!(["\nown_colour =", "own_hue", "own_saturation", "own_brightness"].iter().all(|key| !text().contains(key)), "{}", text());
        read("own_colour_1 = #12ab34\r\nOWN_COLOUR_2 = #000000\r\nown_colour_2 = 0A0b0C\r\nown_colour_3 = #000000\r\nown_hue = 100\r\n");
        let mine = ["#12AB34", "#0A0B0C", "#000000", "#440066"].map(str::to_owned);
        assert_eq!(own_colours(), mine);
        read("police_first_colour = custom 1\r\nlight_bar_colour = custom 2\r\nlightning_colour = custom 2\r\nunderwater_colour = custom 1\r\njason_colour = custom 4\r\n");
        let look = light_look();
        assert_eq!((look.police[0], look.base, look.bolt, look.who[0]), ([0x12, 0xAB, 0x34], Some([10, 11, 12]), [10, 11, 12], [0x44, 0, 0x66]));
        assert_eq!(water_light(&Default::default(), true), Some([0x12, 0xAB, 0x34]));
        assert!(has_colour(LIGHT_BASE) && has_colour(BOLT) && who_light(false), "none of them is off");
        assert_eq!([POLICE_FIRST, LIGHT_BASE, BOLT, OWN_COLOUR].map(colour_of), [Some([0x12, 0xAB, 0x34]), Some([10, 11, 12]), Some([10, 11, 12]), Some([0x12, 0xAB, 0x34])]);
        // A look at each of them on their page changes none, although they lie between its steps.
        (0..OWNS).for_each(|_| _ = step(OWN_COLOUR, 1));
        let kept = text();
        assert!(own_colours() == mine && kept.contains(&lines(&mine)), "{kept}");
        reset();
        assert_eq!((own_colours(), light_look().police[0]), (defaults.clone(), crate::light::RED));
        as_if_loaded(Some(&kept));
        assert_eq!((own_colours(), text() == kept), (mine.clone(), true));
        // A profile has them too. One that names only some of them leaves the others at their defaults.
        assert!(same(&kept, &kept) && !same(&kept, &kept.replace("#12AB34", "#12AB35")));
        take("own_colour_2 = #010203\r\n");
        assert_eq!(own_colours(), [&defaults[0], "#010203", &defaults[2], &defaults[3]].map(str::to_owned));
        assert!(same(&text(), "own_colour_2 = #010203\r\n") && !same(&text(), "brake = firm\r\n"));
        assert_eq!(["own_colour_4 = #010203", "own_colour_4 = red", "own_hue = 100", "own_colour = 2"].map(is_ini), [true, false, false, false]);
        for bad in ["", "#", "red", "#12345", "#1234567", "##12345", "+12345", "0x1234", "#12 456", "#\u{e9}\u{e9}12"] {
            as_if_loaded(Some(&kept));
            read(&format!("own_colour_1 = {bad}\r\n"));
            assert_eq!(own_colours()[0], defaults[0], "{bad}");
        }
        as_if_loaded(None);
        reset();
    }

    /// The rows of an own colour: 5 degrees or 5% each, and the hue goes round. The values are kept where the colour itself does
    /// not have them any more: a grey has no hue, and the darkest step only few levels.
    #[test]
    fn an_own_colour_is_made_of_its_three_rows() {
        reset();
        let is = || OWN_VALUES.map(|i| CHOICES[i].choices[usize::from(value(i))]);
        let to = |i: usize, name: &str| while CHOICES[i].choices[usize::from(value(i))] != name { step(i, 1); };
        let mine = || own_colours()[selected()].clone();
        // Each default can be set with the rows as well, and is one of the colours that the palette lacks.
        for n in 0..OWNS {
            assert_eq!((selected(), mixed(OWN_VALUES.map(value)), changed(OWN_COLOUR)), (n, OWN_DEFAULTS[n], false));
            assert!(!crate::light::PALETTE.contains(&levels(OWN_DEFAULTS[n])) && !OWN_VALUES.iter().any(|&i| changed(i)));
            step(OWN_COLOUR, 1);
        }
        assert_eq!((is(), OWN_VALUES.map(value)), (["10", "65%", "100%"], OWN_VALUES.map(|i| CHOICES[i].default)));
        // Round in both directions.
        to(OWN_SATURATION, "100%");
        to(OWN_HUE, "355");
        assert_eq!(mine(), "#FF0015");
        step(OWN_HUE, 1);
        assert_eq!((is()[0], mine().as_str()), ("0", "#FF0000"));
        step(OWN_HUE, -1);
        assert_eq!((is()[0], mine().as_str()), ("355", "#FF0015"));
        for (hue, rgb) in [("60", "#FFFF00"), ("120", "#00FF00"), ("180", "#00FFFF"), ("240", "#0000FF"), ("300", "#FF00FF"), ("30", "#FF8000")] {
            to(OWN_HUE, hue);
            assert_eq!(mine(), rgb);
        }
        let all: Vec<_> = (0..HUES.len()).map(|_| { step(OWN_HUE, 1); mine() }).collect();
        assert_eq!(all.iter().collect::<std::collections::BTreeSet<_>>().len(), HUES.len(), "each step is another colour");
        // Through grey and through the darkest step, also with another colour selected in between.
        to(OWN_HUE, "205");
        to(OWN_SATURATION, "15%");
        let was = mine();
        for (i, low, rgb) in [(OWN_SATURATION, "0%", "#FFFFFF"), (OWN_BRIGHTNESS, "10%", "#16181A")] {
            let before = is()[i - OWN_HUE];
            to(i, low);
            assert_eq!(mine(), rgb);
            [1, -1].into_iter().for_each(|by| _ = step(OWN_COLOUR, by));
            assert_eq!(is()[0], "205", "{rgb}");
            to(i, before);
            assert_eq!(mine(), was);
        }
        // Black is not among the steps.
        assert!((0..CHOICES[OWN_BRIGHTNESS].choices.len()).all(|_| { step(OWN_BRIGHTNESS, 1); mine() != "#000000" }));
        // A colour from the ini between the steps: the closest ones are shown, and it stays until a row is changed.
        read("own_colour_2 = #8B4513\r\n");
        step(OWN_COLOUR, 1);
        assert_eq!((is(), mine().as_str()), (["25", "85%", "55%"], "#8B4513"));
        step(OWN_HUE, 1);
        assert_eq!((is(), mine().as_str()), (["30", "85%", "55%"], "#8C5115"));
        // Back to the default: one value, or the whole colour, which stays selected.
        assert_eq!((to_default(OWN_HUE), is()), ((true, Off::new()), ["135", "85%", "55%"]));
        assert_eq!((to_default(OWN_SATURATION).0, to_default(OWN_COLOUR).0, to_default(OWN_COLOUR).0), (false, true, false));
        assert_eq!((selected(), is(), mine().as_str()), (1, ["135", "85%", "40%"], "#0F6625"));
        read("own_colour_2 = #0F6626\r\n");
        assert_eq!((to_default(OWN_HUE).0, mine().as_str(), changed(OWN_COLOUR)), (false, "#0F6626", true));
        // The first start: the first one is selected, with its default.
        reset();
        assert_eq!((selected(), is(), own_colours()), (0, ["10", "65%", "100%"], OWN_DEFAULTS.map(hex)));
    }

    #[test]
    fn the_light_bars_colours_are_the_ones_chosen() {
        use crate::light::{Look, PALETTE};
        assert_eq!((COLOUR_NAMES.len(), COLOUR_NAMES[PALETTE.len() - 1], PALETTE.last()), (PALETTE.len() + OWNS, "off", Some(&[0; 3])));
        for (name, at) in BOLT_NAMES.iter().zip(BOLT_COLOURS).chain(WATER_NAMES.iter().zip(WATER_COLOURS)) {
            assert_eq!(COLOUR_NAMES[usize::from(at)], *name, "a lightning's and the water's are some of them");
        }
        lit();
        let none = Look { healed: [0; 3], who: [[0; 3]; 2], bolt: [0; 3], adrenaline: [0; 3], joint: [0; 3], cocaine: [0; 3], flash: [[0; 3]; 11], death: [0; 3], dazed: [0; 3], stun: [0; 3], focus: [0; 3], braking: None, handbrake: None, gauges: false, cuts: false, depth: None, edge: None, order: light_look().order, ..Look::default() };
        assert_eq!(light_look(), none);
        // The defaults, apart from the order: the same as those of the tests of light.rs and out.rs.
        reset();
        let (is, tried) = (light_look(), Look::default());
        assert_eq!(is, Look { gas: is.gas, brake: is.brake, base: Some([0; 3]), exact: is.exact, order: is.order, ..tried });
        lit();
        read("gas_light_colour = green\r\nbrake_light_colour = white\r\nshift_light_colour = blue\r\nrevs_low_colour = purple\r\nrevs_high_colour = pink\r\nlightning_colour = purple\r\n");
        assert_eq!(light_look(), Look { gas: Some(PALETTE[7]), brake: Some(PALETTE[20]), shift: PALETTE[13], revs: [crate::light::dim(PALETTE[15], 50), PALETTE[2], PALETTE[18]], bolt: PALETTE[15], ..none });
        read("lightning_colour = red\r\n");
        assert_eq!(light_look().bolt, PALETTE[15], "no colour of a lightning: left as it is");
        read("light_bar_colour = off\r\npolice_second_colour = off\r\n");
        assert_eq!((light_look().base, light_look().police[1]), (Some([0; 3]), [0; 3]));
        read("throttle_l2_colour = white\r\nbeacon_colour = blue\r\n");
        assert_eq!((light_look().throttle, light_look().beacon), ([PALETTE[20], PALETTE[11]], PALETTE[13]));
        reset();
    }

    /// The colour of low revs has a brightness of its own, relative to that of the bar.
    #[test]
    fn low_revs_have_a_brightness_of_their_own() {
        use crate::light::{Look, PALETTE, dim};
        lit();
        let all = light_look();
        for percent in [0, 30, 100] {
            VALUES[LOW_LEVEL].store(percent / 5, Relaxed);
            assert_eq!(light_look(), Look { revs: [dim(PALETTE[4], percent), all.revs[1], all.revs[2]], ..all });
        }
        // Its row is disabled while the engine speed is not shown, and so are those of the police colours. A boat shown by engine
        // speed uses the same three colours, and the player's own siren those of the police.
        assert_eq!([LOW_LEVEL, POLICE_FIRST].map(needs), [Some(RPM_LIGHT), Some(POLICE_LIGHT)]);
        (VALUES[BOAT_LIGHT].store(1, Relaxed), VALUES[SIREN].store(1, Relaxed));
        assert_eq!([LOW_LEVEL, POLICE_FIRST].map(needs), [None; 2]);
        VALUES[LIGHT_BAR].store(1, Relaxed);
        assert_eq!([LOW_LEVEL, POLICE_FIRST].map(needs), [Some(LIGHT_BAR); 2]);
        reset();
    }

    #[test]
    fn each_light_effect_has_one_place() {
        use crate::light::EFFECTS;
        use crate::light::Effect::*;
        reset();
        let looks = || light_look().order;
        assert_eq!((looks(), order(BY_LIGHT), twice(BY_LIGHT, &order(BY_LIGHT))), (EFFECTS, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14], vec![]));
        let named = |e: crate::light::Effect| LIGHTS[EFFECTS.iter().position(|&f| f == e).unwrap()];
        assert_eq!([Dying, Weak, Focus, Torch, Flame, Joint, Drive, Water].map(named), ["dying", "low health", "focus", "flashlight", "molotov", "joint and cocaine", "driving", "underwater"]);
        // The first entry that occurs more than once, and all of its places.
        let mut other = order(BY_LIGHT);
        (other[3], other[7], other[9]) = (6, 6, 10);
        assert_eq!(twice(BY_LIGHT, &other), [PLACE_4, PLACE_7, PLACE_8]);
        assert_eq!((place(PLACE_1), place(PLACE_13), place(PLACE_15), place(LIGHT_BASE)), (Some((BY_LIGHT, 0)), Some((BY_LIGHT, 12)), Some((BY_LIGHT, 14)), None));
        let mut other = order(BY_LIGHT);
        // Three places end up identical: the missing effects are reported and inserted where nothing was selected.
        let was = order(BY_LIGHT);
        let mut own = was;
        (own[12], own[13]) = (11, 11);
        assert_eq!((missing(BY_LIGHT, &own), again(&own, 11), again(&own, 10)), (vec!["lightning", "flashlight"], true, false));
        let whole = complete(&own, &was);
        assert_eq!((whole[11], whole[12], whole[13], twice(BY_LIGHT, &whole)), (12, 11, 13, vec![]));
        // The sixth entry is moved to the first place and the seventh to the second; the previous entries take their
        // places.
        let mut own = was;
        (own[0], own[1]) = (5, 6);
        let whole = complete(&own, &was);
        assert_eq!((whole[0], whole[1], whole[5], whole[6], twice(BY_LIGHT, &whole)), (5, 6, 0, 1, vec![]));
        // An entry moved down stays in its new place.
        let mut own = was;
        own[8] = 0;
        assert_eq!((complete(&own, &was)[0], complete(&own, &was)[8]), (8, 0));
        assert_eq!(complete(&was, &was), was);
        assert!(twice(BY_LIGHT, &complete(&[7; 15], &was)).is_empty());
        other.reverse();
        set_order(BY_LIGHT, other);
        let mut back = EFFECTS;
        back.reverse();
        assert_eq!(looks(), back);
        let kept = text();
        reset();
        read(&kept);
        assert_eq!(looks(), back);
        // One entry duplicated and the others missing: the first occurrence is kept, and the others get their default
        // places.
        reset();
        read("light_priority_2 = flashlight\r\nlight_priority_3 = flashlight\r\nlight_priority_4 = nonsense\r\n");
        assert_eq!(looks(), [Dying, Weak, Hits, Profile, Love, Who, Focus, Adrenaline, Joint, Police, Drive, Water, Storm, Torch, Flame]);
        // An order with six entries, from an older version: they keep their relative order, and each of the others is
        // placed after its predecessor in the default order.
        reset();
        read("light_priority_1 = adrenaline\r\nlight_priority_2 = police chase\r\nlight_priority_3 = flashlight\r\nlight_priority_4 = low health\r\nlight_priority_5 = driving\r\nlight_priority_6 = lightning\r\n");
        assert_eq!(looks(), [Dying, Adrenaline, Joint, Police, Torch, Flame, Weak, Hits, Profile, Love, Who, Focus, Drive, Water, Storm]);
        // An order with 13 entries, from before Focus and the molotov cocktail: they come directly after the character switch
        // and the flashlight, wherever those are, and are on. With their options in the file, these apply.
        reset();
        let places = |all: &[&str]| all.iter().enumerate().map(|(n, name)| format!("light_priority_{} = {name}\r\n", n + 1)).collect::<String>();
        let mut all: Vec<&str> = LIGHTS.iter().copied().filter(|name| !matches!(*name, "focus" | "molotov")).collect();
        all.swap(1, 12);
        read(&places(&all));
        assert_eq!(looks(), [Dying, Torch, Flame, Hits, Profile, Love, Who, Focus, Adrenaline, Joint, Police, Drive, Water, Storm, Weak]);
        assert_eq!((molotov_light(), light_look().flame), (true, crate::light::PALETTE[2]));
        read("light_molotov = off\r\nlight_molotov_colour = amber\r\nlight_priority_14 = dying\r\nlight_priority_1 = molotov\r\n");
        assert_eq!((molotov_light(), light_look().flame, looks()[0]), (false, crate::light::PALETTE[3], Flame));
        reset();
        // On by default, with something to show.
        assert_eq!((weak_light(), torch_light(), rpm_light(), pedal_light(), police_light(), stars(), healed_light() && bolt_light() && adrenaline_light() && death_light()), (Some(20), true, 3, 0, true, true, true));
        assert_eq!(light_look().base, Some([0; 3]), "dark while there is nothing");
        // The colour of the character replaces the default colour if it is configured to stay; a colour that is off
        // does not.
        assert_eq!(who_stays(Some(true)), None, "only on a switch");
        VALUES[STAYS].store(1, Relaxed);
        VALUES[JASON].store(colour("sky blue"), Relaxed);
        VALUES[LUCIA].store(colour("off"), Relaxed);
        assert_eq!((who_stays(None), who_stays(Some(false)), who_stays(Some(true))), (None, Some(crate::light::PALETTE[11]), None));
        reset();
    }

    /// The order of the haptics works in the same way and is shorter.
    #[test]
    fn the_haptics_have_an_order_of_their_own() {
        reset();
        let first = order(BY_FEEL);
        assert_eq!((haptics_order(), place(FELT_1), place(FELT_9)), (Some([0, 1, 2, 3, 4, 5, 6, 7, 8]), Some((BY_FEEL, 0)), Some((BY_FEEL, 8))));
        assert_eq!((FELT.len(), &first[9..]), (crate::haptics::GROUPS, &[9, 10, 11, 12, 13, 14][..]));
        let mut own = first;
        own[0] = 8;
        assert_eq!((twice(BY_FEEL, &own), missing(BY_FEEL, &own)), (vec![FELT_1, FELT_9], vec!["explosions and crashes"]));
        let own = complete(&own, &first);
        set_order(BY_FEEL, own);
        assert_eq!(haptics_order(), Some([8, 1, 2, 3, 4, 5, 6, 7, 0]));
        assert_eq!(order(BY_LIGHT), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14], "the light bar has its own");
        let kept = text();
        assert!(kept.contains("\r\nhaptics_priority = on\r\nhaptics_priority_1 = rain and snow\r\n"), "{kept}");
        reset();
        read(&kept);
        assert_eq!(haptics_order(), Some([8, 1, 2, 3, 4, 5, 6, 7, 0]));
        // A manually edited file with a duplicated entry and missing ones.
        reset();
        read("haptics_priority_1 = footsteps\r\nhaptics_priority_2 = footsteps\r\nhaptics_priority_3 = gunshots\r\n");
        assert_eq!(haptics_order(), Some([0, 1, 4, 5, 6, 7, 8, 2, 3]));
        assert!(twice(BY_FEEL, &order(BY_FEEL)).is_empty());
        // The places depend on their switch, and all of it on the haptics.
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
    fn the_light_bar_follows_the_saved_settings() {
        reset();
        let all = text();
        for line in [
            "full_pedal_light = off", "rpm_light = both", "gas_light_colour = red", "brake_light_colour = white", "shift_light_colour = red",
            "revs_low_colour = yellow", "revs_low_brightness = 50%", "revs_middle_colour = orange", "revs_high_colour = red",
            "low_health_light = under 20%", "low_health_colour = red", "police_light = on", "police_first_colour = red", "police_second_colour = blue",
            "flashlight_light = on", "flashlight_colour = white", "light_molotov = on", "light_molotov_colour = orange", "light_bar_colour = off", "wanted_stars = on", "boat_light = off", "plane_light = off", "helicopter_light = off",
            "healed_colour = green", "jason_colour = sky blue", "lucia_colour = magenta", "character_colour_stays = off", "lightning_colour = white", "adrenaline_colour = yellow", "joint_colour = lime", "cocaine_colour = white", "downed_colour = yellow", "killed_colour = red", "profile_down_colour = purple", "profile_up_colour = yellow", "relationship_down_colour = lilac", "relationship_up_colour = hot pink", "death_colour = red",
            "light_priority_1 = dying", "light_priority_2 = low health", "light_priority_3 = hit markers", "light_priority_4 = criminal profile",
            "light_priority_5 = relationship", "light_priority_6 = character switch", "light_priority_7 = focus", "light_priority_8 = adrenaline", "light_priority_9 = joint and cocaine", "light_priority_10 = police chase", "light_priority_11 = driving", "light_priority_12 = underwater", "light_priority_13 = lightning", "light_priority_14 = flashlight", "light_priority_15 = molotov", "professional_colour = yellow", "hardened_colour = orange", "violent_colour = purple", "psycho_colour = lilac", "irredeemable_colour = slate", "profile_up_down = off", "profile_colours = on", "light_bar_brightness = 100%", "storm_dark = on",
            "underwater_light = on", "underwater_colour = cyan",
            "light_brake = dims + ABS flashes", "handbrake_colour = yellow", "fuel_lights = off", "refuel_lights = off",
            "gauge_check = on", "gear_light = on", "underwater_depth = darkest at 40 m", "focus_colour = purple", "known_car_light = on", "police_search_edge = 20%", "stun_colour = ice blue",
            // Its page is one of the main sections of the menu, so that the switch is easy to find.
            "light_bar = on",
        ] {
            assert!(all.contains(&format!("\r\n{line}\r\n")), "{line}");
        }
        assert!(!all.contains("delay"), "there is no option for a delay");
        // An ini that still contains the removed options is read without an error.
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

    /// Each effect of the light bar is shown with the sets that it belongs to: police, stars and health with all of them.
    #[test]
    fn the_light_bar_shows_the_chosen_set_of_effects() {
        use crate::light::Flash;
        const ALL: [bool; 3] = [true; 3];
        const ACTION: [bool; 3] = [false, true, false];
        const DRIVER: [bool; 3] = [false, false, true];
        const NONE: [bool; 3] = [false; 3];
        reset();
        // Those that are off by default.
        for (i, v) in [(RPM_LIGHT, 3), (SIREN, 1), (FUEL_LIGHTS, 1), (FUEL_FILLS, 1), (DETECTOR_LIGHT, 1), (STORM_DARK, 1), (BOAT_LIGHT, 2), (FLASHED_AT, 3)] {
            VALUES[i].store(v, Relaxed);
        }
        let flashed = |v: u8| { VALUES[FLASHED_AT].store(v, Relaxed); [false, true].map(flashed_now) };
        assert_eq!([0, 1, 2, 3].map(flashed), [[false; 2], [true, false], [false, true], [true; 2]]);
        type Shown = fn() -> bool;
        let boat = || craft_light(&crate::feel::Now { kind: crate::ride::Kind::Boat, in_vehicle: true, ..Default::default() }).is_some();
        let all: [(&str, Shown, [bool; 3]); 37] = [
            ("police", police_light, ALL), ("a known car", known_car_light, ALL), ("stars", stars, ALL), ("low health", || weak_light().is_some(), ALL),
            ("healed", healed_light, ALL), ("death", death_light, ALL), ("air", air_light, ALL),
            ("downed", || flash_light(Flash::Down), ACTION), ("killed", || flash_light(Flash::Killed), ACTION), ("focus", focus_light, ACTION),
            ("adrenaline", adrenaline_light, ACTION), ("joint", joint_light, ACTION), ("cocaine", cocaine_light, ACTION), ("flashbang", flashbang_light, ACTION),
            ("stun gun", stun_light, ACTION), ("molotov", molotov_light, ACTION),
            ("engine speed", || rpm_light() == 3, DRIVER), ("braking", || light_look().braking.is_some(), DRIVER), ("abs", abs_light, DRIVER),
            ("gauges", || light_look().gauges, DRIVER), ("gears", || light_look().cuts, DRIVER), ("handbrake", || light_look().handbrake.is_some(), DRIVER),
            ("hazard lights", signal_light, DRIVER), ("headlights", flashed_light, DRIVER), ("fuel", || fuel_lights().is_some(), DRIVER), ("refuelling", refuel_lights, DRIVER),
            ("siren", || siren_light() != 0, DRIVER), ("a boat", boat, DRIVER), ("a sinking car", sinking_light, DRIVER),
            ("relationship", || flash_light(Flash::LoveUp), NONE), ("profile", || flash_light(Flash::Psycho), NONE), ("character", || who_light(true), NONE), ("hands", hands_light, NONE),
            ("flashlight", torch_light, NONE), ("detector", || detector_light().is_some(), NONE), ("water", wet_light, NONE), ("lightning", || bolt_light() && storm_dark(), NONE),
        ];
        for (name, shown, _) in &all {
            assert!(shown(), "{name}: with \"all\"");
        }
        for (n, set) in ["minimal", "action", "driver"].into_iter().enumerate() {
            read(&format!("light_bar_shows = {set}\r\n"));
            for (name, shown, expected) in &all {
                assert_eq!(shown(), expected[n], "{name}: {set}");
            }
            assert!(any_light() && light_look().base == light_base() && light_level() == 100, "{set}");
        }
        // An effect that is in none of the sets is so on purpose: a new one has to be listed in one of them, or here.
        let without: Vec<&str> = (0..CHOICES.len()).filter(|&i| on_the_bar(i)).filter(|&i| {
            (1..=3).all(|set| { VALUES[LIGHT_SHOWS].store(set, Relaxed); !among(i) && needs(i) == Some(LIGHT_SHOWS) })
        }).map(|i| CHOICES[i].key).collect();
        assert_eq!(
            without.join(" "),
            "flashlight_light flashlight_colour lightning_colour storm_dark underwater_light underwater_colour jason_colour lucia_colour \
             character_colour_stays profile_down_colour profile_up_colour relationship_down_colour relationship_up_colour professional_colour hardened_colour violent_colour \
             psycho_colour irredeemable_colour profile_up_down profile_colours hold_hands_light detector_light underwater_depth loading_light"
        );
        reset();
    }

    /// The overall strength applies on top of all others: "gentle" has the lightest choice of each effect of the triggers, "strong"
    /// the next stronger one. What is off stays off, a choice without grades stays as it is, and the stored values do not change.
    #[test]
    fn the_overall_strength_applies_on_top_of_the_others() {
        reset();
        let overall = |name: &str| VALUES[OVERALL].store(CHOICES[OVERALL].choices.iter().position(|&c| c == name).unwrap() as u8, Relaxed);
        let named = |i: usize, v: u8| CHOICES[i].choices[usize::from(v)];
        for i in (0..CHOICES.len()).filter(|&i| i != OVERALL) {
            let is = value(i);
            for v in 0..CHOICES[i].choices.len() as u8 {
                VALUES[i].store(v, Relaxed);
                let [gentle, normal, strong] = ["gentle", "normal", "strong"].map(|name| { overall(name); felt(i) });
                assert!(gentle <= v && normal == v && strong >= v && usize::from(strong) < CHOICES[i].choices.len(), "{} {}", CHOICES[i].key, named(i, v));
                assert!(named(i, v) != "off" || (gentle, strong) == (v, v));
                assert!(named(i, gentle) != "off" || named(i, v) == "off");
            }
            VALUES[i].store(is, Relaxed);
        }
        for (i, stored, gentle, strong) in [
            (GEAR_SHIFT, "light", "light", "normal"), (KERBS, "normal", "light", "strong"), (KERBS, "strong", "light", "strong"), (WEAPON_STRENGTH, "strong", "weak", "strong"), (WEAPON_STRENGTH, "very hard", "weak", "very hard"),
            (PULL, "at the shot", "at the shot", "at the shot"), (FIRE, "a kick per shot", "a kick per shot", "a kick per shot"), (FIRE, "strong", "light", "strong"),
            (BRAKE, "by car", "by car", "by car"), (BRAKE, "medium", "light", "firm"), (BRAKE, "feather", "feather", "feather"), (ABS, "on the brake", "on the brake", "on the brake"),
            (LIMITER, "firm", "firm", "firm"), (LIMITER, "light", "light", "light"), (BOAT_GAS, "medium", "light", "medium"), (BOAT_GAS, "light, from half", "light, from half", "light, from half"),
            (INFLATABLE, "medium", "light", "firm"), (INFLATABLE, "strong buzz", "buzz", "strong buzz"), (GYM_STRENGTH, "medium", "light weight baby", "yeah buddy"),
            (HANDS, "light, from 90%", "light, from 90%", "light, from 90%"), (HANDS, "medium", "light", "medium"), (COUGH, "often", "often", "often"),
        ] {
            VALUES[i].store(CHOICES[i].choices.iter().position(|&c| c == stored).unwrap() as u8, Relaxed);
            let is = ["gentle", "strong"].map(|name| { overall(name); named(i, felt(i)) });
            assert_eq!(is, [gentle, strong], "{} {stored}", CHOICES[i].key);
            VALUES[i].store(CHOICES[i].default, Relaxed);
        }
        // The defaults: the resistance of guns, cars and motorcycles, the special effects, the haptics and the light bar.
        let all = || {
            let (o, c) = (options(), craft());
            let specials = [PISTOL_STORY, SHOTGUN_STORY, SOFT_SHOTS].map(felt);
            (o.strength, o.specials[crate::magic::SEMI], o.drive.kerbs, c.rotor, [bicycle_strokes(), kayak_strokes()], specials, haptics_strength(), light_level())
        };
        use Intensity::{Medium, Strong, Weak};
        overall("normal");
        let first = options();
        overall("gentle");
        assert_eq!(all(), ([Weak; 3], 1, 1, 1, [1; 2], [1, 1, 1], 0.7, 50));
        assert!(options() != first && (options().guns, options().weapons, options().bursts) == (first.guns, first.weapons, first.bursts));
        overall("strong");
        assert_eq!(all(), ([Strong, Medium, Medium], 3, 3, 3, [3; 2], [3, 3, 1], 1.3, 100));
        overall("normal");
        assert_eq!(all(), ([Strong, Weak, Weak], 2, 2, 2, [2; 2], [2, 2, 1], 1.0, 100));
        assert_eq!(options(), first);
        // The strength of the haptics and the brightness of the bar are factors.
        read("haptics_strength = 50%\r\nlight_bar_brightness = 40%\r\noverall_strength = gentle\r\n");
        assert_eq!((haptics_strength(), light_level()), (0.35, 20));
        reset();
    }

    #[test]
    fn the_water_has_its_colour_where_that_is_chosen() {
        use crate::feel::Now;
        use crate::light::PALETTE;
        reset();
        let foot = Now::default();
        let both = || [true, false].map(|under| water_light(&foot, under));
        assert_eq!(both(), [Some(PALETTE[10]), None], "under the water only");
        read("underwater_colour = blue\r\n");
        assert_eq!(both(), [Some(PALETTE[13]), None]);
        assert_eq!(water_light(&Now { paused: true, ..foot }, true), None);
        read("underwater_light = off\r\n");
        assert_eq!((both(), wet_light()), ([None; 2], false));
        read("underwater_light = on\r\nlight_bar = launcher's\r\n");
        assert_eq!((both(), wet_light()), ([None; 2], false));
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
        // Each choice has the effect that its name states.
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

    /// Each option for aircraft and boats controls the effect that it is named after, all of them off by default; and
    /// each depends on the switch of its vehicle type.
    #[test]
    fn what_an_aircraft_and_a_boat_do_is_chosen_one_by_one() {
        use crate::craft::Set;
        reset();
        type One = fn(u8) -> Set;
        let all: [(usize, &str, One, &[usize]); 12] = [
            (HELI_ROTOR, "helicopter_rotor", |rotor| Set { rotor, ..Set::default() }, &[AIRCRAFT]),
            (HELI_SKIDS, "helicopter_skids", |skids| Set { skids, ..Set::default() }, &[AIRCRAFT]),
            (HELI_SHUDDER, "helicopter_shudder", |shudder| Set { shudder, ..Set::default() }, &[AIRCRAFT]),
            (PLANE_STALL, "plane_stick_shaker", |stall| Set { stall, ..Set::default() }, &[AIRCRAFT]),
            (BOAT_WAVES, "boat_waves", |waves| Set { waves, ..Set::default() }, &[BOATS, BIKES]),
            (BOAT_HUMP, "boat_planing", |hump| Set { hump, ..Set::default() }, &[BOATS, BIKES]),
            (BOAT_GEAR, "boat_gear", |gear| Set { gear, ..Set::default() }, &[BOATS, BIKES]),
            (HELI_LOST, "helicopter_shot_down", |lost| Set { lost, ..Set::default() }, &[AIRCRAFT]),
            (PLANE_WHEELS, "plane_wheels", |wheels| Set { wheels, ..Set::default() }, &[AIRCRAFT]),
            (PLANE_LOAD, "plane_load", |load| Set { load, ..Set::default() }, &[AIRCRAFT]),
            (PLANE_SPOOL, "plane_engine_lag", |spool| Set { spool, ..Set::default() }, &[AIRCRAFT]),
            (BOAT_AGROUND, "boat_aground", |aground| Set { aground, ..Set::default() }, &[BOATS, BIKES]),
        ];
        all.iter().for_each(|one| VALUES[one.0].store(0, Relaxed));
        assert_eq!(craft(), Set::default());
        for (i, key, one, waits) in all {
            assert_eq!((CHOICES[i].key, whose(i), CHOICES[i].choices[usize::from(CHOICES[i].default)]), (key, Some(waits), "normal"));
            for (v, name) in CHOICES[i].choices.iter().enumerate() {
                read(&format!("{key} = {name}\r\n"));
                assert_eq!(craft(), one(v as u8), "{key} {name}");
            }
            VALUES[i].store(0, Relaxed);
        }
        reset();
    }

    #[test]
    fn the_pulse_of_the_abs_and_the_free_travel_of_the_brake() {
        reset();
        assert_eq!((options().abs, options().brake_from), (1, 0));
        read("abs_pulse = strong\r\nbrake_free_travel = 50%\r\n");
        assert_eq!((options().abs, options().brake_from), (3, 3));
        reset();
    }

    /// The gear is read for the light bar as well, whatever the triggers do at a gear change.
    #[test]
    fn the_light_bar_has_the_gear_without_the_triggers() {
        const NONE: &str = "gear_shift = off\r\ngear_shift_braking = off\r\nmotorcycle_gear_shift = off\r\nmotorcycle_gear_shift_braking = off\r\n";
        reset();
        read(NONE);
        assert!(gears());
        for off in ["gear_light = off\r\n", "rpm_light = shift light\r\n", "rpm_light = off\r\n", "light_bar = launcher's\r\n"] {
            reset();
            read(&format!("{NONE}{off}"));
            assert!(!gears(), "{off}");
            read("motorcycle_gear_shift = normal\r\n");
            assert!(gears(), "{off}");
        }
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
        // All levels and their names.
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
        // The colours do not depend on a switch.
        step(PEDAL_LIGHT, 1);
        assert!(step(LIGHT_SHIFT, 1).is_empty() && pedal_light() == 1);
        // An ini with both options: engine speed takes precedence.
        read("full_pedal_light = strong\r\nrpm_light = both\r\n");
        assert_eq!((pedal_light(), rpm_light()), (0, 3));
        reset();
    }

    #[test]
    fn new_and_changed_wait_until_seen() {
        let now = || (0..CHOICES.len()).filter(|&i| mark(i).is_some()).collect::<Vec<_>>();
        // Options that this version adds or changes: marked after an update from an older version.
        let this: Vec<usize> = { let mut v: Vec<_> = MARKS.iter().filter(|m| m.2 == "1.0.0").map(|m| m.0).collect(); v.sort(); v.dedup(); v };
        let and = |v: &[usize]| { let mut v = [v, &this[..]].concat(); v.sort(); v.dedup(); v };
        let all = and(&[GAS, PLACE, GRIP, PEDALS, BIKE_STRENGTH, BIKE_BRAKE, BIKE_ABS, BOAT_GAS, GYM_STRENGTH, PLANE_ENGINE, HELI_UP, HELI_DOWN, REV_LIMIT, BIKE_REV_LIMIT, INFLATABLE, KAYAK, BIKE_BRAKE_FROM, PEDAL_LIGHT, CHECK_UPDATES, RPM_LIGHT, JASON, LUCIA, STAYS, JOINT, COCAINE, DOWNED, KILLED, PROFILE_DOWN, PROFILE_UP, LOVE_DOWN, LOVE_UP, PLACE_7, PLACE_8, PLACE_9, PLACE_10, PLACE_11, PLACE_12, PLACE_13, PROFESSIONAL, HARDENED, VIOLENT, PSYCHO, IRREDEEMABLE, UP_DOWN, EACH_PROFILE, LIGHT_GAS, LIGHT_BRAKE, LIGHT_SHIFT, LIGHT_LOW, LIGHT_MIDDLE, LIGHT_HIGH, LOW_LEVEL, WEAK_LIGHT, WEAK_COLOUR, POLICE_LIGHT, POLICE_FIRST, POLICE_SECOND, TORCH_LIGHT, TORCH_COLOUR, PLACE_1, PLACE_2, PLACE_3, PLACE_4, LIGHT_BASE, LIGHT_BAR, STARS, STICKY, BOAT_LIGHT, HEALED, PLACE_5, PLACE_6, BOLT, ADRENALINE, DEATH, LIGHT_LEVEL, STORM_DARK, PLANE_LIGHT, HELI_LIGHT, THROTTLE_R2, THROTTLE_L2, BEACON, BOAT_ENGINE, WATER_LIGHT, WATER_COLOUR, ABS, BRAKE_FROM, CHUTE, CHUTE_JOLT, HANDS, HANDS_BEAT, SIREN, SWIPE_UP, SWIPE_DOWN, SWIPE_LEFT, SWIPE_RIGHT, SWIPE_FAR, HANDS_LIGHT, HAPTICS, HAPTICS_STRENGTH, HAPTICS_STEPS, HAPTICS_FIGHTS, HAPTICS_SHOTS, HAPTICS_HANDLING, HAPTICS_EXPLOSIONS, HAPTICS_ENGINES, HAPTICS_ROAD, HAPTICS_CRASHES, HAPTICS_DOORS, HAPTICS_WATER, HAPTICS_WEATHER, HAPTICS_PARACHUTE, HAPTICS_PHONE, HAPTICS_OTHER, HAPTICS_RUMBLE, HAPTICS_FEEL, GUNS, HAPTICS_RAIN, HAPTICS_FOOTSTEPS, HAPTICS_SNOW, HAPTICS_CRUNCH, HAPTICS_PRIORITY, FELT_1, FELT_2, FELT_3, FELT_4, FELT_5, FELT_6, FELT_7, FELT_8, FELT_9, HAPTICS_CLOSED, HAPTICS_OPEN, HAPTICS_FALLS, HAPTICS_JUMPS, HAPTICS_MENUS, HAPTICS_JOG, HAPTICS_SPRINT, HAPTICS_HANDS, CARS, BIKES, BOATS, AIRCRAFT]);
        let sorted = |mut v: Vec<usize>| { v.sort(); v };
        // A first start: nothing is marked, and the file contains the version.
        as_if_loaded(None);
        assert_eq!(now(), Vec::<usize>::new());
        let kept = text();
        assert!(kept.contains(&format!("\r\nversion = {}\r\n", env!("CARGO_PKG_VERSION"))) && !kept.contains("\nunseen ="), "{kept}");
        as_if_saved_and_loaded();
        assert_eq!(now(), Vec::<usize>::new());
        // 0.2.4 did not write a version: everything added since is marked.
        as_if_loaded(Some("menu_key = F3\r\nthrottle = off\r\n"));
        assert_eq!(now(), sorted(all.clone()));
        assert_eq!((mark(BOAT_GAS), mark(REV_LIMIT), mark(PEDALS), mark(GRENADE)), (Some(Mark::Changed), Some(Mark::Changed), Some(Mark::New), None));
        as_if_loaded(Some("version = 0.2.4\r\n"));
        assert_eq!(now(), sorted(all.clone()));
        // Viewed options stay viewed after saving; the others stay marked, and the version is the current one.
        assert!(see(GAS) && !see(GAS) && see(PEDAL_LIGHT));
        let kept = text();
        let left: Vec<usize> = all.iter().copied().filter(|&i| i != GAS && i != PEDAL_LIGHT).collect();
        let keys: Vec<&str> = left.iter().map(|&i| CHOICES[i].key).collect();
        assert!(kept.contains(&format!("\r\nunseen = {}\r\n", keys.join(", "))), "{kept}");
        as_if_saved_and_loaded();
        assert_eq!(now(), left);
        assert_eq!(marked(GAS), Some(Mark::New), "seen, still what it is: a new choice since its new default");
        // Written by this version: only the listed options are marked; unknown keys and those without a mark are
        // ignored.
        as_if_loaded(Some("version = 1.0.0\r\nunseen = throttle, grenade_click, nonsense\r\n"));
        assert_eq!(now(), vec![GAS]);
        for this_one in ["1.0.0", "1.0"] {
            as_if_loaded(Some(&format!("version = {this_one}\r\n")));
            assert_eq!(now(), Vec::<usize>::new(), "{this_one}");
        }
        // Written by an older release: options added since, and those not viewed yet.
        as_if_loaded(Some("version = 0.3.0\r\n"));
        assert_eq!(now(), this);
        assert_eq!([PULL, FIRE, HAPTICS_FEEL, HAPTICS_RECOIL].map(mark), [Some(Mark::Changed), Some(Mark::Changed), Some(Mark::Changed), Some(Mark::New)]);
        as_if_loaded(Some("version = 0.2.7\r\n"));
        assert_eq!(now(), and(&(HAPTICS..=AIRCRAFT).collect::<Vec<_>>()));
        let latest = [SWIPE_UP, SWIPE_DOWN, SWIPE_LEFT, SWIPE_RIGHT, SWIPE_FAR, HANDS_LIGHT, HAPTICS, HAPTICS_STRENGTH, HAPTICS_STEPS, HAPTICS_FIGHTS, HAPTICS_SHOTS, HAPTICS_HANDLING, HAPTICS_EXPLOSIONS, HAPTICS_ENGINES, HAPTICS_ROAD, HAPTICS_CRASHES, HAPTICS_DOORS, HAPTICS_WATER, HAPTICS_WEATHER, HAPTICS_PARACHUTE, HAPTICS_PHONE, HAPTICS_OTHER, HAPTICS_RUMBLE, HAPTICS_FEEL, GUNS, HAPTICS_RAIN, HAPTICS_FOOTSTEPS, HAPTICS_SNOW, HAPTICS_CRUNCH, HAPTICS_PRIORITY, FELT_1, FELT_2, FELT_3, FELT_4, FELT_5, FELT_6, FELT_7, FELT_8, FELT_9, HAPTICS_CLOSED, HAPTICS_OPEN, HAPTICS_FALLS, HAPTICS_JUMPS, HAPTICS_MENUS, HAPTICS_JOG, HAPTICS_SPRINT, HAPTICS_HANDS, CARS, BIKES, BOATS, AIRCRAFT];
        as_if_loaded(Some("version = 0.2.6\r\nunseen = siren_light\r\n"));
        assert_eq!(now(), and(&[&[HANDS, SIREN][..], &latest].concat()));
        as_if_loaded(Some("version = 0.2.5\r\n"));
        assert_eq!(now(), and(&[&[WEAK_LIGHT, HANDS, HANDS_BEAT, SIREN][..], &latest].concat()));
        assert_eq!((mark(WEAK_LIGHT), mark(SIREN)), (Some(Mark::Changed), Some(Mark::New)));
        as_if_loaded(Some("version = 0.2.5\r\nunseen = throttle\r\n"));
        assert_eq!(now(), and(&[&[GAS, WEAK_LIGHT, HANDS, HANDS_BEAT, SIREN][..], &latest].concat()));
        as_if_loaded(Some("version = 1.0.0\r\nunseen = inflatables\r\n"));
        assert_eq!(now(), vec![INFLATABLE]);
        as_if_loaded(None);
        reset();
    }

    /// The defaults of 1.0.0 are those of a first start. An ini of 0.3.0 keeps all its values, and the special effects of
    /// the triggers and the recoil in the grips are off until they are chosen.
    #[test]
    fn an_update_leaves_the_triggers_and_the_grips_as_they_were() {
        // 0.3.0 had the options up to here, and these with another default.
        const HAD: usize = CRASH_JOLT;
        let were = [(GAS, "light, from half"), (BRAKE, "medium"), (GRIP, "light, from half"), (BIKE_BRAKE, "light"), (PULL, "by weapon"), (FIRE, "normal"), (BURNOUT, "normal"), (LANDING, "normal"), (REV_LIMIT, "normal"), (BIKE_REV_LIMIT, "normal"), (HAPTICS_FEEL, "smooth"),
            (HAPTICS_FOOTSTEPS, "100%"), (HAPTICS_JOG, "100%"), (HAPTICS_SPRINT, "100%"), (HAPTICS_RUMBLE, "100%"), (HAPTICS_WEATHER, "100%"), (HANDS_LIGHT, "off")];
        let line = |i: usize| format!("{} = {}\r\n", CHOICES[i].key, were.iter().find(|w| w.0 == i).map_or_else(|| name_of(i, CHOICES[i].default), |w| w.1.to_owned()));
        let old: Vec<String> = (0..HAD).map(line).collect();
        reset();
        as_if_loaded(Some(&format!("version = 0.3.0\r\n{}", old.concat())));
        let now = text();
        assert!(old.iter().all(|line| now.contains(&format!("\r\n{line}"))), "{now}");
        assert_eq!((haptics_feel(), crate::haptics::is_new(), haptics_recoil(), mark(HAPTICS_FEEL)), (1, false, 0.0, Some(Mark::Changed)));
        let off: Vec<usize> = off_after_an_update([0, 3, 0]).collect();
        assert_eq!((off.len(), off.iter().collect::<std::collections::BTreeSet<_>>().len()), (34, 34));
        for i in HAD..CHOICES.len() {
            let stays = if off.contains(&i) { 0 } else { CHOICES[i].default };
            assert_eq!((value(i), mark(i)), (stays, Some(Mark::New)), "{}", CHOICES[i].key);
        }
        assert!(off.iter().all(|&i| CHOICES[i].default != 0 && CHOICES[i].choices[0] == "off"));
        // Saved by this version, they stay as they are; a value that is there is used in any case.
        reset();
        as_if_loaded(Some(&now));
        assert_eq!(text(), now);
        reset();
        as_if_loaded(Some("version = 0.3.0\r\nhaptics_recoil = 50%\r\nkerbs = light\r\n"));
        assert_eq!([HAPTICS_RECOIL, KERBS, PISTOL_STORY].map(value), [10, 1, 0]);
        // An ini from before the haptics: these are as at a first start, the triggers are as they were.
        for old in ["version = 0.2.7\r\n", "throttle = off\r\n"] {
            reset();
            as_if_loaded(Some(old));
            assert_eq!((crate::haptics::is_new(), haptics_recoil(), value(KERBS), value(PISTOL_STORY)), (true, 1.0, 0, 0), "{old}");
            assert_eq!(crate::presets::summary(), "preset: your own, overall strength: normal, trigger specials: off");
        }
        // A line removed by hand from an ini of this version: the default.
        reset();
        as_if_loaded(Some("version = 1.0.0\r\n"));
        assert_eq!((haptics_recoil(), options(), value(NITRO)), (1.0, first(), 0));
        as_if_loaded(None);
        reset();
    }

    /// Whether to use the new defaults is asked after an update from a version with others, until there is an answer or
    /// it was asked three times. The ini has both.
    #[test]
    fn new_defaults_are_asked_about_after_an_update() {
        let line = || text().lines().find_map(|l| l.strip_prefix("new_defaults = ").map(str::to_owned)).unwrap_or_default();
        let loaded = |ini: Option<&str>| {
            reset();
            as_if_loaded(ini);
            (asks(), line())
        };
        // Not at a first start, and not with an ini of this version or a later one.
        for ini in [None, Some("version = 1.0.0\r\nbrake = firm\r\n"), Some("version = 1.0.7\r\nbrake = firm\r\n")] {
            assert_eq!(loaded(ini), (false, String::new()), "{ini:?}");
        }
        for ini in ["version = 0.3.0\r\n", "version = 0.2.7\r\n", "throttle = off\r\n", ""] {
            assert_eq!(loaded(Some(ini)), (true, "asked 0".to_owned()), "{ini}");
        }
        // Nothing to ask while all options have their defaults, except those that would stay anyway.
        (0..CHOICES.len()).for_each(|i| _ = to_default(i));
        assert!(!asks());
        PERSONAL.into_iter().for_each(|i| VALUES[i].store(1, Relaxed));
        assert!(!asks());
        step(KERBS, 1);
        assert!(asks());
        // Settled when the menu is opened with them: a later change does not bring the question up.
        to_default(KERBS);
        assert!(!ask());
        step(KERBS, 1);
        assert_eq!((asks(), line()), (false, String::new()));
        // Three times in all, over restarts and with an ini that has the number of this version by then.
        loaded(Some("version = 0.3.0\r\n"));
        for times in 1..=3 {
            assert!(ask());
            as_if_saved_and_loaded();
            assert_eq!(line(), format!("asked {times}"));
        }
        assert_eq!((ask(), asks(), line().as_str()), (false, false, "asked 3"));
        // Answered: the line has the version, and the ini of an older one with this line is not asked about again.
        let mine = format!("answered {}", env!("CARGO_PKG_VERSION"));
        for new in [false, true] {
            loaded(Some("version = 0.3.0\r\nbrake = firm\r\nhaptics = on\r\ncheck_updates = off\r\nmenu_pad = L2 + Up\r\nswipe_up = key F8\r\npreset_own = haptics_footsteps 100%\r\n"));
            let was = text();
            answer(new);
            assert_eq!((asks(), line(), value(BRAKE), is_on(KERBS)), (false, mine.clone(), if new { CHOICES[BRAKE].default } else { 4 }, new));
            assert_eq!(text().replace(&mine, "asked 0") == was, !new);
            assert_eq!((haptics(), check_updates(), crate::inputs::pad().0.as_str(), swipe_name(Dir::Up).as_str()), (true, false, "L2 + Up", "key F8"));
            assert_eq!(crate::presets::lines().is_empty(), new);
            as_if_saved_and_loaded();
            assert_eq!((asks(), line()), (false, mine.clone()));
        }
        assert_eq!(loaded(Some("version = 0.3.0\r\nnew_defaults = answered 1.0.0\r\n")), (false, "answered 1.0.0".to_owned()));
        // Answered for a version before the defaults changed, or a line that is not valid.
        for other in ["answered 0.9.0", "answered", "asked", "asked many", "yes", ""] {
            assert_eq!(loaded(Some(&format!("version = 0.3.0\r\nnew_defaults = {other}\r\n"))), (true, "asked 0".to_owned()), "{other}");
            if !other.starts_with("answered 0") {
                assert_eq!(loaded(Some(&format!("version = 1.0.0\r\nbrake = firm\r\nnew_defaults = {other}\r\n"))), (false, String::new()), "{other}");
            }
        }
        as_if_loaded(None);
        crate::swipe::forget_own();
        reset();
    }

    /// The first choice is the recommended one; soft.rs has its own numbers.
    #[test]
    fn each_feel_has_its_number() {
        reset();
        assert_eq!((CHOICES[HAPTICS_FEEL].choices[usize::from(value(HAPTICS_FEEL))], crate::haptics::is_new()), ("clear", true));
        for (n, name) in ["soft", "smooth", "detailed", "raw", "clear"].into_iter().enumerate() {
            read(&format!("haptics_feel = {name}\r\n"));
            assert_eq!((haptics_feel(), crate::haptics::is_new()), (n, name == "clear"));
            assert!(text().contains(&format!("\r\nhaptics_feel = {name}\r\n")));
        }
        reset();
    }

    /// New in 0.3.0 and off by default: an update changes nothing, as an older ini has neither of the two.
    #[test]
    fn an_older_ini_leaves_the_haptics_off() {
        let now = || (haptics(), haptics_strength(), needs(HAPTICS_STRENGTH));
        let own = || (0..crate::haptics::KINDS).map(kind_of).chain([HAPTICS_RUMBLE, HAPTICS_RAIN, HAPTICS_SNOW, HAPTICS_CRUNCH, HAPTICS_HANDS, HAPTICS_TORCH, HAPTICS_FISTS, HAPTICS_THROWS, HAPTICS_CALLS, HAPTICS_BINOCULARS, HAPTICS_DETECTOR, HAPTICS_START, HAPTICS_GRASS, HAPTICS_SCENES, HAPTICS_LIGHTER, HAPTICS_HEART, HAPTICS_FLASHBANG, HAPTICS_CLUBS, HAPTICS_HANDBRAKE, HAPTICS_SCRAPING, HAPTICS_ANIMALS, HAPTICS_GYM, HAPTICS_THINGS, HAPTICS_TYRES, HAPTICS_HURT, HAPTICS_STAIRS, HAPTICS_FISHING, HAPTICS_NITRO, HAPTICS_FOOTING, HAPTICS_BICYCLE]).chain(HAPTICS_SHOTS_PISTOLS..=HAPTICS_SHOTS_LAUNCHERS).chain([HAPTICS_PUNCH, HAPTICS_FUEL, HAPTICS_SWELL, HAPTICS_ENGINE_CLOSE]);
        reset();
        step(BRAKE, 1);
        let mine = text();
        let old: String = mine.split_inclusive("\r\n").filter(|l| !l.starts_with("haptics")).collect();
        assert!(!old.contains("\nhaptics") && old.len() < mine.len(), "{old}");
        reset();
        read(&old);
        assert_eq!((now(), text()), ((false, 1.0, Some(HAPTICS)), mine));
        // Haptics on; each strength has the value that its name states, and both are saved.
        step(HAPTICS, 1);
        assert_eq!(now(), (true, 1.0, None));
        for (v, name) in CHOICES[HAPTICS_STRENGTH].choices.iter().enumerate() {
            VALUES[HAPTICS_STRENGTH].store(v as u8, Relaxed);
            assert_eq!(format!("{}%", (haptics_strength() * 100.0).round()), *name);
        }
        let kept = text();
        assert!(kept.contains("\r\nhaptics = on\r\nhaptics_strength = 200%\r\n") && kept.contains("\r\nhaptics_feel = clear\r\n"), "{kept}");
        assert!(own().all(|i| kept.contains(&format!("\r\n{} = {}\r\n", CHOICES[i].key, if matches!(i, HAPTICS_RUMBLE | HAPTICS_WEATHER | HAPTICS_CRUNCH) { "off" } else { "100%" }))), "{:?}", own().map(|i| (CHOICES[i].key, name_of(i, value(i)))).filter(|v| v.1 != "100%").collect::<Vec<_>>());
        // Each kind has its own strength, set by its own option. The rumble and the thunder are off by default.
        let kinds: Vec<f32> = (0..crate::haptics::KINDS).map(|k| if kind_of(k) == HAPTICS_WEATHER { 0.0 } else { KINDS_ARE[k] }).collect();
        assert_eq!((&haptics_kinds()[..], haptics_rumble()), (&kinds[..], 0.0));
        read("haptics_rumble = 100%\r\nhaptics_weather = 100%\r\n");
        assert_eq!((haptics_kinds(), haptics_rumble()), (KINDS_ARE, RUMBLE_IS));
        let whole: Vec<f32> = KINDS_ARE.into_iter().chain([RUMBLE_IS, RAIN_IS, SNOW_IS, CRUNCH_IS, HANDS_ARE]).chain([1.0; crate::haptics::small::SMALL + 24 + crate::haptics::guns::GUNS]).collect();
        assert_eq!((kind_of(crate::haptics::KINDS - 1), HAPTICS_OTHER + 1), (HAPTICS_MENUS, HAPTICS_RUMBLE));
        // Steps on level ground and in snow are off by default, those in puddles and on stairs are not. Each gait has its own
        // strength. The gain is 0 only if none of them is enabled; stairs require the feel "clear".
        let set = |to: &[(usize, u8)]| to.iter().for_each(|&(i, v)| VALUES[i].store(v, Relaxed));
        read("haptics_feel = smooth\r\n");
        assert_eq!((haptics_footsteps(), haptics_gaits(), haptics_in_snow(), haptics_water(), haptics_stairs()), (FOOTSTEPS_ARE, [0.0; 4], 0.0, 1.0, 1.0));
        set(&[(HAPTICS_FOOTSTEPS, 20), (HAPTICS_SPRINT, 40), (HAPTICS_WATER, 0)]);
        assert_eq!((haptics_footsteps(), haptics_gaits()), (FOOTSTEPS_ARE, [1.0, 1.0, 0.0, 2.0]));
        set(&[(HAPTICS_FOOTSTEPS, 0), (HAPTICS_SPRINT, 0)]);
        assert_eq!(haptics_footsteps(), 0.0);
        read("haptics_feel = clear\r\n");
        assert_eq!((haptics_footsteps(), needs(HAPTICS_STAIRS)), (FOOTSTEPS_ARE, None));
        read("haptics_feel = smooth\r\n");
        assert_eq!(needs(HAPTICS_STAIRS), Some(HAPTICS_FEEL));
        // The kinds of guns have strengths of their own only while the switch above them is on.
        assert!(!haptics_each_gun());
        read("haptics_shots_each = on\r\n");
        for (n, i) in own().enumerate() {
            for (v, name) in CHOICES[i].choices.iter().enumerate() {
                VALUES[i].store(v as u8, Relaxed);
                let is = haptics_kinds().into_iter().chain([haptics_rumble(), haptics_rain(), haptics_snow(), haptics_crunch(), haptics_hands()]).chain(haptics_small()).chain([haptics_start(), haptics_grass(), haptics_scenes(), haptics_lighter(), haptics_heart(), haptics_flashbang(), haptics_clubs()]).chain(haptics_fittings().into_iter().skip(3)).chain([haptics_scraping(), haptics_animals(), haptics_gym(), haptics_things(), haptics_tyres(), haptics_hurt(), haptics_stairs(), haptics_fishing(), haptics_nitro(), haptics_footing(), haptics_bicycle()]).chain((0..crate::haptics::guns::GUNS).map(haptics_gun)).chain([haptics_punch(), haptics_fuel(), haptics_swell(), haptics_engine_close()]).nth(n).unwrap();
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
