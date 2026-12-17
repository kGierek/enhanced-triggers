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

pub(crate) const CHOICES: [Choice; 44] = [
    choice("triggers", "Triggers", &["off", "unchanged", "enhanced"], 2,
        "Enhanced: this mod's. Unchanged: as without it. Off: both always free."),
    choice("weapon_strength", "Resistance strength", STRENGTHS, 2, STRENGTH_HELP),
    choice("weapon_pull", "Firing: R2 resistance", &["off", "light", "by weapon"], 2,
        "By weapon: a pistol, a rifle and a shotgun each feel their own way."),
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
    choice("empty_weapon_click", "No ammo: R2 click", &["off", "weak", "on"], 2, "A small click at the very end of R2 when empty or loading. Off: free."),
    choice("start_car", "Car start: double click", SWITCH, 1, "L2 and R2: light, with two clicks, like a key in the ignition."),
    choice("start_motorcycle", "Motorcycle start: kick", SWITCH, 1, "L2 and R2: a lever pushed by foot, heavier and heavier, then a click."),
    choice("motorcycle_throttle", "Motorcycle gas: R2 resistance", &["off", "light", "medium"], 1, "The spring of the throttle grip while you ride."),
    choice("hard_start_buzz", "Pulling away hard: R2 buzz", BUZZES, 2, "A car at full gas from a standstill, until it is rolling fast."),
    choice("pull_away_resistance", "Pulling away: light R2 resistance", SWITCH, 0, "The lightest there is, in a car, until it is rolling fast."),
    choice("bicycle_pedals", "Bicycle: light R2 resistance", SWITCH, 1, "The pedals push back a little."),
    choice("car_strength", "Resistance strength", STRENGTHS, 2, STRENGTH_HELP),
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

/// Back to the default; whether that changed it.
pub(crate) fn to_default(i: usize) -> bool {
    VALUES[i].swap(CHOICES[i].default, Relaxed) != CHOICES[i].default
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

pub(crate) fn step(i: usize, by: i32) {
    let n = CHOICES[i].choices.len() as i32;
    VALUES[i].store((i32::from(value(i)) + by).rem_euclid(n) as u8, Relaxed);
}

// ---- What the triggers read ------------------------------------------------

pub(crate) fn style() -> Style {
    [Style::Off, Style::Game, Style::Enhanced][usize::from(value(STYLE)).min(2)]
}

fn strength(i: usize) -> Intensity {
    [Intensity::Weak, Intensity::Medium, Intensity::Strong][usize::from(value(i)).min(2)]
}

pub(crate) fn options() -> Options {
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
        empty_click: value(EMPTY),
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
; menu_language: auto (as Windows), en, es, pt-BR, fr, de, it, pl.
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
        // As 0.1.51 and before called them.
        let val = match (key, val) {
            ("gym_strength", "weak") => "light weight baby",
            ("gym_strength", "strong") => "yeah buddy",
            _ => val,
        };
        if let Some(i) = CHOICES.iter().position(|c| c.key == key)
            && let Some(v) = CHOICES[i].choices.iter().position(|&c| c == val)
        {
            VALUES[i].store(v as u8, Relaxed);
        }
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
