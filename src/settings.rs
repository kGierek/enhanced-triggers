//! The menu's choices: set by the menu on ViceHook's script thread, read where
//! reports to the pad are made, kept in `EnhancedTriggers.ini`.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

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
const STRENGTHS: &[&str] = &["weak", "medium", "strong"];
const BUZZES: &[&str] = &["off", "light", "normal", "strong"];
const STRENGTH_HELP: &str = "How strong the resistance and clicks are here. Buzzes have their own.";

pub(crate) const STYLE: usize = 0;
pub(crate) const WEAPON_STRENGTH: usize = 1;
pub(crate) const PULL: usize = 2;
pub(crate) const FIRE: usize = 3;
pub(crate) const AIM: usize = 4;
pub(crate) const GRENADE: usize = 5;
pub(crate) const WHEEL: usize = 6;
pub(crate) const GAS: usize = 7;
pub(crate) const BRAKE: usize = 8;
pub(crate) const BUZZ: usize = 9;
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
pub(crate) const LAUNCH: usize = 20;
pub(crate) const SLOW_GAS: usize = 21;
pub(crate) const PEDALS: usize = 22;
pub(crate) const CAR_STRENGTH: usize = 23;
pub(crate) const BIKE_STRENGTH: usize = 24;
pub(crate) const BIKE_BRAKE: usize = 25;
pub(crate) const BIKE_BUZZ: usize = 26;
pub(crate) const BOAT_GAS: usize = 27;
pub(crate) const BOAT_ENGINE: usize = 28;
pub(crate) const BOAT_FREE: usize = 29;
pub(crate) const GYM_STRENGTH: usize = 30;
pub(crate) const GYM: usize = 31;
pub(crate) const KETTLEBELL: usize = 32;
pub(crate) const GYM_BUZZ: usize = 33;
pub(crate) const GYM_HIT: usize = 34;
pub(crate) const GYM_LEGS: usize = 35;
pub(crate) const ROD: usize = 36;
pub(crate) const BITE: usize = 37;
pub(crate) const LINE_CUT: usize = 38;
pub(crate) const LEVERS: usize = 39;
pub(crate) const PLANE_ENGINE: usize = 40;
pub(crate) const AIR_START: usize = 41;
pub(crate) const HELI_UP: usize = 42;
pub(crate) const HELI_DOWN: usize = 43;
pub(crate) const LIMITER: usize = 44;
pub(crate) const LIMITER_AT: usize = 45;
pub(crate) const KICKDOWN: usize = 46;
pub(crate) const BIKE_KICKDOWN: usize = 47;
pub(crate) const REVERSE_NOTCH: usize = 48;
pub(crate) const REVERSE_NOTCH_AT: usize = 49;
pub(crate) const HEAVY_BRAKE: usize = 50;
pub(crate) const BURNOUT: usize = 51;
pub(crate) const AIR_FREE: usize = 52;
pub(crate) const LANDING: usize = 53;
pub(crate) const COUGH: usize = 54;
pub(crate) const LIMIT: usize = 55;
pub(crate) const BIKE_LIMITER: usize = 56;
pub(crate) const BIKE_LIMITER_AT: usize = 57;
pub(crate) const BIKE_LAUNCH: usize = 58;
pub(crate) const BACK_LAUNCH: usize = 59;
pub(crate) const GEAR_SHIFT: usize = 60;
pub(crate) const GEAR_BRAKE: usize = 61;
pub(crate) const REFUEL: usize = 62;
pub(crate) const REFUEL_LEVER: usize = 63;
pub(crate) const BIKE_GEAR_SHIFT: usize = 64;
pub(crate) const BIKE_GEAR_BRAKE: usize = 65;

pub(crate) const CAR_KICK: usize = 66;
pub(crate) const CAR_R2_KICK: usize = 67;
pub(crate) const CAR_L2_KICK: usize = 68;
pub(crate) const BIKE_KICK: usize = 69;
pub(crate) const BIKE_R2_KICK: usize = 70;
pub(crate) const BIKE_L2_KICK: usize = 71;
pub(crate) const RPM_KICK_AT: usize = 72;
pub(crate) const BRAKE_KICK_AT: usize = 73;
pub(crate) const CAR_L2_FREE: usize = 74;
pub(crate) const CAR_R2_FREE: usize = 75;
pub(crate) const BIKE_L2_FREE: usize = 76;
pub(crate) const BIKE_R2_FREE: usize = 77;
pub(crate) const FIRE_RATE_KICK: usize = 78;
pub(crate) const WEAPON_FIRE_PRESET: usize = 79;
pub(crate) const TELEMETRY_GEAR: usize = 80;

const FREE_TRAVEL: &[&str] = &["0%", "10%", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%", "100%"];
const FREE_TRAVEL_HELP: &str = "Share of the trigger's travel left free before resistance or effects start. 0%: from the start.";

pub(crate) const CHOICES: [Choice; 81] = [
    choice("triggers", "Triggers", &["off", "unchanged", "enhanced"], 2,
        "Enhanced: this mod's. Unchanged: as without it. Off: both always free."),
    choice("weapon_strength", "Resistance strength", STRENGTHS, 2, STRENGTH_HELP),
    choice("weapon_pull", "Firing: R2 resistance", &["off", "light", "by weapon", "unchanged"], 2,
        "By weapon: a pistol, a rifle and a shotgun each feel their own way. Unchanged: as the game has it."),
    choice("weapon_fire", "Firing: R2 buzz", &["off", "light", "normal", "strong"], 2, "The shaking of R2 while an automatic weapon fires."),
    choice("weapon_aim", "Aiming: L2 resistance", &["off", "light", "by weapon"], 2, "By weapon: heavier weapons are felt earlier in the pull."),
    choice("grenade_click", "Grenade: R2 click", SWITCH, 1, "A small click at the very end of R2, like a pin pulled."),
    choice("wheel_free", "Free in the weapon wheel", SWITCH, 1, "No resistance while L1 holds the weapon wheel open."),
    choice("throttle", "Car gas: R2 resistance", &["off", "light"], 0, "Off: R2 is free in cars. Light: the lightest the pad can do."),
    choice("brake", "Brake: L2 resistance", &["off", "light", "medium", "firm"], 2, "Grows the further you press, like a pedal."),
    choice("brake_buzz", "Brake at the end: L2 buzz", BUZZES, 2, "L2 buzzes gently once it is pressed all the way."),
    choice("reverse", "Reverse: L2 like the gas", SWITCH, 1, "When L2 drives backwards it feels like the gas, not the brake."),
    choice("menu_size", "Size", &["70%", "80%", "90%", "100%", "110%", "120%", "130%"], 3, "How big this menu is."),
    choice("menu_place", "Place", &["top left", "bottom left", "middle", "top right", "bottom right"], 0, "Where this menu is on the screen."),
    choice("menu_opacity", "Background", &["40%", "60%", "75%", "90%", "100%"], 3, "How solid the menu's background is."),
    choice("menu_colours", "Colours", &["vice city", "sunset", "ocean", "palm", "plain"], 0, "The menu's colours."),
    choice("menu_language", "Language", crate::lang::CODES, 0, "The menu's language. Auto: as Windows."),
    choice("empty_weapon_click", "No ammo: R2 click", SWITCH, 1, "A small click at the very end of R2 when no rounds are left at all. Reloading stays free. Off: free."),
    choice("start_car", "Car start: double click", SWITCH, 1, "L2 and R2: light, with two clicks, like a key in the ignition."),
    choice("start_motorcycle", "Motorcycle start: kick", SWITCH, 1, "L2 and R2: a lever pushed by foot, heavier and heavier, then a click."),
    choice("motorcycle_throttle", "Motorcycle gas: R2 resistance", &["off", "light", "medium"], 1, "The spring of the throttle grip while you ride."),
    choice("hard_start_buzz", "Pulling away hard: R2 buzz", BUZZES, 2, "A car at full gas from a standstill, until it is rolling fast."),
    choice("pull_away_resistance", "Pulling away: light R2 resistance", SWITCH, 0, "The lightest there is, in a car, until it is rolling fast."),
    choice("bicycle_pedals", "Bicycle: light R2 resistance", SWITCH, 1, "The pedals push back a little."),
    choice("car_strength", "Resistance strength", STRENGTHS, 1, STRENGTH_HELP),
    choice("motorcycle_strength", "Resistance strength", STRENGTHS, 2, STRENGTH_HELP),
    choice("motorcycle_brake", "Brake: L2 resistance", &["off", "light", "medium", "firm"], 2, "Grows the further you press, like a pedal."),
    choice("motorcycle_brake_buzz", "Brake at the end: L2 buzz", BUZZES, 2, "L2 buzzes gently once it is pressed all the way."),
    choice("boat_throttle", "Throttle lever: R2 resistance", &["off", "light", "medium"], 1, "The spring of the throttle lever."),
    choice("boat_engine_buzz", "Engine: R2 buzz", BUZZES, 2, "The engine at full throttle, until the boat is fast."),
    choice("boat_no_brake", "No brake: L2 free", SWITCH, 1, "A boat has no brake. Off: L2 as in a car."),
    choice("gym_strength", "Resistance strength", &["light weight baby", "medium", "yeah buddy"], 2, STRENGTH_HELP),
    choice("gym_weights", "Weights: L2 and R2", &["off", "unchanged", "growing"], 2, "Growing: the slower the weight goes up, the harder the next one."),
    choice("gym_kettlebell", "Kettlebell: L2 and R2", SWITCH, 1, "The game itself gives nothing here."),
    choice("gym_struggle_buzz", "Too heavy: L2 and R2 buzz", BUZZES, 2, "While your character can hardly get the weight up."),
    choice("gym_hit_jolt", "Hit by the bar: jolt", BUZZES, 2, "When you let a weight down too fast."),
    choice("gym_leg_jolt", "Leg machines: short jolt", SWITCH, 1, "When you let go of a leg extension and the weight falls back."),
    choice("fishing_rod", "Rod: L2 and R2 resistance", SWITCH, 1, "L2 holds the rod, R2 gets heavier the further you pull back."),
    choice("fishing_bite", "Bite: jolt", BUZZES, 2, "A light tremble: too early. A strong jolt: press R2."),
    choice("fishing_line_cut", "Cutting the line: two snips", SWITCH, 1, "When you cut the line with circle."),
    choice("plane_levers", "Plane: L2 and R2 resistance", &["off", "light", "medium"], 1, "R2 pushes the throttle forward, L2 back."),
    choice("plane_engine_buzz", "Take-off: R2 buzz", BUZZES, 2, "The engine at full throttle, until the plane is fast."),
    choice("plane_start", "Engine start: R2", SWITCH, 1, "Plane: a lever pushed forward. Helicopter: a switch that clicks."),
    choice("helicopter_up", "Helicopter: R2 resistance", &["off", "light", "medium", "firm"], 2, "The lever at the seat, pulled up to climb."),
    choice("helicopter_down", "Helicopter: L2 resistance", &["off", "light", "medium", "firm"], 2, "The same lever, let down to sink."),
    choice("speed_limiter", "Speed limiter: R2 notch", &["off", "on", "firm"], 0, "A bump in R2's pull, where you choose below. In VODKA builds with the PS5 limiter, R2 held there keeps the speed limit. Requested by Negpa."),
    choice("speed_limiter_at", "Speed limiter: notch at", &["30%", "40%", "50%", "60%", "70%", "80%", "90%"], 4, "Where the notch is in R2's pull. 70%: as on the PS5."),
    choice("kickdown_click", "Speed limiter: kickdown tap", &["off", "light", "strong"], 0, "A short tap when R2 is pushed past the notch, and the car lets go of the limit."),
    choice("motorcycle_kickdown", "Kickdown tap", &["with the limiter", "off", "light", "strong"], 1, "A short tap when R2 passes the notch, or reaches full gas without one. With the limiter: light, only while the notch is on."),
    choice("reverse_notch", "Reversing: L2 notch", &["as R2", "off", "weak", "firm"], 0, "While L2 drives backwards, a notch like R2's. As R2: as strong as the speed limiter's, or none."),
    choice("reverse_notch_at", "Reversing: L2 notch at", &["as R2", "30%", "40%", "50%", "60%", "70%", "80%", "90%"], 0, "Where L2's notch is. As R2: where the speed limiter's notch is."),
    choice("heavy_brake", "Trucks and buses: brake", &["as a car", "firmer", "much firmer"], 1, "Trucks, buses, construction, fire and army vehicles brake heavier on L2."),
    choice("burnout_buzz", "Burnout: R2 buzz", BUZZES, 2, "R2 shakes while the wheels spin in place, the harder the further it is pulled."),
    choice("air_free", "In the air: L2 and R2 free", SWITCH, 1, "After a jump the wheels turn free: no resistance until they touch down."),
    choice("landing_jolt", "Landing: jolt", BUZZES, 2, "A short thump in both triggers when the vehicle comes down from a jump."),
    choice("damaged_engine", "Damaged engine: R2 coughs", &["off", "rarely", "normally", "often"], 0, "Below half its health the engine coughs on the gas, more often the worse it is."),
    choice("top_speed_buzz", "Top speed: R2 buzz", &["off", "short", "constant"], 0, "At full gas, when the speed rises no more. Short: once, until you let off the gas."),
    choice("motorcycle_limiter", "Speed limiter: R2 notch", &["as cars", "off", "weak", "firm"], 0, "The speed limiter's notch on the throttle grip, where it is for cars. As cars: as the Cars page has it."),
    choice("motorcycle_limiter_at", "Speed limiter: notch at", &["as cars", "30%", "40%", "50%", "60%", "70%", "80%", "90%"], 0, "Where the notch is on the grip. As cars: where the Cars page has it."),
    choice("motorcycle_hard_start_buzz", "Pulling away hard: R2 buzz", BUZZES, 2, "A fast motorcycle at full gas from a standstill, until it is rolling fast."),
    choice("hard_start_back_buzz", "Pulling away hard backwards: L2 buzz", BUZZES, 2, "A fast car at full L2 from a standstill, reversing."),
    choice("gear_shift", "Gear change: on the gas", BUZZES, 1, "A gear change on the gas: R2 lets go, snaps back and buzzes, like a shift lever's gate."),
    choice("gear_shift_braking", "Gear change: while braking", BUZZES, 0, "A gear change while you brake: the same click on L2."),
    choice("refuel_buzz", "Refuelling: fuel flow buzz", &["off", "normal", "strong"], 1, "At the pump, R2 buzzes as the petrol flows while you hold it. A full tank shuts off with a knock."),
    choice("refuel_lever", "Refuelling: lever resistance instead", &["off", "light", "medium", "firm"], 0, "Instead of the fuel flow buzz, R2 pushes back like the nozzle's lever: felt as you press it, not as the petrol flows. A trigger can do one or the other, not both."),
    choice("motorcycle_gear_shift", "Gear change: on the gas", BUZZES, 1, "A motorcycle's gear change on the gas: the throttle lets go for a moment and snaps back, like a quickshifter's cut."),
    choice("motorcycle_gear_shift_braking", "Gear change: while braking", BUZZES, 0, "A motorcycle's gear change while you brake: the same on L2."),
    choice("car_kick_preset", "Car L2/R2 kick preset", &["modified", "author"], 0, "Modified: my rev-limiter and deceleration kicks. Author: the original speed and L2-travel kicks."),
    choice("car_r2_kick_strength", "Car R2 kick strength", BUZZES, 2, "Strength of my rev-limiter kick on R2 in cars. Off: none."),
    choice("car_l2_kick_strength", "Car L2 kick strength", BUZZES, 2, "Strength of my brake kick on L2 in cars. Off: none."),
    choice("bike_kick_preset", "Motorcycle L2/R2 kick preset", &["modified", "author"], 0, "Modified: my rev-limiter and deceleration kicks. Author: the original speed and L2-travel kicks."),
    choice("bike_r2_kick_strength", "Motorcycle R2 kick strength", BUZZES, 2, "Strength of my rev-limiter kick on R2 on motorcycles. Off: none."),
    choice("bike_l2_kick_strength", "Motorcycle L2 kick strength", BUZZES, 2, "Strength of my brake kick on L2 on motorcycles. Off: none."),
    choice("rpm_kick_at", "R2 kick: RPM threshold", &["50%", "55%", "60%", "65%", "70%", "75%", "80%", "85%", "90%", "95%", "100%"], 9, "From this share of the redline, the modified R2 kick watches for the rev limiter's drop and rise."),
    choice("brake_kick_at", "L2 brake kick: travel threshold", &["50%", "55%", "60%", "65%", "70%", "75%", "80%", "85%", "90%", "95%", "100%"], 8, "From this share of L2's travel, the modified brake kick can come on when the slowdown is hard enough."),
    choice("car_l2_free_travel", "Car L2: free travel", FREE_TRAVEL, 0, FREE_TRAVEL_HELP),
    choice("car_r2_free_travel", "Car R2: free travel", FREE_TRAVEL, 0, FREE_TRAVEL_HELP),
    choice("bike_l2_free_travel", "Motorcycle L2: free travel", FREE_TRAVEL, 0, FREE_TRAVEL_HELP),
    choice("bike_r2_free_travel", "Motorcycle R2: free travel", FREE_TRAVEL, 0, FREE_TRAVEL_HELP),
    choice("fire_rate_kick", "Fire rate: dynamic R2 kick", SWITCH, 0,
        "Full-auto weapons use their measured fire rate for R2's buzz; semi-auto weapons kick once per shot."),
    choice("weapon_fire_preset", "Per-weapon firing feedback", SWITCH, 1,
        "Full-auto weapons use their own preset frequency (from measured rates) instead of the weapon-group preset."),
    choice("telemetry_gear", "Gear reading: our telemetry", SWITCH, 1,
        "Use our engine telemetry for gear-change feedback instead of the author's gear lookup."),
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

/// Back to its default: whether anything changed, and whether that turned another off.
pub(crate) fn to_default(i: usize) -> (bool, bool) {
    let changed = VALUES[i].swap(CHOICES[i].default, Relaxed) != CHOICES[i].default;
    let off = one_at_the_pump(i);
    (changed || off, off)
}

/// The fuel flow's buzz and the lever's resistance: R2 plays one or the other, so
/// turning one on turns the other off (his wish, 0.1.111). Whether it did.
fn one_at_the_pump(i: usize) -> bool {
    let other = match i {
        REFUEL => REFUEL_LEVER,
        REFUEL_LEVER => REFUEL,
        _ => return false,
    };
    value(i) != 0 && VALUES[other].swap(0, Relaxed) != 0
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

/// One choice on; whether that turned another off (see `one_at_the_pump`).
pub(crate) fn step(i: usize, by: i32) -> bool {
    let n = CHOICES[i].choices.len() as i32;
    VALUES[i].store((i32::from(value(i)) + by).rem_euclid(n) as u8, Relaxed);
    one_at_the_pump(i)
}

// ---- What the triggers read ------------------------------------------------

/// The chosen share of the redline where the modified R2 kick watches for the
/// rev limiter: 50 to 100 in steps of 5.
pub(crate) fn rpm_kick_percent() -> f32 {
    50.0 + 5.0 * f32::from(value(RPM_KICK_AT))
}

/// The L2 travel where the modified brake kick may come on: 50 to 100 in
/// steps of 5, as the raw travel (0 to 255).
pub(crate) fn brake_kick_pull() -> u8 {
    let pct = 50.0 + 5.0 * f32::from(value(BRAKE_KICK_AT));
    (pct * 2.55).round() as u8
}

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
        weapons: value(PULL),
        bursts: value(FIRE),
        aim: value(AIM),
        strength: [strength(WEAPON_STRENGTH), strength(CAR_STRENGTH), strength(BIKE_STRENGTH)],
        brake: value(BRAKE),
        bike_brake: value(BIKE_BRAKE),
        throttle: value(GAS),
        brake_buzz: value(BUZZ),
        bike_brake_buzz: value(BIKE_BUZZ),
        throw_click: on(GRENADE),
        wheel_free: on(WHEEL),
        reverse: on(REVERSE),
        empty_click: value(EMPTY) != 0,
        start_car: on(START_CAR),
        start_bike: on(START_BIKE),
        bike_throttle: value(GRIP),
        launch: value(LAUNCH),
        slow_throttle: on(SLOW_GAS),
        pedals: on(PEDALS),
        boat_throttle: value(BOAT_GAS),
        boat_engine: value(BOAT_ENGINE),
        boat_free: on(BOAT_FREE),
        gym: value(GYM),
        kettlebell: on(KETTLEBELL),
        gym_strength: strength(GYM_STRENGTH),
        gym_buzz: value(GYM_BUZZ),
        gym_hit: value(GYM_HIT),
        gym_legs: on(GYM_LEGS),
        rod: on(ROD),
        bite: value(BITE),
        line_cut: on(LINE_CUT),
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
        bike_launch: value(BIKE_LAUNCH),
        back_launch: value(BACK_LAUNCH),
        gear_shift: value(GEAR_SHIFT),
        gear_brake: value(GEAR_BRAKE),
        // No light: he could not feel it at all (0.1.114).
        refuel: [0, 2, 3][usize::from(value(REFUEL)).min(2)],
        refuel_lever: value(REFUEL_LEVER),
        bike_gear_shift: value(BIKE_GEAR_SHIFT),
        bike_gear_brake: value(BIKE_GEAR_BRAKE),
        bike_zone: match value(BIKE_LIMITER_AT) { 0 => 3 + value(LIMITER_AT), n => 2 + n },
        limit: value(LIMIT),
        car_kick_mine: value(CAR_KICK) == 0,
        bike_kick_mine: value(BIKE_KICK) == 0,
        car_r2_kick: value(CAR_R2_KICK),
        car_l2_kick: value(CAR_L2_KICK),
        bike_r2_kick: value(BIKE_R2_KICK),
        bike_l2_kick: value(BIKE_L2_KICK),
        car_l2_free: value(CAR_L2_FREE) * 10,
        car_r2_free: value(CAR_R2_FREE) * 10,
        bike_l2_free: value(BIKE_L2_FREE) * 10,
        bike_r2_free: value(BIKE_R2_FREE) * 10,
        fire_rate_kick: on(FIRE_RATE_KICK),
        weapon_fire_preset: on(WEAPON_FIRE_PRESET),
        telemetry_gear: on(TELEMETRY_GEAR),
    }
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
; menu_language: auto (as Windows), en, es, pt-BR, fr, de, it, pl, cs, hu, uk, ru, tr, ar, zh-CN, ja, ko, hi.
";

/// The text of the file for what is chosen now.
fn text() -> String {
    let mut out = HEAD.replace('\n', "\r\n");
    out.push_str(&format!("menu_key = {}\r\nmenu_pad = {}\r\n\r\n", crate::inputs::key().0, crate::inputs::pad().0));
    for (i, c) in CHOICES.iter().enumerate() {
        out.push_str(&format!("{} = {}\r\n", c.key, c.choices[usize::from(value(i))]));
    }
    out
}

/// Takes over what `text` chooses; anything unknown is left at its default.
fn read(text: &str) {
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with([';', '#'])) {
        let Some((key, val)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else { continue };
        if key == "menu_key" || key == "menu_pad" {
            let ok = if key == "menu_key" { crate::inputs::set_key(val) } else { crate::inputs::set_pad(val) };
            if !ok {
                tracing::warn!("settings: {key} = {val} is not known; kept the default");
            }
            continue;
        }
        // As older versions called them.
        let val = match (key, val) {
            ("gym_strength", "weak") => "light weight baby",
            ("gym_strength", "strong") => "yeah buddy",
            // Up to 0.2.1 it had a weak click too, felt as the same.
            ("empty_weapon_click", "weak") => "on",
            _ => val,
        };
        if let Some(i) = CHOICES.iter().position(|c| c.key == key)
            && let Some(v) = CHOICES[i].choices.iter().position(|&c| c == val)
        {
            VALUES[i].store(v as u8, Relaxed);
        }
    }
    // A file from before 0.1.111 may have both: the lever is what played.
    if one_at_the_pump(REFUEL_LEVER) {
        tracing::info!("settings: refuel_buzz and refuel_lever were both on; R2 plays one, so the buzz is off");
    }
}

/// Reads `path`.
pub(crate) fn load(path: PathBuf) {
    match std::fs::read(&path) {
        Ok(bytes) => read(&String::from_utf8_lossy(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("settings: {} not read: {e}", path.display()),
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
        assert!(step(REFUEL_LEVER, 1), "the lever on turns the buzz off");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 1));
        assert!(!step(REFUEL_LEVER, 1), "already off");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 2));
        assert!(step(REFUEL, 1), "the buzz on turns the lever off");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (1, 0));
        assert_eq!(options().refuel, 2, "normal, the first step on: no light");
        step(REFUEL, 1);
        assert_eq!(options().refuel, 3, "strong");
        step(REFUEL, -1);
        assert!(!step(REFUEL, -1), "off: nothing else changes");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 0));
        step(REFUEL_LEVER, 1);
        assert_eq!(to_default(REFUEL), (true, true), "the buzz's default is on");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (1, 0));
        read("refuel_buzz = light\n");
        assert_eq!(value(REFUEL), 1, "light is gone: an old file's light is the default");
        read("refuel_buzz = normal\nrefuel_lever = light\n");
        assert_eq!((value(REFUEL), value(REFUEL_LEVER)), (0, 1), "both in an old file: the lever, as it played");
        assert_eq!(options().refuel, 0);
        to_default(REFUEL);
        to_default(REFUEL_LEVER);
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
        assert_eq!(options().reverse_notch, 1, "weak");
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
        assert!(options() == Options::default() && text().contains("gym_strength = yeah buddy\r\n"));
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
        for (i, c) in CHOICES.iter().enumerate() {
            assert!(usize::from(value(i)) < c.choices.len());
        }
    }
}
