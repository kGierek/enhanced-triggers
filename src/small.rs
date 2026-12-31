//! Script side of the small events, polled once per frame:
//!
//! - the light of a flashlight or of a gun,
//! - thrown objects: when they leave the hand, break or hit something, and when they are picked up again,
//! - objects that other peds drop (falls.rs),
//! - the target of a punch or a kick (fists.rs),
//! - binoculars, cameras and the scopes of guns (looks.rs),
//! - an aimed gun in slow motion (focus.rs),
//! - the phone (phone.rs).
//!
//! haptics/small.rs generates the haptics. No native is called for an effect that is switched off.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::cost::part;
use crate::haptics::feet::Ground;
use crate::haptics::small::{BLADE, Does, GRENADES, Into, SMALL, THINGS, does, does_since, hush};
use crate::trigger::group;
use crate::vh::Api;

/// IS_FLASH_LIGHT_ON (ped) -> bool: whether the item in hand emits light. Used for the flashlight, whose switch state
/// is "on" before it has been drawn. The light of a gun also depends on aiming, so its switch state is read instead:
/// GET_CURRENT_PED_WEAPON_ENTITY_INDEX (ped, 0: in hand) -> entity; _IS_FLASHLIGHT_ON_WEAPON_OBJECT (entity) -> bool.
const SHINES: u64 = 0x338B_A50A_44ED_0EE7;
pub(crate) const IN_HAND: u64 = 0x650F_4A03_C4C6_F56C;
const SWITCHED: u64 = 0x0EDA_F24C_4F42_011D;
/// Weapon hash of the flashlight, and the weapon group of items that are only held.
pub(crate) const FLASHLIGHT: u32 = 0xEBA4_BBDE;
const HELD: u32 = 0xC715_F939;

/// The item in the player's hand: the player's ped, the weapon hash, whether it is a flashlight, otherwise the weapon's
/// entity if it can have a light, and whether the light is on.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Holds {
    player: [u64; 2],
    weapon: u32,
    flashlight: bool,
    of: [u64; 2],
    on: bool,
}

/// Change of a light.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Light {
    Goes(bool),
    /// The flashlight is drawn, with its light still off; and it is put away.
    Taken,
    Away,
}
use Light::*;

struct Torch {
    holds: Holds,
    /// Time at which this item was drawn (ms).
    since: u64,
}
/// Time after drawing a gun during which the title restores the previous state of its light (ms). Changes within it do
/// not count as switching.
const SETTLES: u64 = 300;
/// Time for which the title's handling haptics are muted after the flashlight is drawn and after it is put away (s).
/// The title's haptics for it start up to 0.3 s and 0.5 s after the event.
const TAKES: f32 = 1.2;
const PUTS: f32 = 0.9;

impl Torch {
    const NEW: Self = Self { holds: Holds { player: [0; 2], weapon: 0, flashlight: false, of: [0; 2], on: false }, since: 0 };

    /// Updates the item in hand at `at` (ms) and returns the change of its light.
    fn step(&mut self, at: u64, holds: Holds) -> Option<Light> {
        let was = std::mem::replace(&mut self.holds, holds);
        if holds.player != was.player || (holds.weapon, holds.of) != (was.weapon, was.of) {
            self.since = at;
        }
        match (was.flashlight, holds.flashlight) {
            // Character switch: the state of the other character is taken over without an event.
            _ if holds.player != was.player => None,
            (true, false) => Some(Away),
            (false, true) if !holds.on => Some(Taken),
            (_, true) => (holds.on && !was.flashlight || holds.on != was.on).then_some(Goes(holds.on)),
            // The light of a gun, or no light.
            _ => (holds.on != was.on && at.saturating_sub(self.since) >= SETTLES).then_some(Goes(holds.on)),
        }
    }
}

/// _GET_PROJECTILE_LAUNCHED_BY_PED (ped) -> entity that left the ped's hand or gun in the last frame;
/// DOES_ENTITY_EXIST; GET_ENTITY_COORDS (entity, 1).
const LAUNCHED: u64 = 0x45C3_1B9F_8782_A497;
const EXISTS: u64 = 0xD1F0_E988_2BD4_2914;
const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;

type Place = [f32; 3];

fn far(a: Place, b: Place) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

/// The object thrown last.
struct Thrown {
    of: [u64; 2],
    /// Whether it is tracked and since when, when and where it was seen last (s), and its recent top speed (m/s). An
    /// object that breaks is stationary for one frame before it disappears, so its current speed is not sufficient.
    flies: bool,
    since: f64,
    seen: f64,
    place: Place,
    fast: f32,
    /// A blade is tracked until it hits something: its speeds in the last two intervals, the newest first (m/s), its
    /// direction of flight (unit vector), and whether the impact has been detected.
    blade: bool,
    paces: [f32; 2],
    way: Place,
    hit: bool,
    /// Whether it is back in the player's hand, and the entity that the title last reported as launched.
    again: bool,
    says: [u64; 2],
}
/// An object that disappears at more than this speed (m/s) has broken on impact. A grenade is at rest or rolls when it
/// explodes.
const BREAKS: f32 = 4.0;
/// Time constant with which the recent top speed decays (s).
const FORGETS: f32 = 0.15;
/// Maximum tracking time (s).
const LONGEST: f64 = 5.0;
/// Impact of a blade: minimum flight speed (m/s), and the share of it below which the speed must drop. The surface is
/// searched along the path, from `BEFORE` ahead of its start to `BEYOND` past its end (m).
const FLEW: f32 = 5.0;
const STOPS: f32 = 0.4;
const BEFORE: f32 = 0.3;
const BEYOND: f32 = 0.7;
/// Minimum time until a thrown object can be back in the hand (s), and the distance from the player above which it is
/// no longer in the hand (m).
const BACK: f64 = 0.4;
const REACHES: f32 = 1.3;

/// Result of the tracking.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Became {
    /// It has just left the hand.
    Leaves,
    /// It has broken at this position.
    Breaks(Place),
    /// It has hit something on the path between these two positions, this many seconds ago.
    Hits(Place, Place, f32),
    /// It has disappeared at low speed or after its impact, or the maximum tracking time is over.
    Over,
}

impl Thrown {
    const NEW: Self = Self { of: [0; 2], flies: false, since: 0.0, seen: 0.0, place: [f32::NAN; 3], fast: 0.0, blade: false, paces: [0.0; 2], way: [0.0; 3], hit: false, again: false, says: [0; 2] };

    /// Whether the thrown object is back in the player's hand. `hand`: the entity in the hand.
    fn taken(&mut self, at: f64, hand: [u64; 2]) -> bool {
        let is = hand != [0; 2] && hand == self.of && !self.again && at - self.since > BACK;
        if is {
            (self.again, self.flies) = (true, false);
        }
        is
    }

    /// Whether an object that was picked up has left the hand again; the title reports it as the same entity. `empty`:
    /// the hand is empty, but was not a moment ago; `away`: distance of an entity from the player, if it exists.
    fn leaves(&self, new: [u64; 2], empty: bool, away: impl Fn([u64; 2]) -> Option<f32>) -> bool {
        self.again && empty && (new == self.of && self.says != self.of || away(self.of).is_some_and(|away| away > REACHES))
    }

    /// One frame, at `at` (s). `new`: entity that left the hand in the last frame (0: none); `place`: position of an
    /// entity, if it exists.
    fn step(&mut self, at: f64, new: [u64; 2], place: impl Fn([u64; 2]) -> Option<Place>) -> Option<Became> {
        if new != [0; 2] && new != self.of {
            *self = Self { of: new, flies: true, since: at, seen: at, place: place(new).unwrap_or([f32::NAN; 3]), ..Self::NEW };
            return Some(Became::Leaves);
        }
        if !self.flies {
            return None;
        }
        if let Some(now) = place(self.of) {
            let took = (at - self.seen) as f32;
            if took > 0.0 {
                let (from, pace) = (self.place, far(now, self.place) / took);
                (self.fast, self.seen, self.place) = (pace.max(self.fast * (-took / FORGETS).exp()), at, now);
                if let Some(hits) = self.flight(from, pace, took) {
                    return Some(hits);
                }
            }
            self.flies = at - self.since < LONGEST;
            return (!self.flies).then_some(Became::Over);
        }
        self.flies = false;
        Some(if self.fast <= BREAKS || self.hit {
            Became::Over
        } else if self.blade {
            // The title may replace the entity when the blade sticks in something.
            self.hits(self.place, 0.0)
        } else {
            Became::Breaks(self.place)
        })
    }

    /// A blade has moved from `from` to its current position within `took` seconds, at `pace` (m/s).
    fn flight(&mut self, from: Place, pace: f32, took: f32) -> Option<Became> {
        let [last, before] = self.paces;
        self.paces = [pace, last];
        if pace > FLEW {
            self.way = std::array::from_fn(|i| (self.place[i] - from[i]) / (pace * took));
        }
        let flew = last.max(before);
        // If it was already slower in the previous interval, the impact was one interval ago.
        (self.blade && !self.hit && flew > FLEW && pace < STOPS * flew).then(|| self.hits(from, if last < 0.95 * before { took } else { 0.0 }))
    }

    /// Registers the impact on the path from `from` to the current position.
    fn hits(&mut self, from: Place, ago: f32) -> Became {
        self.hit = true;
        let on = |at: Place, by: f32| std::array::from_fn(|i| at[i] + by * self.way[i]);
        Became::Hits(on(from, -BEFORE), on(self.place, BEYOND), ago)
    }
}

/// The item held last, and the object thrown last.
struct Throws {
    /// Its hash, its weapon group, and when it was last in hand (s).
    weapon: u32,
    group: u32,
    held: f64,
    thrown: Thrown,
    /// Hash of the object in flight.
    threw: u32,
    /// Hashes of the objects thrown so far. Their index identifies them for haptics/small.rs, as the title has haptics
    /// for the throw of some objects only.
    things: [u32; THINGS],
}
/// Hash of the grenade.
const GRENADE: u32 = 0xC24E_18BF;
/// An object that leaves the hand within this time after an item was held is that item (s).
const JUST: f64 = 0.7;

impl Throws {
    const NEW: Self = {
        let mut things = [0; THINGS];
        things[GRENADES as usize] = GRENADE;
        Self { weapon: 0, group: 0, held: -9.0, thrown: Thrown::NEW, threw: 0, things }
    };

    /// Updates the item in hand at `at` (s; 0: none).
    fn holds(&mut self, at: f64, weapon: u32, group: u32) {
        if weapon != 0 {
            (self.weapon, self.group, self.held) = (weapon, group, at);
        } else if at - self.held > JUST {
            (self.weapon, self.group) = (0, 0);
        }
    }

    /// Whether the item is a melee weapon, such as a knife or a hatchet.
    fn blade(&self) -> bool {
        self.group == group::MELEE
    }

    /// Whether an object launched now is thrown by hand, not fired.
    fn by_hand(&self, driving: bool) -> bool {
        matches!(self.group, group::THROWN | group::MELEE) || self.weapon == 0 && !driving
    }

    /// Index of the object in `things`, always the same for one hash. The last index is for objects without a weapon
    /// hash.
    fn which(&mut self) -> u8 {
        let last = THINGS - 1;
        if self.weapon == 0 {
            return last as u8;
        }
        let is = self.things[..last].iter().position(|t| *t == self.weapon || *t == 0).unwrap_or(last - 1);
        self.things[is] = self.weapon;
        is as u8
    }
}

fn locked<T>(of: &'static Mutex<T>) -> MutexGuard<'static, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// Distance from the player up to which the impact of a blade has its full level, and from which on it has none (m).
const ALL: f32 = 3.0;
const GONE: f32 = 12.0;

/// Material class for the impact of a blade, from the name and the ground class of the title's material.
fn into(met: Option<(&str, Ground)>) -> Into {
    let Some((name, feels)) = met else { return Into::Hard };
    match feels {
        _ if name.starts_with("ped_") || ["pelt_fur", "meat_dried", "meat_fresh"].contains(&name) => Into::Body,
        Ground::Wood => Into::Wood,
        Ground::Stone | Ground::Metal | Ground::Ice => Into::Hard,
        _ => Into::Ground,
    }
}

fn throws(api: &Api, player: [u64; 2]) {
    static THROWS: Mutex<Throws> = Mutex::new(Throws::NEW);
    static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);
    if ![LAUNCHED, EXISTS, COORDS].iter().all(|&id| api.has(id)) {
        return;
    }
    let (mut t, at) = (locked(&THROWS), BEGAN.elapsed().as_secs_f64());
    let weapon = crate::title::gun().0;
    t.holds(at, weapon, crate::title::group());
    // A vector is returned as x and y in the first cell and z in the second one.
    let place = |of: [u64; 2]| {
        let there = api.ask(EXISTS, &of)[0] & 0xFF != 0;
        there.then(|| api.ask(COORDS, &[of[0], of[1], 1])).map(|[xy, z]| [xy as u32, (xy >> 32) as u32, z as u32].map(f32::from_bits))
    };
    let from_player = |at: Place| place(player).map_or(f32::NAN, |player| far(player, at));
    // A thrown blade is picked up: the title puts the same entity into the hand.
    if weapon != 0 && t.blade() && t.thrown.of != [0; 2] && api.has(IN_HAND) {
        let hand = api.ask(IN_HAND, &[player[0], player[1], 0]);
        if t.thrown.taken(at, hand) {
            does(Does::Takes);
            tell(format_args!("{weapon:#010x} is in the hand again, {:.1} s after it was thrown", at - t.thrown.since));
        }
    }
    // Diagnostic builds also report what is not thrown by hand.
    let by_hand = t.by_hand(crate::title::driving());
    let new = if by_hand || crate::haptics::measure::ON { api.ask(LAUNCHED, &player) } else { [0; 2] };
    let late = at - t.held;
    let again = t.thrown.leaves(new, weapon == 0 && late < JUST, |of| place(of).map(from_player));
    let new = if again { std::mem::take(&mut t.thrown.of) } else { new };
    t.thrown.says = new;
    let Some(became) = t.thrown.step(at, new, place) else { return };
    if became == Became::Leaves {
        t.thrown.says = new;
        t.threw = t.weapon;
        if by_hand {
            t.thrown.blade = t.blade();
            let which = t.which() | if t.thrown.blade { BLADE } else { 0 };
            does_since(Does::Throws(which), if again { late.clamp(0.0, 0.07) as f32 } else { 0.0 });
        } else {
            // Fired from a launcher.
            t.thrown.flies = false;
        }
        return tell(format_args!("{:#010x} ({}) leaves the player{}", t.weapon, crate::title::group_name(t.group), if by_hand { "" } else { ", no throw" }));
    }
    if let Became::Hits(from, to, ago) = became {
        let (away, sees) = (from_player(t.thrown.place), from.iter().chain(&to).all(|x| x.is_finite()));
        let met = if sees { crate::cover::stopped(api, from, to, player, t.thrown.of) } else { None };
        let met = met.and_then(|number| crate::ground::hit(crate::title::base(), number, 0).0);
        let (into, strong) = (into(met), ((GONE - away) / (GONE - ALL)).clamp(0.0, 1.0));
        if strong > 0.0 {
            does_since(Does::Sticks(into, (15.0 * strong).ceil() as u8), ago);
        }
        return tell(format_args!("the thrown object hits {} ({into:?}) after {:.2} s, {away:.1} m from the player, at {:.1} m/s, {:.0} ms ago", met.map_or("?", |m| m.0), at - t.thrown.since, t.thrown.fast, 1000.0 * ago));
    }
    let away = place(player).map_or(f32::NAN, |player| far(player, t.thrown.place));
    let after = at - t.thrown.since;
    if became != Became::Over || place(t.thrown.of).is_none() {
        crate::dazed::gone(t.threw, after, t.thrown.place);
    }
    if crate::haptics::measure::ON {
        tell(format_args!("explosions there, by the title's numbers: {:?}", crate::dazed::around(api, t.thrown.place)));
    }
    if matches!(became, Became::Breaks(_)) && away < 25.0 {
        does(Does::Breaks((away * 10.0) as u8));
    }
    tell(format_args!("the thrown object: {became:?} after {after:.1} s, {away:.1} m from the player, at {:.1} m/s", t.thrown.fast));
}

fn ticks() -> u64 {
    // SAFETY: a plain query.
    unsafe { GetTickCount64() }
}

/// Diagnostic output, limited to 300 lines.
pub(crate) fn tell(what: std::fmt::Arguments) {
    static LINES: AtomicU32 = AtomicU32::new(0);
    if crate::haptics::measure::ON && LINES.fetch_add(1, Relaxed) < 300 {
        tracing::info!("small: {what}");
    }
}

/// Whether flashbangs have to be recognized: for their own effects, or with the effects of a stun gun (`stuns`), as the title
/// reports the player as stunned after both (hurt.rs).
fn flashbangs(stuns: bool) -> bool {
    stuns || crate::haptics::dazed::wanted() || crate::settings::flashbang_light() || crate::magic::dazes()
}

/// Called by the script once per frame.
pub(crate) fn poll(api: &Api) {
    let felt = crate::haptics::plays() && crate::haptics::is_new();
    let shares = if felt { crate::settings::haptics_small() } else { [0.0; SMALL] };
    let smokes = felt && crate::settings::haptics_lighter() > 0.0;
    let animals = felt && crate::settings::haptics_animals() > 0.0;
    let things = felt && crate::settings::haptics_things() > 0.0;
    let hurt = crate::haptics::hurt::wanted() || crate::barrel::wants_hits();
    let stuns = crate::settings::stun_light();
    let focus = crate::focus::wanted();
    // The metal detector is polled separately, as its lamp is also shown without haptics.
    let [light, fists, thrown, phone, looks, _] = shares.map(|s| s > 0.0);
    let menus = crate::haptics::menus::wanted();
    let workshop = crate::haptics::shop::wanted();
    let flashbang = flashbangs(hurt || stuns);
    if shares == [0.0; SMALL] && !flashbang && !smokes && !animals && !menus && !workshop && !things && !hurt && !stuns && !focus || !api.has(PLAYER_PED_ID) || crate::watch::loading(api) {
        crate::focus::rest();
        return crate::fists::rest();
    }
    let player = api.ask(PLAYER_PED_ID, &[]);
    if player == [0; 2] {
        crate::focus::rest();
        return crate::fists::rest();
    }
    if light {
        part("torch", || torch(api, player));
    }
    if thrown || flashbang {
        part("throws", || throws(api, player));
    }
    if thrown || things || hurt {
        part("falls", || crate::falls::poll(api, player, thrown || things));
    }
    if thrown {
        part("topple", || crate::topple::poll(api, player));
    }
    if flashbang {
        part("dazed", || crate::dazed::poll(api, player));
    }
    if workshop {
        part("workshop", || crate::shop::poll(api));
    }
    if phone || menus || things || workshop {
        part("phone", || crate::phone::poll(api, player));
    }
    if looks {
        part("looks", || crate::looks::poll(api, player));
    }
    if smokes {
        part("smoke", || crate::smoke::poll(api, player));
    }
    if animals {
        part("animals", || crate::animals::poll(api, player));
    }
    if things {
        part("break-ins", || crate::breakin::poll(api, player));
        part("items", || crate::items::poll(api, player));
        part("pills", || crate::vial::poll(api, player));
        part("switches", || crate::switches::poll(api, player));
        part("stereo", || crate::stereo::poll(api, player));
    }
    if hurt || stuns {
        part("injuries", || crate::hurt::poll(api, player));
    }
    if focus {
        part("focus", || crate::focus::poll(api, player));
    } else {
        crate::focus::rest();
    }
    if fists {
        part("fists", || crate::fists::poll(api, player));
    } else {
        crate::fists::rest();
    }
}

/// The item in hand and the state of its light.
fn holds(api: &Api, player: [u64; 2], weapon: u32, group: u32) -> Holds {
    /// Hash of an item other than [`FLASHLIGHT`] that has emitted light.
    static OTHER: AtomicU32 = AtomicU32::new(0);
    let mut holds = Holds { player, weapon, flashlight: false, of: [0; 2], on: false };
    if weapon != 0 && group == HELD {
        holds.on = api.has(SHINES) && api.ask(SHINES, &player)[0] & 0xFF != 0;
        if holds.on && weapon != FLASHLIGHT {
            OTHER.store(weapon, Relaxed);
        }
        holds.flashlight = [FLASHLIGHT, OTHER.load(Relaxed)].contains(&weapon);
    } else if weapon != 0 && api.has(IN_HAND) && api.has(SWITCHED) {
        holds.of = api.ask(IN_HAND, &[player[0], player[1], 0]);
        holds.on = holds.of != [0; 2] && api.ask(SWITCHED, &holds.of)[0] & 0xFF != 0;
    }
    holds
}

fn torch(api: &Api, player: [u64; 2]) {
    static TORCH: Mutex<Torch> = Mutex::new(Torch::NEW);
    let mut torch = locked(&TORCH);
    let was = torch.holds;
    let holds = holds(api, player, crate::title::gun().0, crate::title::group());
    let Some(light) = torch.step(ticks(), holds) else {
        // Another weapon is drawn: its handling haptics are not muted.
        if holds.weapon != was.weapon && holds.weapon != 0 {
            hush(0.0);
        }
        if (holds.weapon, holds.of) == (was.weapon, was.of) && holds.on != was.on {
            tell(format_args!("light of {:#010x}: {} -> {}, {} ms after it was drawn: set by the game, no click", holds.weapon, was.on, holds.on, ticks().saturating_sub(torch.since)));
        }
        return;
    };
    match light {
        Goes(on) => {
            if holds.flashlight && was.weapon != holds.weapon {
                hush(TAKES);
            }
            does(Does::Light(on));
        }
        Taken => hush(TAKES),
        Away => {
            hush(if holds.weapon == 0 { PUTS } else { 0.0 });
            does(Does::Stows);
        }
    }
    tell(format_args!("light: {light:?}, weapon {:#010x} -> {:#010x}, flashlight {}, light {} -> {}", was.weapon, holds.weapon, holds.flashlight, was.on, holds.on));
}

#[cfg(test)]
mod tests {
    use super::*;

    const JASON: [u64; 2] = [7, 1];

    /// A stun after a flashbang is none by a stun gun, also with the effects of the flashbang itself switched off.
    #[test]
    fn a_flashbang_is_recognized_for_the_stun_as_well() {
        crate::settings::read_for_tests("flashbang_colour = off\r\nweak_hands = off\r\n");
        assert_eq!((flashbangs(false), flashbangs(true), crate::settings::stun_light()), (false, true, true));
        [crate::settings::FLASHBANG_LIGHT, crate::settings::WEAK_HANDS].into_iter().for_each(|i| _ = crate::settings::to_default(i));
        assert!(flashbangs(false));
    }

    /// The light comes on half a second after the flashlight has been drawn, and is off when it is put away.
    #[test]
    fn the_flashlight_is_switched_on_and_put_away() {
        let has = |weapon: u32, on: bool| Holds { player: JASON, weapon, flashlight: weapon == FLASHLIGHT, of: [0; 2], on };
        let mut torch = Torch::NEW;
        let mut all = |at: &[(u64, u32, bool)]| -> Vec<Option<Light>> { at.iter().map(|&(at, weapon, on)| torch.step(at, has(weapon, on))).collect() };
        assert_eq!(all(&[(0, 0, false), (100, FLASHLIGHT, false), (133, FLASHLIGHT, false), (600, FLASHLIGHT, true), (633, FLASHLIGHT, true)]), [None, Some(Taken), None, Some(Goes(true)), None]);
        // Put away while lit; dark one frame earlier; and switched off beforehand.
        assert_eq!(all(&[(4000, 0, false), (4033, 0, false)]), [Some(Away), None]);
        assert_eq!(all(&[(5000, FLASHLIGHT, true), (6000, FLASHLIGHT, false), (6033, 0, false)]), [Some(Goes(true)), Some(Goes(false)), Some(Away)]);
        // Replaced by a gun; then a switch to the other character.
        assert_eq!(all(&[(7000, FLASHLIGHT, false), (7500, 5, false), (7900, 0, false)]), [Some(Taken), Some(Away), None]);
        assert_eq!(torch.step(8000, Holds { player: [9, 1], ..has(FLASHLIGHT, true) }), None);
        assert_eq!(torch.step(8033, Holds { player: [9, 1], ..has(FLASHLIGHT, false) }), Some(Goes(false)));
    }

    #[test]
    fn the_light_of_a_gun_clicks_when_switched() {
        let has = |of: u64, on: bool| Holds { player: JASON, weapon: 5, flashlight: false, of: [of, 1], on };
        let mut torch = Torch::NEW;
        // A gun whose light is off when drawn and then restored by the title; a gun whose light is already on.
        let mut all = |at: &[(u64, u64, bool)]| -> Vec<Option<Light>> { at.iter().map(|&(at, of, on)| torch.step(at, has(of, on))).collect() };
        assert_eq!(all(&[(100, 7, false), (200, 7, true), (900, 7, true)]), [None; 3]);
        assert_eq!(all(&[(1000, 7, false), (1016, 7, false), (1032, 7, true), (1200, 7, true), (1216, 7, false)]), [Some(Goes(false)), None, Some(Goes(true)), None, Some(Goes(false))]);
        assert_eq!(all(&[(1300, 9, true), (1700, 9, true), (5000, 7, false), (5400, 7, false)]), [None; 4], "another one in the hand is no switch");
        assert_eq!(all(&[(5416, 7, true)]), [Some(Goes(true))]);
    }

    /// The natives called: the emitted light for the flashlight, the switch state for a gun, none for an empty hand.
    #[test]
    fn the_light_of_the_held_item_is_read() {
        const GUN: u32 = 0xA0F6_D6A7;
        let api = crate::vh::fake::game(Box::new(|id, cells| match (id, cells) {
            (SHINES, [7, _]) => Some([cells[1], 0]),
            (IN_HAND, [7, 1, 0]) => Some([8, 1]),
            (SWITCHED, [8, 1]) => Some([1, 0]),
            _ => panic!("{id:x} {cells:?}"),
        }));
        let of = |shines: u64, weapon, group| { let h = holds(&api, [7, shines], weapon, group); (h.flashlight, h.on) };
        assert_eq!([of(0, 0, 0), of(0, FLASHLIGHT, HELD), of(1, FLASHLIGHT, HELD), of(1, GUN, group::PISTOL)], [(false, false), (true, false), (true, true), (false, true)]);
        // A camera is not a light; any other item counts as one once it has emitted light.
        assert_eq!([of(0, 1234, HELD), of(0, 5678, HELD), of(1, 5678, HELD), of(0, 5678, HELD), of(0, 1234, HELD)], [(false, false), (false, false), (true, true), (true, false), (false, false)]);
    }

    /// A bottle that flies in an arc and breaks, a grenade that comes to rest and explodes, and an object that stays.
    #[test]
    fn a_thrown_item_is_followed_until_it_breaks() {
        let (one, other) = ([5, 1], [6, 1]);
        let bow = |at: f64| [8.0 * at as f32, 0.0, 1.5 + 4.0 * at as f32 - 4.9 * (at * at) as f32];
        let fly = |t: &mut Thrown, from: f64, of, until: f64, place: &dyn Fn(f64) -> Place| -> Vec<(i32, Became)> {
            (0..400).filter_map(|n| {
                let at = f64::from(n) / 60.0;
                // The title may report the entity for as long as it exists.
                let new = if at < until { of } else { [0; 2] };
                t.step(from + at, new, |asked| (asked == of && at < until).then(|| place(at))).map(|b| (n, b))
            }).collect()
        };
        let mut t = Thrown::NEW;
        assert_eq!(t.step(0.5, [0; 2], |_| panic!("nothing to look for")), None);
        let all = fly(&mut t, 1.0, one, 1.1, &bow);
        let &[(0, Became::Leaves), (66, Became::Breaks(at))] = &all[..] else { panic!("{all:?}") };
        assert!(far(at, bow(65.0 / 60.0)) < 0.01 && t.fast > 9.0, "{at:?} {}", t.fast);
        let lies = |at: f64| bow(at.min(1.0));
        // Stationary for two frames at 30 frames per second, then gone.
        assert!(matches!(fly(&mut t, 10.0, other, 1.066, &lies)[..], [(0, Became::Leaves), (64, Became::Breaks(_))]));
        assert_eq!(fly(&mut t, 20.0, one, 3.0, &lies), [(0, Became::Leaves), (180, Became::Over)]);
        assert_eq!(fly(&mut t, 40.0, other, 99.0, &lies), [(0, Became::Leaves), (300, Became::Over)], "and it is not thrown again");
    }

    /// A knife that hits a wall: reported once, in the frame of the impact, whether its entity stays or is replaced.
    /// The obstacle lies on the reported path.
    #[test]
    fn a_knife_hits_where_its_way_ends() {
        let knife = [5, 1];
        for (fps, wall, gone) in [24.0, 27.0, 41.0, 60.0].into_iter().flat_map(|fps| [0.9, 3.0, 3.3, 7.7].map(|wall| [(fps, wall, false), (fps, wall, true)])).flatten() {
            let along = |s: f64| (15.0 * s as f32).min(wall);
            let mut t = Thrown::NEW;
            let mut all = Vec::new();
            for n in 0..(1.5 * fps) as i32 {
                let s = f64::from(n) / fps;
                let there = !gone || along(s) < wall;
                let became = t.step(10.0 + s, if n == 0 { knife } else { [0; 2] }, |_| there.then(|| [0.8 * along(s), 0.6 * along(s), 1.4]));
                t.blade = true;
                all.extend(became.map(|b| (s, b)));
            }
            let &[(_, Became::Leaves), (s, Became::Hits(from, to, ago))] = &all[..] else { panic!("{fps} {wall} {gone}: {all:?}") };
            let (late, on) = (s as f32 - ago - wall / 15.0, |at: Place| at[0].hypot(at[1]));
            assert!((-0.002..1.05 / fps as f32).contains(&late) && on(from) < wall && on(to) > wall && (to[2] - 1.4).abs() < 1e-3, "{fps} {wall} {gone}: {late} s late, {from:?} {to:?}");
        }
        // A dropped object that is not a blade has no impact.
        let mut t = Thrown::NEW;
        let falls = |s: f64| [0.0, 0.0, 1.0 - 4.9 * (s * s).min(0.2) as f32];
        assert!((0..60).filter_map(|n| t.step(f64::from(n) / 60.0, if n == 0 { knife } else { [0; 2] }, |_| Some(falls(f64::from(n) / 60.0)))).eq([Became::Leaves]));
    }

    /// A blade that is picked up and thrown again keeps its entity.
    #[test]
    fn a_thrown_item_is_picked_up_and_thrown_again() {
        let (player, knife) = ([1.0, 0.0, 1.0], [5, 1]);
        for lasts in [false, true] {
            // The title may report the entity once, or for as long as it exists.
            let says = |now: bool| if now || lasts { knife } else { [0; 2] };
            let mut t = Thrown::NEW;
            let mut at = 0.0;
            let mut frame = |t: &mut Thrown, new: bool, hand: [u64; 2], place: Place| {
                at += 0.035;
                let taken = t.taken(at, hand);
                let again = t.leaves(says(new), hand == [0; 2], |_| Some(far(player, place)));
                let new = if again { std::mem::take(&mut t.of) } else { says(new) };
                t.says = new;
                (taken, t.step(at, new, |_| Some(place)) == Some(Became::Leaves))
            };
            let (near, off) = ([1.4, 0.0, 1.2], [3.0, 0.0, 1.0]);
            for throw in 0..3 {
                // The entity can remain in the hand for one frame after the throw.
                let hand = if throw == 1 { knife } else { [0; 2] };
                let first = [(true, [0; 2], near), (false, hand, off), (false, [0; 2], off)].map(|(new, hand, place)| frame(&mut t, new, hand, place));
                assert!(first.iter().filter(|f| f.1).count() == 1 && first.iter().all(|f| !f.0), "{lasts} {throw}: {first:?}");
                assert!((0..30).all(|_| frame(&mut t, false, [0; 2], off) == (false, false)), "it lies there");
                assert!((0..20).all(|n| frame(&mut t, false, knife, near) == (n == 0, false)), "it is taken, once");
            }
            // Put away: the entity stays with the player.
            assert!((0..20).all(|_| frame(&mut t, false, [0; 2], near) == (false, false)), "{lasts}");
        }
    }

    #[test]
    fn what_a_blade_can_hit() {
        let met = [("wood", Ground::Wood), ("tree_bark", Ground::Wood), ("concrete", Ground::Stone), ("glass", Ground::Metal), ("grass", Ground::Grass), ("sand_loose", Ground::Sand), ("ped_torso", Ground::Cloth), ("carpet_fabric", Ground::Cloth)];
        assert_eq!(met.map(|m| into(Some(m))), [Into::Wood, Into::Wood, Into::Hard, Into::Hard, Into::Ground, Into::Ground, Into::Body, Into::Ground]);
        assert_eq!(into(None), Into::Hard);
    }

    #[test]
    fn a_shot_is_no_throw_and_each_thing_has_its_number() {
        let mut t = Throws::NEW;
        let mut throws = |at: f64, weapon, group, driving| {
            t.holds(at, weapon, group);
            // The hand is empty one frame later.
            t.holds(at + 0.02, 0, 0);
            t.by_hand(driving).then(|| t.which())
        };
        let (bottle, knife) = (0x1234, 0x5678);
        assert_eq!([(1.0, GRENADE, group::THROWN, true), (2.0, bottle, group::THROWN, false), (3.0, knife, group::MELEE, false), (4.0, bottle, group::THROWN, true), (5.0, GRENADE, group::THROWN, false)].map(|(at, w, g, d)| throws(at, w, g, d)), [Some(GRENADES), Some(1), Some(2), Some(1), Some(GRENADES)]);
        assert_eq!([group::LAUNCHER, group::PISTOL, 77].map(|g| throws(6.0, 0x99, g, false)), [None; 3], "a rocket; a round; a line with a hook");
        // Unarmed, long after the last weapon: an object without a weapon hash. In a vehicle, it is the vehicle's own
        // projectile.
        t.holds(9.0, 0, 0);
        assert!(t.by_hand(false) && !t.by_hand(true) && usize::from(t.which()) == THINGS - 1);
        (0..40).for_each(|n| { t.holds(10.0, 1000 + n, group::THROWN); assert!(usize::from(t.which()) < THINGS - 1) });
    }
}
