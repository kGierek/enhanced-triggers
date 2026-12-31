//! Effects of aircraft (fly.rs) and boats (hull.rs) on L2 and R2, which are their levers. The effects are applied over
//! the resistance of these levers and are based only on values that the title reports reliably. The script reads these
//! values every frame; the effects are calculated when the triggers are queried, every few milliseconds. Nothing is
//! read while none of the options is enabled.
//!
//! All values are the title's own, for build 1.0.2.1: from its natives, and from the components of a vehicle in its
//! memory, which are looked up like the wheels in ground.rs. The memory is only read, every value is checked, and no
//! function of the title is called. If a value is missing or implausible, the effects that depend on it are omitted.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::feel::{Bytes, FREE};
use crate::fly::{Heli, Plane};
use crate::ground::Wheel;
use crate::haptics::feet::Ground;
use crate::hull::Hull;
use crate::loader::peek;
use crate::ride::Kind;
use crate::trigger::{Trigger, encode, strengths};
use crate::vh::Api;

/// Whether this is a diagnostic build, which logs values that are only known at run time (see [`note`]).
pub(crate) const TEST: bool = option_env!("ET_TEST").is_some();

// ---- Options, and effects on a trigger -------------------------------------

/// The options, each 0 off, 1 light, 2 normal, 3 strong.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Set {
    /// Helicopter: the rotor coming up to speed, and the take-off; the landing; the transition to forward flight; the
    /// loss of the engine or of a rotor.
    pub rotor: u8,
    pub skids: u8,
    pub shudder: u8,
    pub lost: u8,
    /// Helicopter and plane: the load on the rotor or on the wings.
    pub load: u8,
    /// Plane: the warning before a stall; the wheels on the ground, and their retraction; an engine that responds to
    /// the lever with a delay.
    pub stall: u8,
    pub wheels: u8,
    pub spool: u8,
    /// Boat: waves and landings; the start of planing; the change between ahead and astern; running aground.
    pub waves: u8,
    pub hump: u8,
    pub gear: u8,
    pub aground: u8,
}

impl Set {
    pub(crate) const NONE: Self = Self { rotor: 0, skids: 0, shudder: 0, lost: 0, stall: 0, wheels: 0, load: 0, spool: 0, waves: 0, hump: 0, gear: 0, aground: 0 };

    #[cfg(test)]
    pub(crate) const ALL: Self = Self { rotor: 2, skids: 2, shudder: 2, lost: 2, stall: 2, wheels: 2, load: 2, spool: 2, waves: 2, hump: 2, gear: 2, aground: 2 };

    /// Whether one of the options for this kind of vehicle is enabled.
    fn any(self, kind: Option<Kind>) -> bool {
        match kind {
            Some(Kind::Helicopter) => self.rotor | self.skids | self.shudder | self.lost | self.load > 0,
            Some(Kind::Plane) => self.stall | self.wheels | self.load | self.spool > 0,
            // A jet ski has the kind of a motorcycle.
            Some(Kind::Boat | Kind::Motorcycle) => self.waves | self.hump | self.gear | self.aground > 0,
            _ => false,
        }
    }
}

/// Effect on a trigger, applied over the lever that the trigger has otherwise. Resistances are in half steps of the
/// controller.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Over {
    /// No resistance at all.
    Free,
    /// The lever with this much added to its resistance, in every zone that has one; from half of the pull on if the
    /// lever has none.
    Heavier(u8),
    /// As [`Over::Heavier`] with the first value; the second value is added for a moment in all zones but the first, so
    /// that a beat is felt at any position of the finger.
    Beat(u8, u8),
    /// The first value is added for a moment in all zones but the first, as with [`Over::Beat`], and the second one in the
    /// last zone, where a finger rests that holds the trigger down.
    Held(u8, u8),
    /// The lever with a click of this strength in the first part of the pull.
    Click(u8),
    /// The lever with a minimum resistance: the zone from which on it applies, and its strength.
    Stiff(u8, u8),
    /// This effect in place of the lever.
    Instead(Trigger),
}

/// Zone of the click.
const CLICKS_AT: usize = 2;

impl Over {
    /// Returns `lever` with this effect. A lever that vibrates or has a wall of its own is changed only by
    /// [`Over::Free`] and [`Over::Instead`].
    pub(crate) fn on(self, lever: Bytes) -> Bytes {
        let mut halves = strengths(&lever).map(|s| 2 * s);
        // The lever is already in half steps.
        if lever[0] == encode(Trigger::Halves([1; 10]))[0] {
            halves = strengths(&lever);
        }
        let mut heavier = |more: u8| {
            if halves == [0; 10] {
                halves[5..].fill(more);
            } else {
                halves.iter_mut().filter(|h| **h > 0).for_each(|h| *h = (*h + more).min(16));
            }
        };
        match self {
            Over::Free => return FREE,
            Over::Instead(effect) => return encode(effect),
            _ if matches!(lever[0], 0x25 | 0x26) => return lever,
            Over::Heavier(more) => heavier(more),
            Over::Beat(weight, more) => {
                heavier(weight);
                halves[1..].iter_mut().for_each(|h| *h = (*h + more).min(16));
            }
            Over::Held(more, last) => {
                halves[1..9].iter_mut().for_each(|h| *h = (*h + more).min(16));
                halves[9] = (halves[9] + last).min(16);
            }
            Over::Click(firm) => halves[CLICKS_AT] = (halves[CLICKS_AT] + firm).min(16),
            Over::Stiff(from, firm) => halves[usize::from(from.min(9))..].iter_mut().for_each(|h| *h = (*h).max(firm.min(16))),
        }
        // Whole steps do not need the reduced motor power of the half steps, and resistances above four steps are not
        // possible with it. An added resistance that varies in half steps keeps the reduced power throughout, even at
        // whole steps, as this setting applies to both triggers (trigger.rs).
        let whole = halves.iter().any(|&h| h > 8) || halves.iter().all(|h| h % 2 == 0) && !matches!(self, Over::Heavier(1..));
        encode(if whole { Trigger::MultiFeedback(halves.map(|h| h.div_ceil(2))) } else { Trigger::Halves(halves) })
    }
}

/// Value for this level of an option; 0 if it is off.
pub(crate) fn by_level(level: u8, [light, normal, strong]: [f32; 3]) -> f32 {
    [0.0, light, normal, strong][usize::from(level.min(3))]
}

/// Duration of a tick (s).
pub(crate) const TICK: f64 = 0.04;

/// A tick of this strength (in half steps) on a lever at the position `pull`: a single stroke of the motor if the
/// finger only rests on the lever, a short added resistance if it is pulled.
pub(crate) fn tick(more: u8, pull: u8) -> Over {
    if pull < 10 { Over::Instead(Trigger::MultiVibration { frequency: 25, amplitudes: [more.div_ceil(2).clamp(1, 8); 10] }) } else { Over::Beat(0, more) }
}

/// A single thump of this strength (of 8).
pub(crate) fn thump(hard: u8) -> Over {
    Over::Instead(Trigger::MultiVibration { frequency: 10, amplitudes: [hard.clamp(1, 8); 10] })
}

// ---- State in one frame ----------------------------------------------------

pub(crate) type Vector = [f32; 3];

/// State of the player's aircraft or boat in one frame, as reported by the title.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// Time (s), and model.
    pub at: f64,
    pub model: u64,
    /// Velocity to the east, to the north and upwards (m/s), and the directions of the right side and of the nose (unit
    /// vectors).
    pub speed: Vector,
    pub right: Vector,
    pub ahead: Vector,
    /// Whether an aircraft is on the ground; and whether the title itself reports that, or it is only derived from the
    /// aircraft being motionless. Always false for a boat (`stands`).
    pub stands: bool,
    pub told: bool,
    /// Height of its centre above the ground or the water (m), in the frames in which it is queried.
    pub high: Option<f32>,
    /// Speed of the engine, or of the rotor in a helicopter, and its maximum (rad/s); speed of the engine at idle; and
    /// whether it is running.
    pub turns: Option<[f32; 2]>,
    pub idles: Option<f32>,
    pub runs: Option<bool>,
    /// Whether a helicopter's main rotor, and its tail rotor or tail, are broken.
    pub broken: [bool; 2],
    /// Mass (kg).
    pub mass: Option<f32>,
    /// Plane: angle of attack relative to that of a stall, which is 1; and the value from which on the title warns of a
    /// stall.
    pub stall: Option<f32>,
    pub warns: Option<f32>,
    /// Its wheels, and the state of their retraction (see [`IS_SO_FAR`]).
    pub legs: Option<Legs>,
    pub folds: Option<u32>,
    /// Boat: time since it left the water (s; 0: it is in the water), and submerged share of the hull (0 to 1).
    pub out: Option<f32>,
    pub deep: Option<f32>,
    /// Whether the engaged gear is that for ahead.
    pub forward: Option<bool>,
    /// Whether it is aground.
    pub aground: bool,
    /// Boat: whether the handbrake is on, by the title's statement, and whether its button is held.
    pub hand: [bool; 2],
}

/// A plane's wheels, in the groups of the two triggers: the main wheels (L2), and the nose wheel or tail wheel (R2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Legs {
    /// Whether each group touches the ground, and whether that ground is hard.
    pub down: [bool; 2],
    pub hard: bool,
    /// Position ahead of the centre (m), and compression of the springs as a share of the maximum.
    pub place: [f32; 2],
    pub load: [f32; 2],
}

impl Look {
    /// An empty state: motionless, and without any value from the title.
    #[cfg(test)]
    pub(crate) const NOTHING: Self = Self {
        at: 0.0, model: 0, speed: [0.0; 3], right: [1.0, 0.0, 0.0], ahead: [0.0, 1.0, 0.0], stands: false, told: true, high: None, turns: None, idles: None, runs: None, broken: [false; 2],
        mass: None, stall: None, warns: None, legs: None, folds: None, out: None, deep: None, forward: None, aground: false, hand: [false; 2],
    };

    /// Direction of the upper side (unit vector).
    pub(crate) fn up(&self) -> Vector {
        let ([a, b, c], [x, y, z]) = (self.right, self.ahead);
        [b * z - c * y, c * x - a * z, a * y - b * x]
    }

    /// Speed in the direction of the nose (m/s).
    pub(crate) fn along(&self) -> f32 {
        self.speed[0] * self.ahead[0] + self.speed[1] * self.ahead[1] + self.speed[2] * self.ahead[2]
    }

    /// Horizontal speed (m/s).
    pub(crate) fn flat(&self) -> f32 {
        self.speed[0].hypot(self.speed[1])
    }

    /// Pitch of the nose above the horizontal (degrees).
    pub(crate) fn nose(&self) -> f32 {
        self.ahead[2].clamp(-1.0, 1.0).asin().to_degrees()
    }
}

/// After a gap of this length (s), earlier frames are no longer used: the game was paused, or the player is in another
/// vehicle.
pub(crate) const GAP: f64 = 0.4;

/// Highest speed of descent over the last moments (m/s), and its time. The speed at which something lands is only
/// visible in the frame before the contact.
#[derive(Clone, Copy)]
pub(crate) struct Sinks(f32, f64);

impl Sinks {
    pub(crate) const NEW: Self = Self(0.0, 0.0);
    const KEEPS: f64 = 0.2;

    pub(crate) fn see(&mut self, up: f32, at: f64) -> f32 {
        if -up >= self.0 || !(0.0..Self::KEEPS).contains(&(at - self.1)) {
            *self = Self((-up).max(0.0), at);
        }
        self.0
    }
}

/// Strength of a thump (of 8) for this speed of descent (m/s). At least 3, as less is not perceptible for such a short
/// time.
pub(crate) fn hard(fell: f32, level: u8) -> u8 {
    const FROM: [f32; 5] = [0.7, 1.4, 2.4, 3.8, 6.0];
    let steps = 3 + FROM.iter().filter(|&&f| fell >= f).count() as u8;
    match level {
        1 => (steps - 1).max(3),
        2 => steps,
        _ => (steps + 2).min(8),
    }
}

// ---- Reading the state -----------------------------------------------------

/// GET_ENTITY_HEIGHT_ABOVE_GROUND (entity, whether water counts) -> float, by a ray downwards from the centre.
/// _GET_ENTITY_MASS (entity) -> float. GET_ENTITY_SUBMERGED_LEVEL (entity) -> float. GET_ENTITY_MODEL (entity) -> hash.
/// IS_ENTITY_IN_AIR (entity) -> bool.
const HEIGHT: u64 = 0x5F70_9C16_F2C4_A451;
const MASS: u64 = 0xA558_E927_B96D_D88C;
const SUBMERGED: u64 = 0xC026_17CE_B588_3C08;
const MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const IN_AIR: u64 = 0xB68D_FF49_7791_C813;
/// IS_HELI_PART_BROKEN (vehicle, main rotor, tail rotor, tail) -> bool: whether one of the selected parts is broken.
/// _IS_BOAT_GROUNDED (vehicle, two durations (s)) -> bool.
const PART_BROKEN: u64 = 0x573F_0545_4566_636A;
const GROUNDED: u64 = 0x89DD_2F14_CF27_94D4;

/// Offsets in the title's vehicle object: its axes in the world, to the right and ahead.
const RIGHT: usize = 0x40;
const AHEAD: usize = 0x50;
/// Types of the components of a vehicle: the engine, a plane's wings and landing gear, a boat's hull, and the gearbox.
const ENGINE: usize = 0x12;
const WINGS: usize = 0x14;
const FOLDS: usize = 0x1A;
const HULL: usize = 0x30;
const GEARS: usize = 0x10;
/// Offsets in the engine component: a byte with a bit for a running engine, and the pointer to the engine object. In
/// that object: the current speed, the maximum speed, and the speed at idle (rad/s).
const RUNS: usize = 0x10;
const IT_RUNS: u8 = 1 << 2;
const ITSELF: usize = 0xF0;
const TURNS: usize = 0x34;
const AT_MOST: usize = 0x70;
const IDLES: usize = 0x74;
/// Offsets in the component of the landing gear: the number of its parts, and its state. The states from 5 on
/// correspond to the entries of `IS_SO_FAR`, all others to 0. These are the values that the title derives from the
/// state: 0 down and locked, 1 retracting, 2 extending, 3 up and locked, 4 broken.
const FOLDING: usize = 0x14;
const HOW_FAR: usize = 0x40;
const IS_SO_FAR: [u32; 9] = [1, 2, 1, 2, 3, 3, 3, 3, 4];
/// Offset in the component of the wings: the angle of attack, as a share of 19.5 degrees. The title keeps it only for
/// the player's plane and only in the air, otherwise it is 0. The title's own stall warning is based on it.
const STALL: usize = 0x358;
/// Offsets in the component of the hull: the time in the water and the time out of it, as accumulated by the title in
/// each simulation step. One of the two is always 0. The second one is infinite until the boat has been in the water
/// for the first time.
const IN_WATER: usize = 0x688;
const OUT_OF_IT: usize = 0x690;
/// Offset in the gearbox: the engaged gear. A boat has two, 0 astern and 1 ahead. The title lets the engine slow down
/// before it changes the gear.
const GEAR: usize = 0xD4;

/// Pool of the title's plane sounds: the address of its entries, their size, their maximum number, the address of a
/// word for each of them, and the bit in that word that marks an entry as used. In an entry: its type (`OF_A_PLANE`),
/// its owner (and in that the vehicle), and its settings (and in those, through a further pointer, the value from which
/// on it warns).
const SOUNDS: usize = 0x9E2_D0B0;
const OF_A_PLANE: usize = 0x662_A280;
const WHOSE: usize = 0x40;
const VEHICLE: usize = 0xB0;
const IS_SET: usize = 0x48;
const AND_THERE: usize = 0x10;
const WARNS_FROM: usize = 0x120;
/// Maximum number of entries that are searched.
const PLANES: usize = 128;

/// Address of the title's object for the player's vehicle; 0: the player is not in a vehicle. Set every frame by the
/// hook in the title's vehicle code (title.rs).
static PLAYERS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn vehicle() -> usize {
    PLAYERS.load(Relaxed)
}

pub(crate) fn player_vehicle(vehicle: usize) {
    PLAYERS.store(vehicle, Relaxed);
}

/// Reads a number from the title's memory. None if it is outside these limits, or not a number.
fn number(at: usize, within: std::ops::RangeInclusive<f32>) -> Option<f32> {
    peek::<f32>(at).filter(|n| within.contains(n))
}

/// Reads an axis of a vehicle. None if its length is not 1.
fn axis(at: usize) -> Option<Vector> {
    peek::<Vector>(at).filter(|v| (0.98..1.02).contains(&v[0].hypot(v[1]).hypot(v[2])))
}

/// The directions of the right side and of the nose of the player's vehicle (unit vectors).
pub(crate) fn axes() -> Option<[Vector; 2]> {
    let vehicle = Some(PLAYERS.load(Relaxed)).filter(|&v| v != 0)?;
    Some([axis(vehicle + RIGHT)?, axis(vehicle + AHEAD)?])
}

fn engine(base: usize, vehicle: usize) -> Option<usize> {
    peek::<usize>(crate::ground::its(base, vehicle, ENGINE)? + ITSELF).filter(|&p| p > 0xFFFF)
}

fn turns(base: usize, vehicle: usize) -> Option<[f32; 2]> {
    let engine = engine(base, vehicle)?;
    let most = number(engine + AT_MOST, 5.0..=20_000.0)?;
    Some([number(engine + TURNS, 0.0..=1.6 * most)?, most])
}

fn folds(base: usize, vehicle: usize) -> Option<u32> {
    let part = crate::ground::its(base, vehicle, FOLDS)?;
    if peek::<u32>(part + FOLDING)? == 0 {
        return None;
    }
    Some(peek::<u32>(part + HOW_FAR)?.checked_sub(5).and_then(|i| IS_SO_FAR.get(i as usize)).copied().unwrap_or(0))
}

/// Maximum number of wheels that are read.
const WHEELS: usize = 12;

/// Selects the wheels of a plane that are evaluated: the main wheel on each side, and the nose wheel or tail wheel.
/// Without a wheel near the centre line, the foremost one is taken as the nose wheel.
fn which(wheels: &[Wheel]) -> Option<[usize; 3]> {
    let side = |i: usize| wheels[i].place[0];
    let wide = (0..wheels.len()).map(|i| side(i).abs()).fold(0.0, f32::max);
    if wheels.len() < 3 || wide < 0.3 {
        return None;
    }
    let far = |i: &usize, j: &usize| wheels[*i].place[1].abs().total_cmp(&wheels[*j].place[1].abs());
    let ahead = |i: &usize, j: &usize| wheels[*i].place[1].total_cmp(&wheels[*j].place[1]);
    let alone = (0..wheels.len()).filter(|&i| side(i).abs() < 0.35 * wide).max_by(far).or_else(|| (0..wheels.len()).max_by(ahead))?;
    let mains = || (0..wheels.len()).filter(|&i| (wheels[i].place[1] - wheels[alone].place[1]).abs() > 0.5);
    let [left, right] = [mains().min_by(|&i, &j| side(i).total_cmp(&side(j)))?, mains().max_by(|&i, &j| side(i).total_cmp(&side(j)))?];
    (left != right).then_some([left, right, alone])
}

fn legs(of: impl Fn(usize) -> Option<Wheel>, which: [usize; 3]) -> Option<Legs> {
    let [left, right, alone] = which.map(of);
    let (left, right, alone) = (left?, right?, alone?);
    let load = |wheel: Wheel| if wheel.stop > 0.0 { (wheel.squeezed / wheel.stop).min(1.0) } else { 0.0 };
    let hard = [left, right, alone].iter().any(|w| w.touching && matches!(w.ground, Ground::Stone | Ground::Metal | Ground::Wood));
    Some(Legs { down: [left.touching || right.touching, alone.touching], hard, place: [0.5 * (left.place[1] + right.place[1]), alone.place[1]], load: [0.5 * (load(left) + load(right)), load(alone)] })
}

fn out(base: usize, vehicle: usize) -> Option<f32> {
    let hull = crate::ground::its(base, vehicle, HULL)?;
    let [wet, dry] = [IN_WATER, OUT_OF_IT].map(|at| peek::<f32>(hull + at));
    match (wet?, dry?) {
        (wet, 0.0) if wet > 0.0 && wet.is_finite() => Some(0.0),
        // After 30 s the boat is on a trailer or a beach, and no longer over a wave.
        (0.0, dry) if dry > 0.0 && dry < 30.0 => Some(dry),
        _ => None,
    }
}

/// Whether the gear for ahead is engaged in a boat.
fn goes_ahead(base: usize, vehicle: usize) -> Option<bool> {
    crate::ground::its(base, vehicle, GEARS).and_then(|gears| peek::<u32>(gears + GEAR)).filter(|&gear| gear < 2).map(|gear| gear == 1)
}

/// Value from which on the title warns of a stall in this plane, from the settings of its sound.
fn warns(base: usize, vehicle: usize) -> Option<f32> {
    let [all, sizes, _, _, _, words, bit] = peek::<[usize; 7]>(peek::<usize>(base + SOUNDS)?)?;
    let [long, room] = [sizes & 0xFFFF_FFFF, sizes >> 32];
    (0..room.min(PLANES)).find_map(|i| {
        let one = all + i * long;
        let used = peek::<u32>(words + 4 * i)? & bit as u32 != 0 && peek::<usize>(one)? == base + OF_A_PLANE;
        if !used || peek::<usize>(peek::<usize>(one + WHOSE)? + VEHICLE)? != vehicle {
            return None;
        }
        number(peek::<usize>(peek::<usize>(one + IS_SET)? + AND_THERE)? + WARNS_FROM, 0.2..=1.5)
    })
}

/// What is known of the player's vehicle, kept from one frame to the next. Used only by the script.
struct Known {
    kind: Option<Kind>,
    model: u64,
    mass: Option<f32>,
    warns: Option<f32>,
    /// Indices of the wheels that are evaluated.
    wheels: Option<[usize; 3]>,
    /// When its sound and its wheels were last searched for (s).
    looked: f64,
}

impl Known {
    const NOTHING: Self = Self { kind: None, model: 0, mass: None, warns: None, wheels: None, looked: 0.0 };
}

static KNOWN: Mutex<Known> = Mutex::new(Known::NOTHING);

struct Craft {
    kind: Option<Kind>,
    heli: Heli,
    plane: Plane,
    hull: Hull,
}

/// The threads of the triggers wait for this lock, so nothing is queried from the title while it is held.
static CRAFT: Mutex<Craft> = Mutex::new(Craft { kind: None, heli: Heli::NEW, plane: Plane::NEW, hull: Hull::NEW });

fn craft() -> std::sync::MutexGuard<'static, Craft> {
    CRAFT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Time (s) for all effects of this module.
pub(crate) fn clock() -> f64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64() + 10.0
}

/// The options as configured. Whether the mod controls the triggers of this vehicle at all is decided in feel.rs.
fn set() -> Set {
    crate::settings::craft()
}

/// Whether the values that show a take-off can be read for this vehicle: the rotor of a helicopter, the wheels of a
/// plane. Those of a boat always can.
static READS: AtomicBool = AtomicBool::new(false);

/// Whether this module has an effect for the take-off, or for a boat that sets off. It replaces the vibration of the
/// engine at full throttle (title.rs).
pub(crate) fn takes_off(kind: Kind) -> bool {
    let chosen = match kind {
        Kind::Helicopter => set().rotor,
        Kind::Plane => set().wheels,
        Kind::Boat => set().hump,
        _ => 0,
    };
    chosen > 0 && READS.load(Relaxed)
}

/// Time after which a boat counts as aground (s).
const LIES: f32 = 0.5;

/// The player's vehicle: the base address of the title, the title's vehicle object, the vehicle's script handle, its
/// kind, and the options.
#[derive(Clone, Copy)]
struct Seat {
    base: usize,
    at: usize,
    vehicle: [u64; 2],
    kind: Option<Kind>,
    set: Set,
}

impl Seat {
    /// Reads the state of one frame at the time `now`. None if the title's values are implausible. `near`: whether the
    /// ground may be near, so that a ray is needed.
    fn look(self, api: &Api, known: &mut Known, now: f64, fresh: bool, stands: Option<(bool, bool)>, speed: impl FnOnce() -> Vector, near: impl FnOnce(&Look) -> bool) -> Option<Look> {
        let Self { base, at, vehicle, kind, set } = self;
        let ask = |id: u64, cells: &[u64]| api.has(id).then(|| f32::from_bits(api.ask(id, &[&vehicle[..], cells].concat())[0] as u32)).filter(|n| n.is_finite());
        if fresh || known.kind != kind {
            let model = if api.has(MODEL) { api.ask(MODEL, &vehicle)[0] } else { 1 };
            *known = Known { kind, model, mass: ask(MASS, &[]).filter(|m| (50.0..1e6).contains(m)), ..Known::NOTHING };
        }
        let (right, ahead) = (axis(at + RIGHT)?, axis(at + AHEAD)?);
        let speed = speed();
        if !speed.iter().all(|v| v.abs() < 1000.0) {
            return None;
        }
        let (stands, told) = stands.unwrap_or_else(|| (kind == Some(Kind::Plane) && api.has(IN_AIR) && api.ask(IN_AIR, &vehicle)[0] & 0xFF == 0, true));
        let mut look = Look {
            at: now, model: known.model, speed, right, ahead, stands, told, high: None, turns: None, idles: None, runs: None, broken: [false; 2], mass: known.mass, stall: None, warns: None, legs: None,
            folds: None, out: None, deep: None, forward: None, aground: false, hand: [false; 2],
        };
        let says = |id: u64, cells: &[u64]| api.has(id) && api.ask(id, &[&vehicle[..], cells].concat())[0] & 0xFF != 0;
        match kind {
            Some(Kind::Helicopter) => {
                look.turns = turns(base, at);
                // The ray is cast only if the ground may be near, or to determine the height at which the helicopter
                // stands.
                look.high = if near(&look) { ask(HEIGHT, &[1]).filter(|h| (-1.0..2000.0).contains(h)) } else { None };
                if set.lost > 0 {
                    look.runs = crate::ground::its(base, at, ENGINE).and_then(|part| peek::<u8>(part + RUNS)).map(|word| word & IT_RUNS != 0);
                    look.broken = [[1, 0, 0], [0, 1, 1]].map(|parts| says(PART_BROKEN, &parts));
                }
            }
            Some(Kind::Plane) => {
                look.stall = crate::ground::its(base, at, WINGS).and_then(|wings| number(wings + STALL, 0.0..=10.0));
                let wheel = |i: usize| crate::ground::wheel(base, at, i);
                // The sound and the wheels are only available a moment after the plane itself, so each is searched for
                // until it is found.
                if now - known.looked > 2.0 {
                    known.looked = now;
                    if set.stall > 0 && known.warns.is_none() {
                        known.warns = warns(base, at);
                    }
                    if set.wheels > 0 && known.wheels.is_none() {
                        let wheels: Vec<Wheel> = (0..WHEELS).map_while(wheel).collect();
                        known.wheels = which(&wheels);
                        if known.wheels.is_some() {
                            note(|| format!("a plane's wheels, to the right and ahead: {:.1?}; looked at {:?}", wheels.iter().map(|w| [w.place[0], w.place[1]]).collect::<Vec<_>>(), known.wheels));
                        }
                    }
                }
                look.warns = known.warns;
                (look.legs, look.folds) = (known.wheels.filter(|_| set.wheels > 0).and_then(|which| legs(wheel, which)), folds(base, at));
                (look.turns, look.idles) = (turns(base, at), engine(base, at).and_then(|engine| number(engine + IDLES, 0.0..=20_000.0)));
            }
            _ => {
                (look.out, look.deep) = (out(base, at), ask(SUBMERGED, &[]).filter(|d| (0.0..=1.0).contains(d)));
                look.forward = goes_ahead(base, at);
                // Queried only while the boat hardly moves.
                look.aground = set.aground > 0 && look.flat() < 2.0 && says(GROUNDED, &[f32::to_bits(LIES), f32::to_bits(LIES)].map(u64::from));
                look.hand[0] = says(crate::abs::HANDBRAKE, &[]);
            }
        }
        Some(look)
    }
}

/// Called by the script in every frame in which the player is in `vehicle`. `fresh`: whether it is another one than
/// before. `stands`: whether a helicopter is on the ground (ride.rs), and whether the title itself reports that; None:
/// it is not a helicopter. `speed`: its velocity in the world (m/s).
pub(crate) fn poll(api: &Api, vehicle: [u64; 2], fresh: bool, stands: Option<(bool, bool)>, speed: impl FnOnce() -> Vector) {
    let seat = Seat { base: crate::title::base(), at: PLAYERS.load(Relaxed), vehicle, kind: crate::ride::kind(), set: set() };
    // Craft that are paddled by hand have neither a lever nor a propeller.
    let (kayak, _, floats) = crate::ride::hull();
    let sails = if seat.kind == Some(Kind::Motorcycle) { crate::ride::jetski() } else { !kayak && !floats };
    let boat = sails && matches!(seat.kind, Some(Kind::Boat | Kind::Motorcycle));
    crate::haptics::hull::sails(boat);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if seat.at == 0 || !(seat.set.any(seat.kind) || boat && crate::haptics::hull::wanted()) || !sails {
        if known.kind.take().is_some() {
            craft().kind = None;
        }
        return;
    }
    let Some(look) = seat.look(api, &mut known, clock(), fresh, stands, speed, |look| craft().heli.wants_height(look, seat.set)) else { return };
    let mut craft = craft();
    craft.kind = seat.kind;
    match seat.kind {
        Some(Kind::Helicopter) => {
            READS.store(look.turns.is_some(), Relaxed);
            craft.heli.see(look);
        }
        Some(Kind::Plane) => {
            READS.store(look.legs.is_some(), Relaxed);
            craft.plane.see(look);
        }
        _ => {
            READS.store(true, Relaxed);
            // While the menu is open, the title does not receive the buttons.
            let button = !crate::pad::menu_open() && crate::pad::held() & crate::pad::A != 0;
            craft.hull.see(Look { hand: [look.hand[0], button], ..look });
        }
    }
}

/// Called by the script when the player is not in a vehicle.
pub(crate) fn leaves() {
    crate::haptics::hull::sails(false);
    if KNOWN.lock().unwrap_or_else(|e| e.into_inner()).kind.take().is_some() {
        craft().kind = None;
    }
}

/// Current effects on L2 and R2 at these positions. None: the trigger keeps its other effect.
pub(crate) fn now(pulls: [u8; 2]) -> [Option<Over>; 2] {
    let set = set();
    if set == Set::NONE && !crate::haptics::hull::wanted() {
        return [None; 2];
    }
    // The time is read while the lock is held: several threads call this function, and the times have to be in order.
    let mut craft = craft();
    let at = clock();
    match craft.kind {
        Some(Kind::Helicopter) => craft.heli.feel(at, pulls, set),
        Some(Kind::Plane) => craft.plane.feel(at, pulls, set),
        Some(_) => craft.hull.feel(at, pulls, set, crate::ride::jetski(), crate::ride::hull().1),
        None => [None; 2],
    }
}

/// Diagnostic builds: writes a line to the log, up to 400 of them.
pub(crate) fn note(say: impl FnOnce() -> String) {
    static LINES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if TEST && LINES.fetch_add(1, Relaxed) < 400 {
        tracing::info!("TEST craft: {}", say());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::tests::{Title, WHO};
    use crate::ground::{NUMBER, VEHICLES};

    /// Creates a vehicle in the title's memory, with one component of this type.
    fn with(t: &mut Title, sort: usize, long: usize) -> [usize; 2] {
        let (vehicle, parts) = (t.lump(0x400), t.sorts(VEHICLES, WHO, &[(sort, long)]));
        t.put(vehicle + NUMBER, VEHICLES.0 | WHO);
        [vehicle, parts[0]]
    }

    #[test]
    fn how_fast_the_engine_turns() {
        let mut t = Title::new();
        let ([vehicle, part], engine) = (with(&mut t, ENGINE, 0x100), t.lump(0x80));
        assert_eq!(turns(t.base(), vehicle), None, "there is no engine in it");
        (t.put(part + ITSELF, engine), t.put(engine + TURNS, 12.5f32), t.put(engine + AT_MOST, 38.5f32));
        assert_eq!(turns(t.base(), vehicle), Some([12.5, 38.5]));
        // Implausible values.
        for (at, wrong, right) in [(TURNS, f32::NAN, 12.5f32), (TURNS, -3.0, 12.5), (TURNS, 1e9, 12.5), (AT_MOST, 0.0, 38.5), (AT_MOST, f32::INFINITY, 38.5)] {
            t.put(engine + at, wrong);
            assert_eq!(turns(t.base(), vehicle), None, "{at:x} {wrong}");
            t.put(engine + at, right);
        }
        assert_eq!([turns(t.base(), vehicle).is_some(), turns(t.base(), 0).is_some()], [true, false]);
        t.put(vehicle + NUMBER, VEHICLES.0 | (WHO + 1));
        assert_eq!(turns(t.base(), vehicle), None, "it is another one's");
    }

    #[test]
    fn how_long_the_hull_is_out_of_the_water() {
        let mut t = Title::new();
        let [vehicle, hull] = with(&mut t, HULL, 0x700);
        let says = |wet: f32, dry: f32| {
            (t.put(hull + IN_WATER, wet), t.put(hull + OUT_OF_IT, dry));
            out(t.base(), vehicle)
        };
        assert_eq!([says(4.2, 0.0), says(0.0, 0.3)], [Some(0.0), Some(0.3)]);
        // Never in the water so far, on a trailer for minutes, both times or neither, and values that are not a number.
        for (wet, dry) in [(0.0, f32::MAX), (0.0, f32::INFINITY), (0.0, 200.0), (1.0, 1.0), (0.0, 0.0), (f32::NAN, 0.0), (0.0, f32::NAN)] {
            assert_eq!(says(wet, dry), None, "{wet} {dry}");
        }
    }

    /// Which wheels are selected, and which values result from them.
    #[test]
    fn the_main_wheels_and_the_one_at_the_nose_or_the_tail() {
        let at = |side: f32, ahead: f32| Wheel {
            place: [side, ahead, -1.0], touching: true, at: [0.0; 3], kind: 3, ground: Ground::Stone, whose: crate::ground::Whose::Map, sinks: 0.0, wet: false, slip: [0.0; 2], slides: 0.0, pace: [0.0; 2],
            squeezed: 0.1, stop: 0.2, steered: 0.0,
        };
        // A nose wheel; a tail wheel; a large plane with a twin nose wheel and six main wheels; and no wheel near the
        // centre line, where the front ones are used.
        assert_eq!(which(&[at(0.0, 3.0), at(-1.2, -0.4), at(1.2, -0.4)]), Some([1, 2, 0]));
        assert_eq!(which(&[at(-1.1, 0.5), at(1.1, 0.5), at(0.0, -4.5)]), Some([0, 1, 2]));
        let big = [at(-0.3, 9.0), at(0.3, 9.0), at(-2.6, -1.0), at(-2.1, -1.0), at(2.1, -1.0), at(2.6, -1.0), at(-2.6, -2.2), at(2.6, -2.2)];
        assert!(matches!(which(&big), Some([2 | 6, 5 | 7, 0 | 1])), "{:?}", which(&big));
        assert!(matches!(which(&[at(-1.0, 2.0), at(1.0, 2.0), at(-1.0, -2.0), at(1.0, -2.0)]), Some([2, 3, 0 | 1])));
        // A plane with floats, and implausible positions.
        assert_eq!([which(&[]), which(&[at(-1.0, 0.0), at(1.0, 0.0)]), which(&[at(0.0, 1.0), at(0.0, 0.0), at(0.0, -1.0)])], [None; 3]);
        let hangs = |i: usize| (i < 3).then(|| if i == 0 { Wheel { touching: false, squeezed: 0.0, ..at(0.0, 3.0) } } else { Wheel { ground: Ground::Grass, ..at([-1.2, 1.2][i - 1], -0.4) } });
        assert_eq!(legs(hangs, [1, 2, 0]), Some(Legs { down: [true, false], hard: false, place: [-0.4, 3.0], load: [0.5, 0.0] }));
        assert_eq!(legs(hangs, [1, 7, 0]), None);
    }

    #[test]
    fn whether_the_wheels_are_folded() {
        let mut t = Title::new();
        let [vehicle, part] = with(&mut t, FOLDS, 0x80);
        t.put(part + HOW_FAR, 9u32);
        assert_eq!(folds(t.base(), vehicle), None, "they do not fold");
        t.put(part + FOLDING, 3u32);
        let says = |how: u32| { t.put(part + HOW_FAR, how); folds(t.base(), vehicle).unwrap() };
        assert_eq!([0, 4, 5, 6, 7, 8, 9, 12, 13, 14, u32::MAX].map(says), [0, 0, 1, 2, 1, 2, 3, 3, 4, 0, 0]);
    }

    #[test]
    fn which_gear_of_a_boat_is_engaged() {
        let mut t = Title::new();
        assert_eq!(goes_ahead(t.base(), 0), None);
        let ([vehicle, gears], says) = (with(&mut t, GEARS, 0x100), [1u32, 0, 6]);
        // The last one is a gear that a boat does not have.
        assert_eq!(says.map(|gear| (t.put(gears + GEAR, gear), goes_ahead(t.base(), vehicle)).1), [Some(true), Some(false), None]);
    }

    #[test]
    fn from_where_on_the_title_warns_of_a_stall() {
        const LONG: usize = 0x1250;
        let mut t = Title::new();
        let (players, others) = (t.lump(0x400), t.lump(0x400));
        assert_eq!(warns(t.base(), players), None, "there are no such sounds");
        let (pool, all, words) = (t.lump(0x40), t.lump(4 * LONG), t.lump(16));
        (t.at(SOUNDS, pool), t.put(pool, all), t.put(pool + 8, [LONG as u32, 4]), t.put(pool + 0x28, words), t.put(pool + 0x30, 0x8000_0000u32));
        // The first entry is not in use, the second one belongs to another plane, the third one to the player's.
        for (i, (whose, used, from)) in [(players, false, 0.5f32), (others, true, 0.6), (players, true, 0.7)].into_iter().enumerate() {
            let (one, of, set, there) = (all + i * LONG, t.lump(0x100), t.lump(0x20), t.lump(0x140));
            (t.put(words + 4 * i, if used { 0x8000_0001u32 } else { 1 }), t.put(one, t.base() + OF_A_PLANE), t.put(one + WHOSE, of), t.put(of + VEHICLE, whose));
            (t.put(one + IS_SET, set), t.put(set + AND_THERE, there), t.put(there + WARNS_FROM, from));
        }
        assert_eq!((warns(t.base(), players), warns(t.base(), others), warns(t.base(), 0)), (Some(0.7), Some(0.6), None));
        // An object of another type is in that place.
        t.put(all + 2 * LONG, t.base() + OF_A_PLANE + 8);
        assert_eq!(warns(t.base(), players), None);
        t.at(SOUNDS, 8usize);
        assert_eq!(warns(t.base(), others), None);
    }

    /// From the title's memory and its natives to the state of one frame, for each kind of vehicle. Invalid values give
    /// no state.
    #[test]
    fn a_frame_of_each_kind() {
        use std::sync::{Arc, Mutex};
        let mut t = Title::new();
        let (at, engine) = (t.lump(0x400), t.lump(0x80));
        let parts = t.sorts(VEHICLES, WHO, &[(ENGINE, 0x100), (WINGS, 0x400), (HULL, 0x700), (GEARS, 0x100), (FOLDS, 0x80)]);
        (t.put(at + NUMBER, VEHICLES.0 | WHO), t.put(at + RIGHT, [0.0f32, -1.0, 0.0, 9.0]), t.put(at + AHEAD, [1.0f32, 0.0, 0.0, 9.0]));
        (t.put(parts[0] + ITSELF, engine), t.put(engine + TURNS, 19.25f32), t.put(engine + AT_MOST, 38.5f32), t.put(engine + IDLES, 15.4f32), t.put(parts[1] + STALL, 0.6f32));
        (t.put(parts[0] + RUNS, 0xF4u8), t.put(parts[4] + FOLDING, 3u32), t.put(parts[4] + HOW_FAR, 6u32));
        (t.put(parts[2] + IN_WATER, 0.0f32), t.put(parts[2] + OUT_OF_IT, 0.2f32), t.put(parts[3] + GEAR, 1u32));
        // The native calls in their order. The first two arguments are always the vehicle.
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let api = crate::vh::fake::game(Box::new(move |id, cells| {
            seen.lock().unwrap().push((id, cells.to_vec()));
            let one = |n: f32| Some([u64::from(n.to_bits()) | 0xDEAD_0000_0000_0000, 0]);
            match (id, cells) {
                (MODEL, [7, 9]) => Some([0x7261_F9EA_A39B_720E, 0]),
                (MASS, [7, 9]) => one(1800.0),
                (HEIGHT, [7, 9, 1]) => one(1.4),
                (SUBMERGED, [7, 9]) => one(0.4),
                (IN_AIR, [7, 9]) => Some([0xAB00, 0]),
                (PART_BROKEN, [7, 9, main, tail, _]) if main + tail == 1 => Some([*tail, 0]),
                (GROUNDED, [7, 9, 0x3F00_0000, 0x3F00_0000]) => panic!("it is too fast for that"),
                (crate::abs::HANDBRAKE, [7, 9]) => Some([1, 0]),
                _ => panic!("unexpected query: {id:x} {cells:?}"),
            }
        }));
        let seat = |kind| Seat { base: t.base(), at, vehicle: [7, 9], kind: Some(kind), set: Set::ALL };
        let mut known = Known::NOTHING;
        let is = Look {
            at: 20.0, model: 0x7261_F9EA_A39B_720E, speed: [3.0, 4.0, -1.0], right: [0.0, -1.0, 0.0], ahead: [1.0, 0.0, 0.0], stands: true, told: false, high: Some(1.4), turns: Some([19.25, 38.5]),
            runs: Some(true), broken: [false, true], mass: Some(1800.0), ..Look::NOTHING
        };
        let speed = || [3.0, 4.0, -1.0];
        let heli = seat(Kind::Helicopter).look(&api, &mut known, 20.0, true, Some((true, false)), speed, |_| true);
        assert_eq!(heli, Some(is));
        // Values that do not change are queried once, and the ray is cast only if it is needed.
        asked.lock().unwrap().clear();
        assert_eq!(seat(Kind::Helicopter).look(&api, &mut known, 20.0, false, Some((true, false)), speed, |_| false), Some(Look { high: None, ..is }));
        assert!(asked.lock().unwrap().iter().all(|a| a.0 == PART_BROKEN));
        // A plane: only the lowest eight bits of the result say whether it is in the air.
        let bare = Look { told: true, high: None, turns: None, runs: None, broken: [false; 2], ..is };
        let plane = Look { stall: Some(0.6), turns: is.turns, idles: Some(15.4), folds: Some(2), ..bare };
        assert_eq!(seat(Kind::Plane).look(&api, &mut known, 20.0, false, None, speed, |_| panic!()), Some(plane));
        for kind in [Kind::Boat, Kind::Motorcycle] {
            assert_eq!(seat(kind).look(&api, &mut known, 20.0, false, None, speed, |_| panic!()), Some(Look { stands: false, out: Some(0.2), deep: Some(0.4), forward: Some(true), hand: [true, false], ..bare }), "{kind:?}");
        }
        // An invalid velocity, and a vehicle that no longer exists.
        assert_eq!(seat(Kind::Boat).look(&api, &mut known, 20.0, false, None, || [f32::NAN, 0.0, 0.0], |_| panic!()), None);
        t.put(at + AHEAD, [0.0f32; 4]);
        assert_eq!(seat(Kind::Boat).look(&api, &mut known, 20.0, false, None, speed, |_| panic!()), None);
        assert_eq!(Seat { at: 0x10, ..seat(Kind::Boat) }.look(&api, &mut known, 20.0, false, None, speed, |_| panic!()), None);
    }

    #[test]
    fn over_a_lever() {
        let zones = |s: [u8; 10]| encode(Trigger::MultiFeedback(s));
        let (half, all) = (encode(Trigger::Feedback { position: 5, strength: 1 }), encode(Trigger::Feedback { position: 1, strength: 2 }));
        // Resistance is added in the zones that have one, in half steps while the total is low; from half of the pull
        // on if there is none.
        let halves = |h: u8| encode(Trigger::Halves([0, 0, 0, 0, 0, h, h, h, h, h]));
        assert_eq!([2, 3, 4].map(|more| Over::Heavier(more).on(half)), [4, 5, 6].map(halves), "the motors' power stays what it is while it comes and goes");
        assert_eq!(Over::Heavier(5).on(all), zones([0, 5, 5, 5, 5, 5, 5, 5, 5, 5]), "more than four steps have no halves");
        assert_eq!((Over::Heavier(4).on(FREE), Over::Heavier(9).on(FREE)), (halves(4), zones([0, 0, 0, 0, 0, 5, 5, 5, 5, 5])));
        assert_eq!(Over::Heavier(1).on(halves(1)), halves(2), "of halves, too");
        assert_eq!([half, all, FREE].map(|lever| Over::Heavier(0).on(lever)), [half, all, FREE], "no weight at all is no change");
        // A beat is added in all zones but the first; the constant part is added as with `Heavier`.
        assert_eq!([Over::Beat(0, 6).on(FREE), Over::Beat(4, 6).on(FREE)], [zones([0, 3, 3, 3, 3, 3, 3, 3, 3, 3]), zones([0, 3, 3, 3, 3, 5, 5, 5, 5, 5])]);
        assert_eq!(Over::Beat(2, 2).on(half), zones([0, 1, 1, 1, 1, 3, 3, 3, 3, 3]));
        assert_eq!([Over::Held(4, 8).on(half), Over::Held(2, 2).on(all)], [zones([0, 2, 2, 2, 2, 3, 3, 3, 3, 5]), zones([0, 3, 3, 3, 3, 3, 3, 3, 3, 3])]);
        // A click changes only its own zone, and no effect exceeds the maximum of the controller.
        assert_eq!(Over::Click(6).on(half), zones([0, 0, 3, 0, 0, 1, 1, 1, 1, 1]));
        assert_eq!(Over::Heavier(99).on(all), zones([0, 8, 8, 8, 8, 8, 8, 8, 8, 8]));
        // A minimum resistance is the same in all zones from the given one on; zones that are stronger already remain
        // unchanged.
        assert_eq!([Over::Stiff(1, 6).on(half), Over::Stiff(7, 6).on(FREE), Over::Stiff(1, 2).on(all)], [zones([0, 3, 3, 3, 3, 3, 3, 3, 3, 3]), zones([0, 0, 0, 0, 0, 0, 0, 3, 3, 3]), all]);
        // A lever that vibrates or has a wall is not changed, except by `Free` and by an effect in place of the lever.
        for own in [encode(Trigger::MultiVibration { frequency: 20, amplitudes: [3; 10] }), encode(Trigger::Weapon { start: 2, end: 5, strength: 4 })] {
            assert_eq!((Over::Heavier(4).on(own), Over::Beat(4, 4).on(own), Over::Held(4, 8).on(own), Over::Click(4).on(own), Over::Free.on(own)), (own, own, own, own, FREE));
        }
        assert_eq!(thump(12).on(half), encode(Trigger::MultiVibration { frequency: 10, amplitudes: [8; 10] }));
        // A tick is a single stroke of the motor if the finger only rests on the lever.
        assert_eq!([tick(6, 0), tick(6, 120)], [Over::Instead(Trigger::MultiVibration { frequency: 25, amplitudes: [3; 10] }), Over::Beat(0, 6)]);
    }

    #[test]
    fn nothing_is_read_for_what_is_not_chosen() {
        let one = |i: usize| {
            let is = |at: usize| u8::from(i == at);
            Set { rotor: is(0), skids: is(1), shudder: is(2), lost: is(3), stall: is(4), wheels: is(5), load: is(6), spool: is(7), waves: is(8), hump: is(9), gear: is(10), aground: is(11) }
        };
        let kinds = [Kind::Helicopter, Kind::Plane, Kind::Boat, Kind::Motorcycle, Kind::Other, Kind::Bicycle];
        for i in 0..12 {
            assert_eq!(kinds.map(|kind| one(i).any(Some(kind))), [i < 4 || i == 6, (4..8).contains(&i), i >= 8, i >= 8, false, false], "{i}");
        }
        assert!(kinds.iter().all(|&kind| !Set::NONE.any(Some(kind)) && Set::ALL.any(Some(kind)) == !matches!(kind, Kind::Other | Kind::Bicycle) && !Set::ALL.any(None)));
    }
}
