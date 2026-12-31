//! Pedal effects for cars and motorcycles: a wall at the grip limit of the tyres (grip.rs; not on the brake lever of a
//! motorcycle, which is an even spring), the pedals of a dead engine
//! and of one that catches, separate pedals for each type of vehicle, the air brakes of trucks, kerbs and flat tyres,
//! the lifted wheels of a motorcycle, the idle of a chopper, and nitrous injection. The pedals of a dead engine and of one
//! that catches are always there. Each of the others is a separate option and costs nothing while it is off.
//!
//! The front wheels correspond to L2 and the rear wheels to R2: what the vehicle drives over is felt in L2 first, then
//! in R2.
//!
//! Priority, from highest to lowest:
//!
//! - a crash
//! - the engine catching
//! - the starter
//! - a gear change, the limiters, spinning wheels, a landing, and the ABS
//! - the beginning of a nitrous injection
//! - the landing of a lifted wheel, a kerb, a flat tyre, the air brakes, and the idle
//! - the shape of the pedals, applied in this order: that of the vehicle type, that of a dead engine, the resistance
//!   added by a nitrous injection, the wall
//!
//! As long as the engine runs, a notch of the speed limiter on R2 (limiter.rs) keeps its position and shape: the pedal under it does not fade, and
//! no wall is placed before it, next to it or while it holds the finger.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::feel::{Bytes, FREE};
use crate::grip::WHEELS;
use crate::ground::{Wheel, Works};
use crate::ride::Kind;
use crate::telemetry::Engine;
use crate::trigger::{self as t, Intensity, Trigger};
use crate::vh::Api;
use crate::wheels::{Comes, Spring, least};

/// Whether this is a diagnostic build.
const TEST: bool = option_env!("ET_TEST").is_some();

const L2: usize = 0;
const R2: usize = 1;
/// Position (of 255) below which a trigger counts as released.
const LET_GO: u8 = 25;

/// The options for these effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Set {
    /// Wall at the grip limit, on the brake and on the throttle of a car, and on the throttle of a motorcycle: 0 off, 1
    /// light to 3 strong.
    pub edge: u8,
    /// Whether the brake and the throttle depend on the type of the car; and the same for a motorcycle.
    pub own: [bool; 2],
    pub bike_own: [bool; 2],
    /// Release of a truck's air brakes when L2 is released: 0 off, 1 light to 3 strong. The options below have the same
    /// levels.
    pub air: u8,
    /// A wheel that is compressed by a kerb or a pothole; and a flat tyre, felt once per revolution. For cars and
    /// motorcycles.
    pub kerbs: u8,
    pub flat: u8,
    /// Landing of a motorcycle's lifted wheel. While the front wheel is up, the throttle has no resistance; while the
    /// rear wheel is up, the brake has none.
    pub lifts: u8,
    /// Idle of a stationary chopper.
    pub idle: u8,
    /// Nitrous injection (nitrous.rs): a push against the finger as it begins, and a heavier throttle while it lasts. For cars and
    /// motorcycles.
    pub nitrous: u8,
    /// The resistance fades while a pedal is held still (rest.rs), and the brake is firm only in the last third of its
    /// travel. For cars and motorcycles.
    pub rest: bool,
}

impl Set {
    fn owns(&self, bike: bool) -> [bool; 2] {
        if bike { self.bike_own } else { self.own }
    }
}

// ---- Vehicle type ------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Sort {
    /// Pedals as configured by the other options.
    #[default]
    Usual,
    /// A large, old engine with few gears: a long, soft brake that becomes hard at its end, and a throttle that opens
    /// in two stages.
    Old,
    /// A short, firm brake, and a light throttle that responds at once.
    Sport,
    /// Trucks and buses.
    Heavy,
    /// A throttle without steps, and a brake that is light at first, where the motor brakes, and then firm.
    Electric,
    Chopper,
    SportBike,
    /// Scooters and dirt bikes.
    LightBike,
}

/// Criterion for an electric motor: a single gear, and a higher maximum engine speed than a piston engine reaches.
pub(crate) fn electric(e: &Engine) -> bool {
    e.top == 1 && e.redline > 8000.0
}

/// Type of a vehicle by its engine and its top speed (m/s). `runs`: whether the engine has been on for a while. Unknown
/// values do not affect the result.
fn sort(bike: bool, heavy: bool, engine: Option<Engine>, runs: bool, top: f32) -> Sort {
    let Some(e) = engine else { return if heavy && !bike { Sort::Heavy } else { Sort::Usual } };
    match bike {
        true if e.redline < 7000.0 => Sort::Chopper,
        true if e.redline >= 10_500.0 && top > 55.0 => Sort::SportBike,
        true => Sort::LightBike,
        _ if heavy => Sort::Heavy,
        // Or an engine that is on without turning.
        _ if electric(&e) || runs && e.rpm < 50.0 => Sort::Electric,
        _ if (1..=4).contains(&e.top) && e.redline <= 5600.0 => Sort::Old,
        _ if e.redline >= 7000.0 || top >= 64.0 => Sort::Sport,
        _ => Sort::Usual,
    }
}

impl Sort {
    /// Resistance per zone of L2 and R2 at medium strength, in half steps of the controller. None: as configured by the
    /// other options.
    fn shapes(self) -> Option<[[u8; 10]; 2]> {
        Some(match self {
            Self::Usual => return None,
            Self::Old => [[0, 0, 0, 1, 2, 3, 4, 6, 9, 12], [0, 0, 1, 1, 1, 1, 5, 3, 3, 3]],
            Self::Sport => [[0, 3, 6, 8, 8, 9, 10, 10, 10, 10], [1, 1, 1, 1, 1, 1, 1, 1, 2, 2]],
            // The gas is held down for long distances: its resistance is low.
            Self::Heavy => [[1, 2, 3, 4, 5, 6, 7, 8, 10, 12], [0, 0, 1, 1, 1, 1, 1, 2, 2, 2]],
            Self::Electric => [[0, 1, 1, 1, 1, 1, 5, 6, 7, 8], [1; 10]],
            Self::Chopper => [[0, 1, 1, 2, 3, 4, 5, 6, 7, 8], [1, 2, 2, 2, 2, 2, 3, 3, 3, 3]],
            Self::SportBike => [[0, 0, 1, 2, 3, 4, 5, 6, 7, 8], [1; 10]],
            Self::LightBike => [[0, 0, 0, 1, 2, 2, 3, 3, 4, 4], [0, 0, 0, 0, 0, 1, 1, 1, 1, 1]],
        })
    }

    /// The same at the given strength, encoded for the controller. `hot`: what the heat of the brakes changes on L2.
    fn pedals(self, strength: Intensity, hot: crate::heat::Hot) -> Option<[Bytes; 2]> {
        let by = match strength {
            Intensity::Strong | Intensity::Hard => 1.5,
            Intensity::Medium => 1.0,
            Intensity::Weak => 0.6,
            Intensity::Off => 0.0,
        };
        let encoded = |zones: [u8; 10]| {
            let halves = zones.map(|h| (f32::from(h) * by).round() as u8);
            // Half steps exist only up to half of the controller's maximum strength.
            t::encode(if halves.iter().all(|&h| h <= 8) { Trigger::Halves(halves) } else { Trigger::MultiFeedback(halves.map(|h| h.div_ceil(2).min(8))) })
        };
        self.shapes().map(|[brake, gas]| [t::softer(encoded(t::later(brake, hot.longer)), hot.lighter), encoded(gas)])
    }
}

// ---- Engine ------------------------------------------------------------------

/// Tracks from frame to frame whether the engine is running.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Life {
    /// Since when the engine has been off or dead, and since when the title has reported it as on.
    dead: Option<u64>,
    on: Option<u64>,
    /// When it last caught.
    caught: u64,
    /// How many times the brake has been pushed while the engine was dead. The first time uses up the pressure left in
    /// the servo.
    pushes: u8,
    down: bool,
}

/// The engine has to be dead for this long (ms), so that a single wrong reading has no effect.
const SURE: u64 = 120;

impl Life {
    const NEW: Self = Self { dead: None, on: None, caught: 0, pushes: 0, down: false };

    /// Processes one frame. `brake`: position of L2. Returns whether the engine has just caught.
    fn step(&mut self, engine: Option<Engine>, brake: u8, ms: u64) -> bool {
        let Some(e) = engine else {
            *self = Self { caught: self.caught, ..Self::NEW };
            return false;
        };
        self.on = e.on.then(|| self.on.unwrap_or(ms));
        // Whether the engine turns by itself; an electric motor is ready at once. An engine that is on without turning
        // is also taken to be running after a while, but the time at which it started is not known.
        let turns = e.on && (e.rpm >= 0.5 * e.idle || electric(&e));
        let lives = turns || self.runs(ms);
        if !lives {
            self.dead.get_or_insert(ms);
        }
        if self.dead() {
            let down = if self.down { brake >= LET_GO } else { brake > 100 };
            self.pushes = self.pushes.saturating_add(u8::from(self.down && !down));
            self.down = down;
        }
        let caught = turns && self.dead.is_some_and(|since| ms.saturating_sub(since) >= SURE);
        if lives {
            (self.dead, self.pushes, self.down) = (None, 0, false);
        }
        if caught {
            self.caught = ms;
        }
        caught
    }

    fn dead(&self) -> bool {
        self.dead.is_some()
    }

    /// Whether the engine has been on for a while (2 s), so that starting it is over.
    fn runs(&self, ms: u64) -> bool {
        self.on.is_some_and(|since| ms.saturating_sub(since) > 2000)
    }
}

/// Knock when the engine catches: delay after the detection, as the actuators in the grips respond later, and duration
/// (ms).
const KNOCKS: [u64; 2] = [22, 72];
const CATCHES: Trigger = Trigger::MultiVibration { frequency: 11, amplitudes: [4; 10] };
/// Brake without servo pressure: it can hardly be moved.
const STONE: Trigger = Trigger::MultiFeedback([0, 5, 8, 8, 8, 8, 8, 8, 8, 8]);

// ---- Air brakes --------------------------------------------------------------

/// The air that held the brakes escapes when the pedal comes up. The further the pedal was pushed, the longer this
/// takes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Air {
    since: Option<u64>,
    most: u8,
    out: Option<(u64, u8)>,
}

/// Position that L2 has to reach, and how long it has to be held there (ms).
const HELD: (u8, u64) = (80, 350);

impl Air {
    fn step(&mut self, brake: u8, ms: u64) {
        if brake >= HELD.0 {
            self.since.get_or_insert(ms);
            (self.most, self.out) = (self.most.max(brake), None);
        } else if brake < LET_GO {
            if self.since.take().is_some_and(|since| ms.saturating_sub(since) >= HELD.1) {
                self.out = Some((ms, self.most));
            }
            self.most = 0;
        }
    }

    /// Current strength, 0 to 1: highest at the start, zero after 0.3 to 0.5 s.
    fn now(&self, ms: u64) -> f32 {
        let Some((at, most)) = self.out else { return 0.0 };
        let (age, long) = (ms.saturating_sub(at) as f32, 220.0 + 1.2 * f32::from(most));
        (1.0 - age / long).max(0.0)
    }
}

/// The escaping air as a fast vibration: its frequency (Hz), and its amplitude at each level of the option.
const HISSES: u8 = 46;
const HARD: [f32; 4] = [0.0, 2.4, 4.2, 6.6];

// ---- Wheels ------------------------------------------------------------------

/// Minimum strength of a compression of the wheel (0 to 1). Weaker ones come from the road surface, which is left to
/// the actuators in the grips.
const KERB: f32 = 0.42;
/// The same on unpaved ground, and the minimum time between two of them there (ms).
const DITCH: (f32, u64) = (0.90, 1000);
/// Duration of a thump, and minimum time between two on the same trigger, unless the second one is stronger (ms). It starts
/// when the grips move ([`later`]).
const THUMPS: [u64; 2] = [40, 130];
/// Time from the detection of an event at a wheel until the block of the haptics that contains it is output (µs).
const BLOCK: u64 = 3_000;

/// Time from the detection of an event until the grips move with it, less the time that a trigger needs for a command (ms).
fn later() -> u64 {
    if !crate::haptics::plays() {
        return 0;
    }
    ((BLOCK + crate::haptics::recoil::palm()).saturating_sub(crate::haptics::recoil::finger()) / 1000).min(80)
}
/// Strength of a thump (of 8) at each level of the option, minimum and maximum. A strength of 1 is not perceptible.
const THUMP: [[f32; 2]; 4] = [[0.0; 2], [2.0, 3.0], [3.0, 5.0], [4.0, 8.0]];

/// A thump on a trigger: time of its detection, and strength (1 to 8).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Thump {
    at: u64,
    hard: u8,
}

/// Highest strength that the triggers' motors reach with half of their power.
const WEAKER: u8 = 4;

impl Thump {
    /// Registers a thump. `level`: level of the option; `hard`: strength, 0 to 1.
    fn hits(&mut self, level: u8, hard: f32, ms: u64) {
        let [least, most] = THUMP[usize::from(level.min(3))];
        let hard = (least + (most - least) * hard.clamp(0.0, 1.0)).round() as u8;
        if hard > 0 && (ms.saturating_sub(self.at) >= THUMPS[1] || hard > self.hard) {
            *self = Self { at: ms, hard };
        }
    }

    /// `later`: when it starts after its detection (ms).
    fn now(&self, ms: u64, later: u64) -> u8 {
        if (later..later + THUMPS[0]).contains(&ms.saturating_sub(self.at)) { self.hard } else { 0 }
    }
}

/// Phase of a rotating part, a wheel or an engine: progress of the current revolution, time since it began (s),
/// revolutions per second, and the time of these values. The phase continues without a jump when the speed changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Turns {
    turned: f32,
    age: f32,
    often: f32,
    at: u64,
}

impl Turns {
    const NONE: Self = Self { turned: 0.0, age: 0.0, often: 0.0, at: 0 };

    /// Sets the revolutions per second from now on. None: no rotation, or unknown.
    fn step(&mut self, often: Option<f32>, ms: u64) {
        let Some(often) = often.filter(|o| o.is_finite()) else {
            *self = Self::NONE;
            return;
        };
        let [turned, age] = self.later(ms);
        *self = Self { turned, age, often: often.abs(), at: ms };
    }

    /// The first two of these values at the time `ms`.
    fn later(&self, ms: u64) -> [f32; 2] {
        let since = ms.saturating_sub(self.at).min(500) as f32 / 1000.0;
        let turned = self.turned + self.often * since;
        if turned < 1.0 { [turned, self.age + since] } else { [turned.fract(), turned.fract() / self.often] }
    }

    /// Time since the current revolution began (s). None: there is hardly any rotation.
    fn now(&self, ms: u64) -> Option<f32> {
        (self.often >= 0.3).then(|| self.later(ms)[1])
    }
}

/// Pulse of a flat tyre: its duration (s); the revolutions per second up to which the pulses can be told apart, and
/// those at which they have faded out completely; and its strength at each level of the option.
const FLOPS: f32 = 0.045;
const OFTEN: [f32; 2] = [8.0, 12.0];
const FLOPPY: [f32; 4] = [0.0, 2.0, 3.0, 5.0];

/// Current strength of a flat tyre's pulse at this rotation.
fn flops(level: u8, turns: &Turns, ms: u64) -> u8 {
    let fades = ((OFTEN[1] - turns.often) / (OFTEN[1] - OFTEN[0])).clamp(0.0, 1.0);
    turns.now(ms).filter(|&now| now < FLOPS).map_or(0, |_| (FLOPPY[usize::from(level.min(3))] * fades).round() as u8)
}

/// The two wheels of a motorcycle: since when each has been off the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Lifts {
    up: [Option<u64>; 2],
}

/// Minimum time for which a wheel has to be off the ground (ms), which excludes bumps; and the time from which on it
/// lands with full strength.
const UP: [u64; 2] = [180, 1400];

impl Lifts {
    /// `touch`: whether the front and the rear wheel touch the ground. Returns the strength (0 to 1) for each wheel
    /// that has just landed.
    fn step(&mut self, touch: [bool; 2], ms: u64) -> [Option<f32>; 2] {
        std::array::from_fn(|i| {
            if !touch[i] {
                self.up[i].get_or_insert(ms);
                return None;
            }
            let was = ms.saturating_sub(self.up[i].take()?);
            (was >= UP[0]).then(|| 0.3 + 0.7 * ((was - UP[0]) as f32 / (UP[1] - UP[0]) as f32).min(1.0))
        })
    }

    /// Whether only the front wheel is up, and whether only the rear wheel is up.
    fn now(&self, ms: u64) -> [bool; 2] {
        let up = self.up.map(|since| since.is_some_and(|since| ms.saturating_sub(since) >= UP[0]));
        [up[0] && self.up[1].is_none(), up[1] && self.up[0].is_none()]
    }
}

/// Beats of a two-cylinder engine, which fires twice in quick succession and then pauses. For each beat: its time after
/// the start of the cycle of two revolutions (s), and how much stronger it is than the level of the option.
const POTATO: [(std::ops::Range<f32>, u8); 2] = [(0.0..0.026, 1), (0.052..0.076, 0)];

/// Current strength of a chopper's idle. `engine`: its rotation, with two revolutions counted as one.
fn idles(level: u8, engine: &Turns, ms: u64) -> u8 {
    let beat = engine.now(ms).and_then(|now| POTATO.iter().find(|(beat, _)| beat.contains(&now)));
    beat.filter(|_| level > 0).map_or(0, |(_, more)| level.min(3) + more)
}

// ---- Output to the triggers --------------------------------------------------

/// State at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Now {
    /// Zones of the walls at the grip limit, on L2 and R2.
    pub walls: [Option<u8>; 2],
    pub sort: Sort,
    /// The engine is off or dead; the brake has been pushed since; the engine is just catching; it caught less than 3 s
    /// ago, so that the title's effect of the starter no longer applies.
    pub dead: bool,
    pub stone: bool,
    pub catches: bool,
    pub runs: bool,
    /// Strength of the air escaping from the brakes, 0 to 1.
    pub air: f32,
    /// For the front wheels (L2) and the rear wheels (R2): current strength of a thump and of a flat tyre's pulse (0 to
    /// 8); and whether the trigger has no resistance, because the motorcycle's other wheel is up.
    pub thumps: [u8; 2],
    pub flops: [u8; 2],
    pub light: [bool; 2],
    /// Current strength of a chopper's idle.
    pub idles: u8,
    /// Whether nitrous is being injected, and the current strength of the push at its beginning.
    pub burns: bool,
    pub kick: u8,
}

/// Current function of the triggers, as determined in feel.rs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Is {
    pub bike: bool,
    /// Whether L2 is the brake and R2 the throttle: neither used for a gun or for reversing, nor taken by another
    /// effect of the title's.
    pub brake: bool,
    pub gas: bool,
    /// Whether the title's own effect is selected for the throttle.
    pub theirs: bool,
    /// The speed limiter's notch on R2: its strength (1 or 2) and its zone; and whether it holds the finger.
    pub notch: Option<(u8, u8)>,
    pub rests: bool,
    /// Whether the ABS pulses on L2.
    pub abs: bool,
    pub strength: Intensity,
    /// How far the resistance of each pedal has faded, in steps of rest.rs.
    pub gone: [u8; 2],
    /// What the heat of the brakes changes on L2 (heat.rs).
    pub hot: crate::heat::Hot,
}

/// How much stronger a wall is than the pedal's resistance, at each level of the option (steps of the controller).
const ABOVE: [u8; 4] = [0, 2, 3, 4];
/// The brake has no wall that breaks, as that feels like the trigger of a gun: it becomes firmer by this much (steps of the
/// controller) from the grip limit on.
const FIRMER: [u8; 4] = [0, 1, 1, 2];

/// Resistance added to the throttle during a nitrous injection, at each level of the option (half steps of the controller).
const BURNS: [u8; 4] = [0, 1, 2, 4];
/// Strength of the push at its beginning, at each level, and its duration (ms).
const KICKS: [u8; 4] = [0, 3, 5, 8];
const KICK_MS: u64 = 60;

/// Strength of the push `since` ms after the beginning of an injection.
fn kick(level: u8, since: u64) -> u8 {
    if since < KICK_MS { KICKS[usize::from(level.min(3))] } else { 0 }
}

/// Sets the shapes of the two pedals in `raw`. They are made for the configured strength and therefore also entered in
/// `fit`, so that they are not scaled again.
pub(crate) fn shape(raw: &mut [Option<Bytes>; 2], fit: &mut [Option<Bytes>; 2], now: &Now, o: &Set, is: Is) {
    let pedal = [is.brake, is.gas];
    let own = now.sort.pedals(is.strength, is.hot);
    for i in [L2, R2].into_iter().filter(|&i| pedal[i]) {
        let was = raw[i];
        // A vibration that the title requests there remains.
        if was.is_some_and(|b| t::shakes(&b)) {
            continue;
        }
        let own = own.filter(|_| o.owns(is.bike)[i]);
        let notch = is.notch.filter(|_| i == R2);
        if let Some(own) = own {
            raw[i] = Some(notch.map_or(own[i], |(level, zone)| t::notched(own[i], level, zone)));
        }
        // The title's own effect does not fade, and neither does a pedal with a notch: each step would move the trigger under the finger.
        let gone = if notch.is_some() || i == R2 && is.theirs && own.is_none() { 0 } else { is.gone[i] };
        // While the engine is off or dead, the throttle has no resistance, and the brake of a car is rigid once it has been pushed.
        if now.dead {
            if i == R2 {
                raw[i] = Some(FREE);
            } else if now.stone && !is.bike {
                raw[i] = Some(t::encode(STONE));
            }
        }
        // The brake lever of a motorcycle is the same spring at any time: it does not become light while the rear wheel is
        // up, it is not made late, and it has no edge at the grip limit.
        let lever = is.bike && i == L2;
        let light = now.light[i] && is.bike && !lever && notch.is_none();
        if light {
            raw[i] = Some(FREE);
        }
        // The rigid brake of a dead engine stays as it is, and so does the wall below.
        if raw[i] != Some(t::encode(STONE)) && (gone > 0 || i == L2 && o.rest) {
            let pedal = raw[i].unwrap_or(FREE);
            let pedal = if raw[i] == was && fit[i] != was { t::scale_encoded(pedal, is.strength) } else { pedal };
            let pedal = if i == L2 && o.rest && !lever { t::late(pedal) } else { pedal };
            raw[i] = Some(t::faded(pedal, gone, crate::rest::STEPS));
        }
        // The injection adds to the pedal, also to one that has faded.
        if i == R2 && now.burns && o.nitrous > 0 && !light && !now.dead && !is.rests {
            let pedal = raw[i].unwrap_or(FREE);
            let pedal = if raw[i] == was && fit[i] != was { t::scale_encoded(pedal, is.strength) } else { pedal };
            raw[i] = Some(crate::craft::Over::Heavier(BURNS[usize::from(o.nitrous.min(3))]).on(pedal));
        }
        // No wall in these cases: the ABS pulses, as the wheels are past the limit already; the brake is rigid; the
        // engine is dead and drives no wheel; the notch holds the finger; or the wall would be before the notch, where it moves while the finger
        // presses against it, or next to it, as the two would merge.
        let none = light || if i == L2 { is.abs || raw[i] == Some(t::encode(STONE)) } else { now.dead };
        let near = |zone: u8| notch.is_some_and(|(_, at)| is.rests || zone <= at + 1);
        if let Some(zone) = now.walls[i].filter(|&zone| o.edge > 0 && !none && !lever && !near(zone)) {
            let pedal = raw[i].unwrap_or(FREE);
            let pedal = if raw[i] == was && fit[i] != was { t::scale_encoded(pedal, is.strength) } else { pedal };
            let level = usize::from(o.edge.min(3));
            raw[i] = Some(if i == L2 { t::firmed(pedal, zone, FIRMER[level]) } else { t::walled(pedal, zone, ABOVE[level]) });
        }
        if raw[i] != was {
            fit[i] = raw[i];
        }
    }
}

/// Frequency of a thump and of a flat tyre's pulse (Hz), so low that each is felt as a single push; and frequency of
/// the idle's beats.
const PUSHES: u8 = 10;
const BEATS: u8 = 40;

/// Applies the momentary effects over the pedals. `guns`: whether the trigger is used for a gun; `busy`: a gear change
/// is active; `pulls`: positions of the triggers.
pub(crate) fn moments(raw: &mut [Option<Bytes>; 2], now: &Now, o: &Set, guns: [bool; 2], busy: bool, pulls: [u8; 2]) {
    let buzz = |frequency: u8, hard: u8| Some(t::encode(Trigger::MultiVibration { frequency, amplitudes: [hard.min(8); 10] }));
    let air = (HARD[usize::from(o.air.min(3))] * now.air).ceil() as u8;
    for i in [L2, R2] {
        // A vibration that is already there has priority.
        if guns[i] || busy || raw[i].is_some_and(|b| t::shakes(&b)) {
            continue;
        }
        if i == R2 && now.kick > 0 {
            raw[i] = buzz(PUSHES, now.kick);
        } else if now.thumps[i] > 0 {
            raw[i] = buzz(PUSHES, now.thumps[i]);
        } else if now.flops[i] > 0 {
            // While the pedal is pressed, its resistance remains, and the pulse is added to it.
            let back = crate::craft::Over::Beat(0, 2 * now.flops[i]);
            raw[i] = if pulls[i] >= LET_GO { Some(back.on(raw[i].unwrap_or(FREE))) } else { buzz(PUSHES, now.flops[i]) };
        } else if i == L2 && air > 0 {
            raw[i] = buzz(HISSES, air);
        } else if i == R2 && now.idles > 0 {
            raw[i] = buzz(BEATS, now.idles);
        }
    }
    if now.catches && !guns[R2] {
        raw[R2] = Some(t::encode(CATCHES));
    }
}

// ---- Input -------------------------------------------------------------------

struct Drive {
    model: u64,
    sort: Sort,
    /// Whether the type was determined with the engine running, which makes it final.
    sure: bool,
    life: Life,
    air: Air,
    springs: [Spring; WHEELS],
    comes: [Comes; WHEELS],
    ditch: u64,
    thumps: [Thump; 2],
    flops: [Turns; 2],
    lifts: Lifts,
    /// Rotation of a stationary chopper's engine at idle, with two revolutions counted as one.
    idles: Turns,
    lines: u32,
}

impl Drive {
    const fn new(model: u64) -> Self {
        Self {
            model, sort: Sort::Usual, sure: false, life: Life::NEW, air: Air { since: None, most: 0, out: None }, springs: [Spring::NEW; WHEELS], comes: [Comes::NEW; WHEELS], ditch: 0, thumps: [Thump { at: 0, hard: 0 }; 2],
            flops: [Turns::NONE; 2], lifts: Lifts { up: [None; 2] }, idles: Turns::NONE, lines: 0,
        }
    }

    /// Evaluates the wheels for the enabled options.
    fn wheels(&mut self, wheels: &[Option<(Wheel, Works)>; WHEELS], o: &Set, bike: bool, flat: [bool; 2], ms: u64) {
        let there = || wheels.iter().enumerate().filter_map(|(i, w)| w.as_ref().map(|w| (i, &w.0, &w.1)));
        let [ends @ .., many] = there().fold([f32::MAX, f32::MIN, 0.0], |[rear, front, n], (_, w, _)| [rear.min(w.place[1]), front.max(w.place[1]), n + 1.0]);
        if many < 2.0 {
            (self.flops, self.lifts) = ([Turns::NONE; 2], Lifts::default());
            return;
        }
        // Wheels ahead of the middle are front wheels.
        let middle = (ends[0] + ends[1]) / 2.0;
        let axle = |w: &Wheel| if w.place[1] > middle { L2 } else { R2 };
        for (i, w, _) in there() {
            let now = ms as f64 / 1000.0;
            // The same limits as for the grips. Unpaved ground is uneven throughout: only its hardest blows count.
            let least = least(w.pace[1].abs(), self.comes[i].step(now, w))[0].max(KERB);
            let rough = self.comes[i].unpaved();
            let least = if rough { DITCH.0 } else { least };
            if let Some(hard) = self.springs[i].step(now, w.squeezed, w.stop).filter(|&hard| hard >= least && (!rough || ms.saturating_sub(self.ditch) > DITCH.1)) {
                self.ditch = ms;
                self.thumps[axle(w)].hits(o.kerbs, (hard - KERB) / (1.0 - KERB), ms);
                if TEST && self.lines < 60 {
                    self.lines += 1;
                    tracing::info!("TEST pedals: wheel {i} at {:.1} m is knocked in, {hard:.2}, at {:.1} m/s", w.place[1], w.pace[1]);
                }
            }
        }
        let mut often = [None; 2];
        there().filter(|(_, w, _)| flat[axle(w)]).for_each(|(_, wheel, works)| often[axle(wheel)] = Some(wheel.pace[1] / (std::f32::consts::TAU * works.high)));
        self.flops.iter_mut().zip(often).for_each(|(flop, often)| flop.step(often.filter(|_| o.flat > 0), ms));
        if bike && o.lifts > 0 {
            let touch = [L2, R2].map(|end| there().any(|(_, w, _)| axle(w) == end && w.touching));
            for (thump, down) in self.thumps.iter_mut().zip(self.lifts.step(touch, ms)) {
                if let Some(hard) = down {
                    thump.hits(o.lifts, hard, ms);
                }
            }
        } else {
            self.lifts = Lifts::default();
        }
    }
}

static DRIVE: Mutex<Drive> = Mutex::new(Drive::new(0));
/// Flat tyres at the last query by the script, as bits: 1 front, 2 rear.
static FLAT: AtomicU8 = AtomicU8::new(0);
/// IS_VEHICLE_TYRE_BURST (vehicle, wheel index, completely) -> bool. Wheels 0 and 1 are the front ones, 2 to 5 the
/// others. Interval of the queries (ms).
pub(crate) const BURST: u64 = 0x0522_993D_5719_2214;
const ASKS: u64 = 250;
/// Set by the script: the model of the player's vehicle (also in `LAST`), its top speed (m/s), and whether the
/// handbrake is on. `MODEL` is 0 from the moment the player gets out until the script has processed the next vehicle,
/// so that data of the next vehicle is not attributed to the last one.
static MODEL: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);
static TOP: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
static HAND: AtomicBool = AtomicBool::new(false);
/// Time of the last frame, which becomes old in the pause menu; and whether the player was in a car or on a motorcycle in
/// it.
static AT: AtomicU64 = AtomicU64::new(0);
static IN: AtomicBool = AtomicBool::new(false);

pub(crate) fn ticks() -> u64 {
    // SAFETY: only reads the clock.
    unsafe { GetTickCount64() }
}

pub(crate) fn model() -> u64 {
    MODEL.load(Relaxed)
}

pub(crate) fn hand() -> bool {
    HAND.load(Relaxed)
}

/// Called by the script when the player is in another vehicle, with its model and its top speed (m/s).
pub(crate) fn gets_in(model: u64, top: f32) {
    (LAST.store(model, Relaxed), TOP.store(top.to_bits(), Relaxed));
}

/// Called by the script every frame in a vehicle.
pub(crate) fn poll(api: &Api, vehicle: [u64; 2]) {
    asks(api, vehicle, &crate::settings::options().drive, ticks());
}

fn asks(api: &Api, vehicle: [u64; 2], o: &Set, ms: u64) {
    MODEL.store(LAST.load(Relaxed), Relaxed);
    let hand = o.edge > 0 && api.has(crate::abs::HANDBRAKE) && api.ask(crate::abs::HANDBRAKE, &vehicle)[0] & 0xFF != 0;
    HAND.store(hand, Relaxed);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    if o.flat == 0 || !api.has(BURST) {
        FLAT.store(0, Relaxed);
    } else if ms.saturating_sub(ASKED.load(Relaxed)) >= ASKS {
        ASKED.store(ms, Relaxed);
        let flat = |wheels: std::ops::Range<u64>| wheels.into_iter().any(|i| api.ask(BURST, &[vehicle[0], vehicle[1], i, 0])[0] & 0xFF != 0);
        let now = u8::from(flat(0..2)) | u8::from(flat(2..6)) << 1;
        if FLAT.swap(now, Relaxed) != now {
            tracing::info!("pedals: a flat tyre: {}", ["none", "in front", "behind", "in front and behind"][usize::from(now)]);
        }
    }
}

/// The vehicle in one frame.
#[derive(Clone, Copy, Debug)]
struct Look {
    ms: u64,
    bike: bool,
    heavy: bool,
    engine: Option<Engine>,
    /// Whether it is stationary.
    stands: bool,
    /// Positions of L2 and R2.
    pulls: [u8; 2],
}

/// Called every frame by the hook in the title's vehicle code (title.rs), on the title's thread. `vehicle`: the title's
/// vehicle object.
pub(crate) fn frame(vehicle: usize) {
    let o = crate::settings::options().drive;
    let kind = crate::ride::kind().unwrap_or(Kind::Other);
    if !matches!(kind, Kind::Other | Kind::Motorcycle) || crate::ride::jetski() {
        clear();
        return;
    }
    let is = Look {
        ms: ticks(), bike: kind == Kind::Motorcycle, heavy: crate::ride::heavy(), engine: crate::telemetry::engine(), stands: crate::ride::speed().is_some_and(|speed| speed < 0.5),
        pulls: crate::pad::for_triggers().1,
    };
    goes(&o, &is, || crate::ground::wheels_at_work(vehicle));
}

/// Processes one frame. The wheels are read only if one of the options needs them, and only once for all of them.
fn goes(o: &Set, is: &Look, wheels: impl FnOnce() -> [Option<(Wheel, Works)>; WHEELS]) {
    let Look { ms, bike, engine, .. } = *is;
    let (edges, flat) = (o.edge > 0 && model() != 0, if o.flat > 0 { FLAT.load(Relaxed) } else { 0 });
    let wheels = if edges || o.kerbs > 0 || flat != 0 || bike && o.lifts > 0 { wheels() } else { [None; WHEELS] };
    if edges {
        crate::grip::frame(&wheels, ms, is.pulls, engine);
    } else {
        crate::grip::clear();
    }
    let mut slot = DRIVE.lock().unwrap_or_else(|e| e.into_inner());
    let d = &mut *slot;
    if d.model != model() || !IN.load(Relaxed) {
        *d = Drive::new(model());
    }
    let caught = d.life.step(engine, is.pulls[L2], ms);
    if caught && TEST {
        tracing::info!("TEST pedals: the engine catches: {engine:?}");
    }
    // The type is determined again in every frame until the engine has run for a while.
    if !d.sure && (o.owns(bike) != [false; 2] || bike && o.idle > 0) {
        let runs = engine.is_some() && d.life.runs(ms);
        let sort = sort(bike, is.heavy, engine, runs, f32::from_bits(TOP.load(Relaxed)));
        if sort != d.sort || runs {
            tracing::info!("pedals: {sort:?}{}", if runs { "" } else { ", so far" });
        }
        (d.sort, d.sure) = (sort, runs);
    }
    if o.air > 0 && is.heavy && !bike {
        d.air.step(is.pulls[L2], ms);
    } else {
        d.air = Air::default();
    }
    d.wheels(&wheels, o, bike, [flat & 1 != 0, flat & 2 != 0], ms);
    let beats = engine.filter(|e| bike && o.idle > 0 && is.stands && d.sort == Sort::Chopper && e.on && (300.0..1.8 * e.idle).contains(&e.rpm));
    // Limited, because faster beats cannot be told apart.
    d.idles.step(beats.map(|e| e.rpm.min(1100.0) / 120.0), ms);
    (AT.store(ms, Relaxed), IN.store(true, Relaxed));
}

/// Resets the state: the player is not in such a vehicle.
pub(crate) fn clear() {
    MODEL.store(0, Relaxed);
    if IN.swap(false, Relaxed) {
        crate::grip::clear();
    }
}

/// Whether L2 has a wall at the point where the wheels begin to lock. The deceleration is then no criterion for the ABS
/// (abs.rs): at the wall, the vehicle decelerates as hard as it can while the wheels still roll. Neither is it one for a
/// motorcycle, which decelerates harder than that in every stop.
pub(crate) fn tells_the_brake() -> bool {
    if crate::ride::kind() == Some(Kind::Motorcycle) {
        return true;
    }
    IN.load(Relaxed) && crate::settings::options().drive.edge > 0 && crate::grip::walls(ticks())[L2].is_some()
}

/// Current state. Queried for every report that is sent to the controller.
pub(crate) fn now(pulls: [u8; 2]) -> Now {
    is(&crate::settings::options().drive, pulls, ticks())
}

fn is(o: &Set, pulls: [u8; 2], ms: u64) -> Now {
    if !IN.load(Relaxed) || ms.saturating_sub(AT.load(Relaxed)) > 400 {
        return Now::default();
    }
    let d = DRIVE.lock().unwrap_or_else(|e| e.into_inner());
    let since = ms.saturating_sub(d.life.caught);
    let injected = if o.nitrous > 0 { crate::nitrous::lasts(ms) } else { None };
    Now {
        walls: crate::grip::walls(ms),
        sort: d.sort,
        dead: d.life.dead.is_some_and(|since| ms.saturating_sub(since) >= SURE),
        stone: d.life.pushes > 0,
        catches: (KNOCKS[0]..KNOCKS[0] + KNOCKS[1]).contains(&since),
        runs: since < 3000,
        air: d.air.now(ms),
        thumps: {
            let later = later();
            if d.thumps.iter().any(|thump| thump.hard > WEAKER && ms.saturating_sub(thump.at) < later) {
                // Half of the power is not sufficient for it. It starts later than its detection, so there is time for that.
                crate::haptics::power::full((later + THUMPS[0]) as u32);
            }
            d.thumps.map(|thump| thump.now(ms, later))
        },
        // In step with the pulses in the grips, where they are rendered (haptics/tyres.rs).
        flops: [L2, R2].map(|axle| match crate::haptics::wheels::flops(axle, ms) {
            Some(now) => if now { FLOPPY[usize::from(o.flat.min(3))] as u8 } else { 0 },
            None => flops(o.flat, &d.flops[axle], ms),
        }),
        // With the front wheel up, the throttle has no resistance; with the rear wheel up, the brake.
        light: { let [front, rear] = d.lifts.now(ms); [rear, front] },
        // Only while the finger rests on the throttle.
        idles: if (3..70).contains(&pulls[R2]) { idles(o.idle, &d.idles, ms) } else { 0 },
        burns: injected.is_some(),
        kick: injected.map_or(0, |since| kick(o.nitrous, since)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feel::{Start, wanted};
    use crate::ride::Rolls;
    use crate::trigger::{Options, Style};

    const BRAKE: Trigger = Trigger::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 2, 1, 1]);

    fn engine(redline: f32, top: i32) -> Engine {
        Engine { rpm: 1000.0, redline, idle: 1000.0, gear: 1, top, on: true }
    }

    /// The default options with these pedals: the brake at medium, the throttle light from half of its travel, that of
    /// a motorcycle as light as possible.
    fn configured(drive: Set) -> Options {
        Options { drive, ..Options::default() }
    }

    fn car(drive: Now) -> crate::feel::Now {
        crate::feel::Now { in_vehicle: true, titles: [Some(BRAKE), None], rolls: Rolls::Forward, drive, ..Default::default() }
    }

    fn motorcycle(drive: Now) -> crate::feel::Now {
        crate::feel::Now { kind: Kind::Motorcycle, ..car(drive) }
    }

    fn felt(now: &crate::feel::Now, o: Options) -> [Bytes; 2] {
        wanted(now, Style::Enhanced, o).map(|b| b.unwrap())
    }

    /// Strength of each zone, in steps of the controller.
    fn steps(b: Bytes) -> [f32; 10] {
        assert!([5, 0x21, 0xA1].contains(&b[0]), "{b:?}");
        t::strengths(&b).map(|s| if b[0] == 0xA1 { f32::from(s) / 2.0 } else { f32::from(s) })
    }

    /// Data of vehicles of the title: maximum engine speed, number of gears, top speed.
    #[test]
    fn a_vehicle_is_known_by_its_engine() {
        let is = |bike, heavy, redline, gears, top| sort(bike, heavy, Some(engine(redline, gears)), true, top);
        assert_eq!([is(false, false, 6200.0, 5, 61.7), is(false, false, 6500.0, 6, 56.9), is(false, false, 6000.0, 7, 57.6), is(false, false, 6200.0, 5, 53.6)], [Sort::Usual; 4]);
        assert_eq!((is(false, false, 6750.0, 6, 65.8), is(false, false, 5200.0, 4, 59.0)), (Sort::Sport, Sort::Old));
        assert_eq!((is(true, false, 13750.0, 6, 68.0), is(true, false, 6000.0, 3, 42.4), is(true, false, 9500.0, 5, 40.0)), (Sort::SportBike, Sort::Chopper, Sort::LightBike));
        assert_eq!((is(false, true, 3000.0, 8, 35.0), is(false, false, 16000.0, 1, 60.0)), (Sort::Heavy, Sort::Electric));
        // An engine that is on without turning is electric. One that is still being started, or is not read, does not
        // determine the type.
        let still = |redline, gears, runs| sort(false, false, Some(Engine { rpm: 0.0, ..engine(redline, gears) }), runs, 60.0);
        assert_eq!((still(6000.0, 2, true), still(6200.0, 5, false)), (Sort::Electric, Sort::Usual));
        assert_eq!((sort(false, false, None, false, 80.0), sort(false, true, None, false, f32::NAN)), (Sort::Usual, Sort::Heavy));
    }

    /// The engine is off at first, is turned by the starter, catches, runs, and dies while driving.
    #[test]
    fn the_state_of_an_engine_from_the_starter_until_it_stops() {
        let e = |rpm: f32, on: bool| Some(Engine { rpm, on, ..engine(6200.0, 5) });
        let mut life = Life::NEW;
        let mut run = |from: u64, to: u64, engine: Option<Engine>, brake: u8| {
            let caught: Vec<u64> = (from..to).step_by(33).filter(|&ms| life.step(engine, brake, ms)).collect();
            (life.dead(), life.pushes, caught)
        };
        assert_eq!(run(1000, 1400, e(0.0, false), 0), (true, 0, vec![]));
        // The brake is pushed: the pressure left in the servo is enough for one push.
        assert_eq!((run(1400, 1700, e(0.0, false), 200).1, run(1700, 1900, e(0.0, false), 0).1), (0, 1));
        // The starter turns the engine, although the title already reports it as on.
        assert_eq!(run(1900, 2600, e(180.0, true), 255), (true, 1, vec![]));
        assert_eq!(run(2600, 3000, e(900.0, true), 0), (false, 0, vec![2600]));
        assert_eq!(run(3000, 5000, e(4000.0, true), 0), (false, 0, vec![]), "it is told once");
        // A single wrong reading has no effect; an engine that dies is detected.
        assert_eq!(run(5000, 5010, e(0.0, false), 0), (true, 0, vec![]));
        assert_eq!(run(5033, 5200, e(4000.0, true), 0), (false, 0, vec![]));
        assert!(run(6000, 6500, e(0.0, false), 0).0);
        assert_eq!(run(6500, 7000, None, 0), (false, 0, vec![]), "no longer read: no state remains");
        // An engine that is on without turning counts as running after a while, without a knock, as the time of the
        // start is not known.
        assert!(run(8000, 9000, e(0.0, false), 0).0);
        assert_eq!(run(9000, 10_000, e(0.0, true), 0), (true, 0, vec![]));
        assert_eq!(run(10_000, 12_000, e(0.0, true), 0), (false, 0, vec![]));
        // An electric motor is ready as soon as it is switched on.
        let electric = |on: bool| Some(Engine { rpm: 0.0, on, ..engine(16_000.0, 1) });
        assert!(run(20_000, 21_000, electric(false), 0).0);
        assert_eq!(run(21_000, 22_000, electric(true), 0), (false, 0, vec![21_000]));
    }

    #[test]
    fn the_air_brakes_hiss_on_release_and_not_at_a_touch() {
        let mut air = Air::default();
        let mut run = |from: u64, to: u64, brake: u8| {
            (from..to).step_by(25).for_each(|ms| air.step(brake, ms));
            [0, 100, 250, 600].map(|later| air.now(to + later))
        };
        assert_eq!(run(0, 200, 120), [0.0; 4]);
        assert_eq!(run(200, 400, 0), [0.0; 4], "a touch");
        run(1000, 1800, 255);
        let hard = run(1800, 1825, 0);
        assert!(hard[0] > 0.9 && hard[0] > hard[1] && hard[1] > hard[2] && hard[2] > 0.3 && hard[3] == 0.0, "{hard:?}");
        run(3000, 3800, 90);
        let soft = run(3800, 3825, 0);
        assert!(soft[2] < hard[2] && soft[1] > 0.0, "{soft:?}");
        // Pushed again: no more air escapes.
        run(5000, 5800, 255);
        run(5800, 5850, 0);
        assert_eq!(run(5850, 5900, 200), [0.0; 4]);
    }

    /// A nitrous injection is a push against the finger as it begins, and a heavier throttle for as long as it lasts.
    #[test]
    fn a_nitrous_injection_pushes_once_and_makes_the_throttle_heavier() {
        let burns = Now { burns: true, ..Now::default() };
        for now in [car as fn(Now) -> crate::feel::Now, motorcycle] {
            let usual = felt(&now(Now::default()), configured(Set::default()));
            let mut last = steps(usual[R2]);
            for level in 1..=3 {
                let o = configured(Set { nitrous: level, ..Set::default() });
                let push = felt(&now(Now { kick: kick(level, 20), ..burns }), o);
                assert_eq!((push[L2], push[R2][0], push[R2][9], t::strengths(&push[R2])), (usual[L2], 0x26, PUSHES, [KICKS[usize::from(level)]; 10]));
                let lasts = felt(&now(burns), o);
                let is = steps(lasts[R2]);
                assert!(lasts[L2] == usual[L2] && is[9] > last[9] && is[9] <= last[9] + 1.0, "{level}: {last:?}, {is:?}");
                last = is;
            }
            assert_eq!(felt(&now(Now { kick: 5, ..burns }), configured(Set { idle: 1, ..Set::default() }))[R2][0], 0x26);
            assert_eq!(felt(&now(burns), configured(Set { kerbs: 3, ..Set::default() })), usual, "disabled");
        }
        // The push waits for the grips, which respond later than the trigger.
        assert_eq!([0, 59, 60].map(|since| kick(1, since)), [KICKS[1], KICKS[1], 0]);
        // The wall at the grip limit is placed on the heavier throttle. A dead engine has none, and a lifted front wheel neither.
        let o = configured(Set { nitrous: 2, edge: 1, lifts: 1, ..Set::default() });
        let [wall, none] = [Some(7), None].map(|zone| steps(felt(&car(Now { walls: [None, zone], ..burns }), o)[R2]));
        assert!(wall[7] > none[7] && wall[9] == none[9], "{wall:?} {none:?}");
        assert_eq!(felt(&car(Now { dead: true, ..burns }), o)[R2], FREE);
        assert_eq!(felt(&motorcycle(Now { light: [false, true], ..burns }), o)[R2], FREE);
    }

    /// With all options off, both triggers are the same as without any of this data.
    #[test]
    fn off_is_off() {
        // The values that exist only with their option enabled (thumps, flat tyres, idle) are left out, and so is the state of the
        // engine, whose effects have no option.
        let known = Now { walls: [Some(5), Some(6)], sort: Sort::Sport, air: 1.0, ..Now::default() };
        for now in [car(known), motorcycle(known), crate::feel::Now { titles: [None; 2], ..car(known) }] {
            assert_eq!(felt(&now, configured(Set::default())), felt(&crate::feel::Now { drive: Now::default(), ..now }, configured(Set::default())));
        }
    }

    /// The wall is at least two steps stronger than the pedal, and in the zone right behind it the resistance drops.
    #[test]
    fn the_wall_in_the_pedal_is_where_the_wheels_lose_grip() {
        let walls = |walls| Now { walls, ..Now::default() };
        let plain = felt(&car(Now::default()), configured(Set::default())).map(steps);
        for level in 1..=3u8 {
            let o = configured(Set { edge: level, ..Set::default() });
            assert_eq!(felt(&car(walls([None; 2])), o).map(steps), plain, "nothing is known");
            for zone in 1..=8u8 {
                let is = felt(&car(walls([Some(zone), Some(zone)])), o).map(steps);
                let at = usize::from(zone);
                // The brake becomes firmer from there on, and does not give way.
                let more = f32::from(FIRMER[usize::from(level)]);
                assert!((0..10).all(|z| is[L2][z] == if z < at { plain[L2][z] } else { (plain[L2][z] + more).min(8.0) }), "{level} {zone}: {:?}", is[L2]);
                for i in [R2] {
                    let above = is[i][at] - plain[i][at];
                    assert_eq!(above, f32::from(ABOVE[usize::from(level)]).min(8.0 - plain[i][at]), "{i} {level} {zone}: {:?}", is[i]);
                    assert!(is[i][at + 1] <= (plain[i][at] - 2.0).max(0.0) && is[i][at] - is[i][at + 1] >= 2.0, "it gives way: {:?}", is[i]);
                    let rest = |z: &[f32; 10]| (0..10).filter(|z| ![at, at + 1].contains(z)).map(|n| z[n]).collect::<Vec<_>>();
                    assert_eq!(rest(&is[i]), rest(&plain[i]), "the rest is the configured pedal");
                }
            }
        }
        // The lightest pedals are made of half steps, and so is their wall.
        let feather = Options { brake: t::FEATHER, throttle: t::FEATHER, ..configured(Set { edge: 1, ..Set::default() }) };
        let is = felt(&car(walls([Some(5), Some(6)])), feather);
        assert!(is.iter().all(|b| b[0] == 0xA1), "{is:?}");
        let was = felt(&car(Now::default()), feather).map(steps);
        assert_eq!((steps(is[L2])[5] - was[L2][5], steps(is[R2])[6] - was[R2][6]), (1.0, 2.0));
        // A motorcycle has the wall on its throttle only: its brake lever is the same spring wherever the limit is, also while its
        // rear wheel is in the air.
        let o = configured(Set { edge: 1, ..Set::default() });
        let (is, was) = (felt(&motorcycle(walls([Some(4), Some(7)])), o).map(steps), felt(&motorcycle(Now::default()), o).map(steps));
        assert!(is[L2] == was[L2] && is[R2][7] == was[R2][7] + 2.0);
        let up = felt(&motorcycle(Now { light: [true, false], ..walls([Some(4), None]) }), configured(Set { lifts: 2, edge: 3, rest: true, ..Set::default() })).map(steps);
        assert_eq!(up[L2], was[L2]);
        // It rises evenly, by at most half a step from one zone to the next, after a short free travel.
        assert!(was[L2][..2] == [0.0; 2] && was[L2][2] > 0.0 && was[L2][9] > was[L2][2], "{:?}", was[L2]);
        assert!(was[L2].windows(2).all(|w| (0.0..=0.5).contains(&(w[1] - w[0]))), "{:?}", was[L2]);
    }

    /// The effects with the resistance of L2 and R2 faded by `pedals` steps and a long vibration by `buzz`.
    fn rested(now: crate::feel::Now, pedals: [u8; 2], buzz: u8) -> crate::feel::Now {
        crate::feel::Now { rest: crate::rest::Rest { pedals, buzz }, ..now }
    }

    #[test]
    fn a_held_pedal_gives_way() {
        const ALL: u8 = crate::rest::STEPS;
        for strength in [Intensity::Strong, Intensity::Medium, Intensity::Weak] {
            for throttle in [1, 2, 4, t::FEATHER] {
                let o = Options { strength: [strength; 3], throttle, bike_throttle: throttle.min(2), ..configured(Set { rest: true, own: [true; 2], bike_own: [true; 2], ..Set::default() }) };
                for sort in [Sort::Usual, Sort::Heavy, Sort::Old, Sort::Chopper] {
                    let now = Now { sort, ..Now::default() };
                    for now in [car(now), motorcycle(now)] {
                        let is: Vec<_> = (0..=ALL).map(|n| felt(&rested(now, [n; 2], 0), o).map(steps)).collect();
                        // At most one step of the controller at a time, down to none.
                        for w in is.windows(2) {
                            assert!((0..2).all(|i| (0..10).all(|z| (0.0..=1.0).contains(&(w[0][i][z] - w[1][i][z])))), "{sort:?} {strength:?}: {w:?}");
                        }
                        assert_eq!(is[usize::from(ALL)], [[0.0; 10]; 2]);
                    }
                }
            }
        }
    }

    #[test]
    fn the_brake_is_firm_only_at_its_end() {
        let with = |rest| Options { strength: [Intensity::Strong; 3], ..configured(Set { rest, own: [true; 2], ..Set::default() }) };
        for sort in [Sort::Usual, Sort::Heavy, Sort::Sport, Sort::Old] {
            let now = car(Now { sort, ..Now::default() });
            let (was, is) = (steps(felt(&now, with(false))[L2]), steps(felt(&now, with(true))[L2]));
            assert!((0..5).all(|z| is[z] <= was[z] / 2.0 + 0.5 && is[z] <= 3.0) && is[7..] == was[7..] && is[9] >= 4.0, "{sort:?}: {is:?}");
        }
    }

    /// The beats of the engine and its cut-off are resistance on the pedal, not a vibration, also where the pedal has
    /// faded; nothing is added between them. The strongest ones have the full strength on any pedal.
    #[test]
    fn the_engine_on_the_pedal() {
        use crate::revs::{CUT, PAUSE};
        let o = Options { rev_limit: 2, ..configured(Set { rest: true, ..Set::default() }) };
        let at = |rev_limit| crate::feel::Now { pulls: [0, 255], rev_limit, revs: true, ..car(Now::default()) };
        for faded in [0, crate::rest::STEPS] {
            let gas = |rev_limit| felt(&rested(at(rev_limit), [faded; 2], 0), o)[R2];
            assert!(steps(gas(6))[9] >= steps(gas(0))[9] + 2.5 && !t::shakes(&gas(6)), "{:?}", steps(gas(6)));
            assert_eq!([gas(PAUSE), gas(CUT)], [gas(0), FREE]);
            assert_eq!(steps(gas(16))[1..], [8.0; 9]);
        }
        // Also next to a notch and at a wall. None on the free pedal of a dead engine.
        let o = Options { notch: 2, ..Options { drive: Set { edge: 3, ..Set::default() }, ..o } };
        for drive in [Now::default(), Now { walls: [None, Some(5)], ..Now::default() }, Now { dead: true, ..Now::default() }] {
            let gas = |rev_limit| felt(&crate::feel::Now { drive, ..at(rev_limit) }, o)[R2];
            let more: [f32; 10] = std::array::from_fn(|i| steps(gas(6))[i] - steps(gas(0))[i]);
            assert!(if drive.dead { gas(6) == FREE && gas(0) == FREE } else { more[1..].iter().all(|m| *m >= 2.5) && steps(gas(16))[1..] == [8.0; 9] }, "{drive:?}: {more:?}");
        }
    }

    #[test]
    fn events_are_felt_on_a_pedal_that_has_faded() {
        use crate::ride::Phase;
        let o = Options { strength: [Intensity::Medium; 3], gear_shift: 2, rev_limit: 2, burnout: 2, landing: 2, notch: 2, notch_zone: 7, abs: 2, ..configured(Set { rest: true, kerbs: 2, flat: 2, nitrous: 2, edge: 2, ..Set::default() }) };
        let free = Options { notch: 0, ..o };
        let now = crate::feel::Now { pulls: [0, 255], ..car(Now::default()) };
        let faded = |now| rested(now, [crate::rest::STEPS; 2], 0);
        assert_eq!(felt(&faded(now), free)[R2], FREE);
        let events = [
            crate::feel::Now { shift: Some((Phase::Snap, true)), ..now },
            crate::feel::Now { shift: Some((Phase::Buzz, true)), ..now },
            crate::feel::Now { spins: true, ..now },
            crate::feel::Now { landed: true, ..now },
            crate::feel::Now { cough: true, ..now },
            crate::feel::Now { drive: Now { thumps: [0, 5], ..Now::default() }, ..now },
            crate::feel::Now { drive: Now { kick: 5, burns: true, ..Now::default() }, ..now },
            crate::feel::Now { drive: Now { catches: true, ..Now::default() }, ..now },
        ];
        for (n, now) in events.into_iter().enumerate() {
            assert!(felt(&now, free)[R2] == felt(&faded(now), free)[R2] && felt(&now, free)[R2] != FREE, "{n}");
        }
        // The heavier gas of an injection, after the push at its beginning.
        let burns = crate::feel::Now { drive: Now { burns: true, ..Now::default() }, ..now };
        assert!(steps(felt(&faded(burns), free)[R2])[5..].iter().all(|&s| s > 0.0));
        assert_ne!(felt(&faded(crate::feel::Now { drive: Now { flops: [0, 4], ..Now::default() }, ..now }), free)[R2], FREE);
        // A pedal with a notch does not fade.
        assert!(felt(&now, o)[R2] != felt(&now, free)[R2] && felt(&faded(now), o)[R2] == felt(&now, o)[R2]);
        // The wall at the grip limit, the ABS, and the rigid brake of a dead engine.
        let wall = felt(&faded(car(Now { walls: [None, Some(5)], ..Now::default() })), free)[R2];
        assert_eq!(steps(wall).map(|s| s > 0.0), std::array::from_fn(|zone| zone == 5));
        let abs = crate::feel::Now { abs: true, ..now };
        assert!(felt(&faded(abs), o)[L2] == felt(&abs, o)[L2] && t::shakes(&felt(&abs, o)[L2]));
        assert_eq!(felt(&faded(car(Now { dead: true, stone: true, ..Now::default() })), o)[L2], t::encode(STONE));
        // A vibration that lasts gives way to the pedal, but a gear change after it does not.
        for now in &events[2..3] {
            assert_eq!(felt(&rested(*now, [16; 2], 16), free)[R2], FREE);
        }
        assert_eq!(felt(&rested(events[1], [16; 2], 16), free)[R2], felt(&events[1], free)[R2]);
    }

    #[test]
    fn guns_and_the_titles_own_effects_do_not_fade() {
        let o = configured(Set { rest: true, ..Set::default() });
        let gun = Trigger::Weapon { start: 2, end: 5, strength: 4 };
        for title in [gun, t::HOTWIRE, t::STARTING] {
            let now = crate::feel::Now { titles: [Some(BRAKE), Some(title)], ..car(Now::default()) };
            assert_eq!(felt(&rested(now, [0, 16], 16), o)[R2], felt(&now, o)[R2], "{title:?}");
        }
        // A vibration that the title requests on the throttle is not replaced by the pedal of the vehicle type.
        let shakes = Trigger::MultiVibration { frequency: 20, amplitudes: [3; 10] };
        let now = crate::feel::Now { titles: [Some(BRAKE), Some(shakes)], ..car(Now { sort: Sort::Sport, ..Now::default() }) };
        assert_eq!(felt(&now, configured(Set { own: [true; 2], ..Set::default() }))[R2], t::encode(shakes));
        // Only in a car or on a motorcycle; the brake only at a standstill; the throttle in reverse at any speed.
        let may = |now: &crate::feel::Now, speed| crate::feel::rests(now, &o, Some(speed));
        let now = car(Now::default());
        assert_eq!([may(&now, 0.1), may(&now, 9.0)], [Some(([true, true], false)), Some(([false, true], false))]);
        assert_eq!(may(&crate::feel::Now { titles: [None; 2], rolls: Rolls::Back, ..now }, 5.0), Some(([true, true], false)));
        for kind in [Kind::Boat, Kind::Plane, Kind::Helicopter, Kind::Bicycle] {
            assert_eq!(may(&crate::feel::Now { kind, ..now }, 0.0), None);
        }
        assert_eq!(crate::feel::rests(&now, &configured(Set::default()), Some(0.0)), None);
    }

    #[test]
    fn what_is_over_the_wall_stays_over_it() {
        let known = Now { walls: [Some(5), Some(5)], ..Now::default() };
        let o = configured(Set { edge: 2, ..Set::default() });
        let none = |now: &crate::feel::Now| crate::feel::Now { drive: Now::default(), ..*now };
        // The ABS pulses because the wheels lock: there is no wall any more.
        for abs in [2, t::ON_THE_BRAKE] {
            for up in [false, true] {
                let now = crate::feel::Now { abs: true, abs_up: up, ..car(known) };
                assert_eq!(felt(&now, Options { abs, ..o })[L2], felt(&none(&now), Options { abs, ..o })[L2]);
            }
        }
        // Without the effect of the ABS, the wall remains.
        let now = crate::feel::Now { abs: true, ..car(known) };
        assert!(steps(felt(&now, Options { abs: 0, ..o })[L2])[6] > steps(felt(&none(&now), Options { abs: 0, ..o })[L2])[6]);
        // A gear change, a landing, spinning wheels, a crash, and the starter have priority over the wall.
        for now in [
            crate::feel::Now { shift: Some((crate::ride::Phase::Snap, true)), ..car(known) }, crate::feel::Now { landed: true, ..car(known) }, crate::feel::Now { burnout: true, ..car(known) },
            crate::feel::Now { knocks: [Some(t::Knock { hard: 6, hz: 10 }); 2], ..car(known) }, crate::feel::Now { starting: Some(Start::Car), ..car(known) },
        ] {
            assert_eq!(felt(&now, o)[R2], felt(&none(&now), o)[R2], "{now:?}");
        }
        // The notch of the limiter remains unchanged, and no wall is placed before it or next to it.
        for (zone, there) in [(4, false), (6, false), (7, false), (8, false), (9, true)] {
            let now = car(Now { walls: [None, Some(zone)], ..Now::default() });
            let o = Options { notch: 1, notch_zone: 7, ..o };
            let (is, was) = (felt(&now, o)[R2], felt(&none(&now), o)[R2]);
            assert_eq!((is != was, steps(is)[7]), (there, steps(was)[7]), "{zone}");
        }
        // A passenger who aims a gun has the effects of the gun on both triggers.
        let aims = crate::feel::Now { titles: [Some(Trigger::MultiFeedback([1; 10])), Some(Trigger::Weapon { start: 2, end: 6, strength: 5 })], group: t::group::PISTOL, ..car(Now { dead: true, stone: true, ..known }) };
        let all = configured(Set { edge: 3, own: [true; 2], air: 3, ..Set::default() });
        assert_eq!(felt(&aims, all), felt(&none(&aims), all));
    }

    /// With a dead engine, the throttle has no resistance, and the brake can be pushed once. When the engine catches, a
    /// knock has priority over the starter; afterwards the pedals are as before. This does not depend on an option.
    #[test]
    fn without_an_engine_the_throttle_is_free_and_the_brake_has_one_push() {
        for o in [configured(Set { edge: 2, ..Set::default() }), configured(Set::default())] {
            let plain = felt(&car(Now::default()), o);
            let dead = Now { dead: true, walls: [None, Some(5)], ..Now::default() };
            // With and without the title's brake effect.
            for titles in [[Some(BRAKE), None], [None; 2], [Some(Trigger::Off), Some(Trigger::Off)]] {
                let at = |drive| felt(&crate::feel::Now { titles, ..car(drive) }, o);
                assert_eq!(at(dead), [plain[L2], FREE], "{titles:?}");
                assert_eq!(at(Now { stone: true, walls: [Some(4), Some(5)], ..dead })[L2], t::encode(STONE), "and no wall gives way in it");
            }
            assert_eq!(felt(&motorcycle(Now { stone: true, ..dead }), o), [felt(&motorcycle(Now::default()), o)[L2], FREE], "its brake has no servo");
            let catches = Now { catches: true, ..Now::default() };
            for now in [car(catches), motorcycle(catches), crate::feel::Now { starting: Some(Start::Car), ..car(catches) }] {
                assert_eq!(felt(&now, o)[R2], t::encode(CATCHES));
                assert_ne!(felt(&now, o)[L2][0], 0x26);
            }
        }
    }

    #[test]
    fn each_sort_has_pedals_of_its_own() {
        let o = configured(Set { own: [true; 2], bike_own: [true; 2], ..Set::default() });
        let of = |sort| felt(&car(Now { sort, ..Now::default() }), o).map(steps);
        let sorts = [Sort::Usual, Sort::Old, Sort::Sport, Sort::Heavy, Sort::Electric];
        assert_eq!(of(Sort::Usual), felt(&car(Now::default()), configured(Set::default())).map(steps), "as configured");
        for (n, a) in sorts.iter().enumerate() {
            for b in &sorts[n + 1..] {
                let [a, b] = [of(*a), of(*b)];
                // At least two steps in one of the zones, as a single step is hard to perceive.
                assert!((0..10).any(|z| (a[L2][z] - b[L2][z]).abs() >= 2.0), "{a:?} {b:?}");
                assert_ne!(a[R2], b[R2]);
            }
        }
        // The second stage of an old carburettor is felt as a step; the throttles of the other types have none.
        let gas = of(Sort::Old)[R2];
        assert!(gas[6] - gas[5] >= 1.5 && gas[6] > gas[7], "{gas:?}");
        // All throttles remain light, and all brakes over their first seven zones.
        for sort in sorts {
            assert!(of(sort)[R2].iter().all(|&s| s <= 2.5) && of(sort)[L2][..7].iter().all(|&s| s <= 5.0), "{sort:?}");
        }
        let of = |sort| felt(&motorcycle(Now { sort, ..Now::default() }), o).map(steps);
        assert!(of(Sort::Chopper) != of(Sort::SportBike) && of(Sort::SportBike) != of(Sort::LightBike));
        // The notch of the limiter is added to the throttle of the vehicle type, one to six steps high; the brake does not change.
        for sort in sorts {
            let of = |notch: u8| felt(&car(Now { sort, ..Now::default() }), Options { notch, notch_zone: 7, ..o }).map(steps);
            let was = of(0);
            for (notch, high) in [(1, 1.0), (2, 2.0), (3, 4.0), (4, 6.0)] {
                let is = of(notch);
                // Whole steps where half steps do not go as far.
                let kept = |to: fn(f32) -> f32| (0..10).all(|zone| zone == 7 || is[R2][zone] == to(was[R2][zone]));
                assert!(is[L2] == was[L2] && is[R2][7] >= was[R2][6].max(was[R2][7]) + high - 0.5 && (kept(|s| s) || kept(f32::ceil)), "{sort:?}: {is:?} {was:?}");
            }
        }
        let is = felt(&car(Now { sort: Sort::Sport, ..Now::default() }), o).map(steps);
        // The wall is added to the brake of the vehicle type.
        let walled = felt(&car(Now { sort: Sort::Sport, walls: [Some(4), None], ..Now::default() }), configured(Set { own: [true; 2], edge: 1, ..Set::default() })).map(steps);
        assert_eq!(walled[L2][4], is[L2][4] + 1.0);
    }

    #[test]
    fn a_trucks_brakes_let_the_air_go() {
        let of = |air: f32, level: u8| felt(&car(Now { air, ..Now::default() }), configured(Set { air: level, ..Set::default() }))[L2];
        assert_eq!(of(1.0, 0), of(0.0, 0));
        let hard = |b: Bytes| if b[0] == 0x26 { t::strengths(&b)[0] } else { 0 };
        for level in 1..=3 {
            let falls: Vec<u8> = [1.0, 0.7, 0.4, 0.1, 0.0].map(|air| hard(of(air, level))).to_vec();
            assert!(falls.windows(2).all(|w| w[0] >= w[1]) && falls[0] > 2 && falls[4] == 0, "{level}: {falls:?}");
        }
        assert!(hard(of(1.0, 1)) < hard(of(1.0, 2)) && hard(of(1.0, 2)) < hard(of(1.0, 3)));
    }

    /// The wheels of a vehicle, two or four, the front ones first. `springs`: compression of each spring (m);
    /// `touching`: whether each wheel touches the ground; `pace`: speed (m/s).
    fn wheels(springs: &[f32], touching: &[bool], pace: f32) -> [Option<(Wheel, Works)>; WHEELS] {
        std::array::from_fn(|i| {
            let (squeezed, touching) = (*springs.get(i)?, touching[i]);
            let ahead = if i < springs.len() / 2 { 1.4 } else { -1.3 };
            let wheel = Wheel {
                place: [0.0, ahead, 0.0], touching, at: [0.0; 3], kind: 3, ground: crate::haptics::feet::Ground::Stone, whose: crate::ground::Whose::Map, sinks: 0.0, wet: false, slip: [0.0; 2],
                slides: 0.0, pace: [0.0, pace], squeezed, stop: 0.2, steered: 0.0,
            };
            Some((wheel, Works { high: 0.33, load: 3500.0, grip: 1.0, ..Works::default() }))
        })
    }

    /// Rough ground at 12 m/s, where the springs are compressed several times a second, the hardest ones to the stop: at most
    /// one thump per second on a meadow.
    #[test]
    fn unpaved_ground_is_no_row_of_kerbs() {
        let run = |kind: u32| {
            let (o, mut d, mut felt) = (Set { kerbs: 2, ..Set::default() }, Drive::new(1), Vec::new());
            for n in 0..150u64 {
                let (ms, t) = (10_000 + 40 * n, n as f32 / 25.0);
                let one = |i: usize| if ((3.0 * t) as usize + i) % 3 == 0 { if (t as usize + i) % 2 == 0 { 0.19 } else { 0.12 } } else { 0.05 };
                let on = wheels(&[one(0), one(1), one(2), one(0)], &[true; 4], 12.0).map(|w| w.map(|(w, works)| (Wheel { kind, ..w }, works)));
                let before = d.thumps.map(|thump| thump.at);
                d.wheels(&on, &o, false, [false; 2], ms);
                if d.thumps.map(|thump| thump.at) != before { felt.push(ms) }
            }
            felt
        };
        let (road, meadow) = (run(3), run(55));
        assert!(road.len() > 12 && (2..=6).contains(&meadow.len()) && meadow.windows(2).all(|w| w[1] - w[0] > 1000), "{} {meadow:?}", road.len());
    }

    /// Over a kerb at 8 m/s: one thump for the front wheels, then one for the rear wheels. The rough road before it
    /// causes none.
    #[test]
    fn a_kerb_is_felt_at_the_front_axle_and_then_at_the_rear_axle() {
        for fps in [14.0, 25.0, 40.0, 60.0] {
            let o = Set { kerbs: 2, ..Set::default() };
            let (mut d, mut felt) = (Drive::new(1), Vec::new());
            let step = 1000.0 / fps;
            for n in 0..(4.0 * fps) as u64 {
                let ms = 10_000 + (n as f64 * step) as u64;
                let t = n as f64 / fps;
                // Each spring vibrates by 4 mm. At 2 s the front ones are compressed by 60 mm within 30 ms, the rear
                // ones a third of a second later.
                let knock = |at: f64| (0.06 * ((t - at) / 0.03).clamp(0.0, 1.0) * (1.0 - ((t - at - 0.06) / 0.1).clamp(0.0, 1.0))) as f32;
                let trembles = |i: f64| 0.05 + 0.004 * ((37.0 * t + i).sin() as f32);
                d.wheels(&wheels(&[trembles(0.0) + knock(2.0), trembles(1.0) + knock(2.0), trembles(2.0) + knock(2.34), trembles(3.0) + knock(2.34)], &[true; 4], 8.0), &o, false, [false; 2], ms);
                for later in (0..step as u64).step_by(5) {
                    let hard = d.thumps.map(|thump| thump.now(ms + later, 18));
                    if hard != [0; 2] && felt.last().is_none_or(|&(_, last)| last != hard) {
                        felt.push((t + later as f64 / 1000.0, hard));
                    }
                }
            }
            let sides: Vec<_> = felt.iter().map(|(_, hard)| hard.map(|h| h > 0)).collect();
            assert_eq!(sides, [[true, false], [false, true]], "{fps}: {felt:?}");
            assert!(felt[0].1[L2] >= 3 && (0.2..0.5).contains(&(felt[1].0 - felt[0].0)), "{fps}: {felt:?}");
        }
        // With the option off there is no thump.
        let mut d = Drive::new(1);
        for (n, spring) in [0.05f32, 0.05, 0.12, 0.12].into_iter().enumerate() {
            d.wheels(&wheels(&[spring; 4], &[true; 4], 8.0), &Set::default(), false, [false; 2], 1000 + 40 * n as u64);
        }
        assert_eq!(d.thumps, [Thump::default(); 2]);
    }

    /// One pulse per revolution of the flat wheel, on the trigger of its axle. At speeds at which the pulses would
    /// merge, they fade out.
    #[test]
    fn a_flat_tyre_has_one_pulse_per_revolution() {
        for (pace, turns) in [(2.1, 1.0), (8.3, 4.0), (16.6, 8.0)] {
            let o = Set { flat: 2, ..Set::default() };
            let mut d = Drive::new(1);
            let (mut many, mut was, mut other) = (0, 0, 0);
            for ms in 5000..15_000u64 {
                if ms % 33 == 0 {
                    d.wheels(&wheels(&[0.05; 4], &[true; 4], pace), &o, false, [false, true], ms);
                }
                let now = d.flops.map(|turns| flops(o.flat, &turns, ms));
                other += u32::from(now[L2]);
                many += u32::from(now[R2] > 0 && was == 0);
                was = now[R2];
            }
            let want = 10.0 * turns;
            assert!((f64::from(many) - want).abs() <= 1.0 + 0.03 * want && other == 0, "{pace} m/s: {many} flops, {want} turns");
            // The tyre has been repaired, or the option is off: the wheels are no longer read, and there are no pulses.
            d.wheels(&[None; WHEELS], &o, false, [false; 2], 15_000);
            assert!((15_000..17_000).all(|ms| flops(2, &d.flops[R2], ms) == 0), "it flops on");
        }
        let hard = |pace: f32| {
            let mut d = Drive::new(1);
            (0..40).for_each(|n| d.wheels(&wheels(&[0.05; 2], &[true; 2], pace), &Set { flat: 3, ..Set::default() }, true, [true, false], 5000 + 33 * n));
            (6290..7300).step_by(33).flat_map(|ms| {
                d.wheels(&wheels(&[0.05; 2], &[true; 2], pace), &Set { flat: 3, ..Set::default() }, true, [true, false], ms);
                (0..33).map(|later| flops(3, &d.flops[L2], ms + later)).collect::<Vec<_>>()
            }).max().unwrap()
        };
        assert!(hard(0.0) == 0 && hard(10.0) > hard(21.0) && hard(21.0) > 0 && hard(30.0) == 0, "{:?}", [0.0, 10.0, 21.0, 30.0].map(hard));
    }

    #[test]
    fn a_motorcycles_wheel_that_was_up_comes_down_on_its_trigger() {
        let o = Set { lifts: 2, ..Set::default() };
        let mut d = Drive::new(1);
        let mut run = |from: u64, to: u64, front: bool, rear: bool| {
            let mut most = [0; 2];
            for ms in (from..to).step_by(5) {
                if ms % 30 == 0 {
                    d.wheels(&wheels(&[0.05; 2], &[front, rear], 12.0), &o, true, [false; 2], ms);
                }
                let now = d.thumps.map(|thump| thump.now(ms, 18));
                most = [most[0].max(now[0]), most[1].max(now[1])];
            }
            (most, d.lifts.now(to))
        };
        assert_eq!(run(3000, 4020, true, true), ([0; 2], [false; 2]));
        // A bump, then a wheelie: only the front wheel is up while it lasts.
        assert_eq!((run(4020, 4110, false, true).0, run(4110, 4500, true, true).0), ([0; 2], [0; 2]));
        assert_eq!(run(4500, 6000, false, true), ([0; 2], [true, false]));
        let (down, light) = run(6000, 6300, true, true);
        assert!(down[L2] >= 4 && down[R2] == 0 && light == [false; 2], "{down:?}");
        // The rear wheel is up for a shorter time, and lands less hard.
        assert_eq!(run(7000, 7450, true, false).1, [false, true]);
        let (less, _) = run(7450, 7700, true, true);
        assert!(less[R2] > 0 && less[R2] < down[L2] && less[L2] == 0, "{less:?} {down:?}");
        // A jump with both wheels up: both triggers keep their resistance, and each has a thump when its wheel lands.
        assert_eq!(run(8000, 9000, false, false).1, [false; 2]);
        assert!(run(9000, 9090, false, true).0[R2] > 0 && run(9090, 9300, true, true).0[L2] > 0);
    }

    #[test]
    fn a_chopper_beats_by_twos_and_faster_as_it_turns_faster() {
        // The engine speed fluctuates all the time, and is read once per frame.
        let beats = |rpm: f32, level: u8| {
            let (mut turns, mut on, mut was, mut most) = (Turns::NONE, Vec::new(), 0, 0);
            for ms in 100_000_000..100_006_000u64 {
                if ms % 40 == 0 {
                    turns.step(Some((rpm + 25.0 * ((ms / 40 * 7 % 11) as f32 / 5.0 - 1.0)) / 120.0), ms);
                }
                let now = idles(level, &turns, ms);
                if now > 0 && was == 0 {
                    on.push(ms);
                }
                (was, most) = (now, most.max(now));
            }
            (on.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>(), most)
        };
        let (apart, _) = beats(850.0, 2);
        // Short and long intervals alternate.
        assert!((80..=90).contains(&apart.len()) && apart.windows(3).all(|w| w[0].abs_diff(w[2]) <= 12 && w[0].abs_diff(w[1]) >= 20), "{apart:?}");
        assert!(beats(1000.0, 2).0.len() > apart.len() && beats(850.0, 0).0.is_empty());
        assert_eq!([1, 2, 3].map(|level| beats(850.0, level).1), [2, 3, 4]);
        assert_eq!(idles(3, &Turns::NONE, 5), 0);
    }

    /// The momentary effects have priority over the pedals, but not over the effects that are already there.
    #[test]
    fn the_moments_are_over_the_pedals_and_under_all_else() {
        let o = configured(Set { kerbs: 2, flat: 2, lifts: 2, idle: 1, air: 2, ..Set::default() });
        let thumps = Now { thumps: [5, 3], flops: [2; 2], air: 1.0, idles: 1, ..Now::default() };
        let is = felt(&car(thumps), o);
        assert_eq!(is.map(|b| (b[0], b[9], t::strengths(&b)[4])), [(0x26, PUSHES, 5), (0x26, PUSHES, 3)], "the hardest first");
        // On a pressed pedal a flat tyre adds resistance; under a finger that only rests on it, it is a vibration.
        let flops = Now { flops: [0, 3], ..Now::default() };
        let (foot, rests) = (felt(&crate::feel::Now { pulls: [0, 200], ..car(flops) }, o)[R2], felt(&car(flops), o)[R2]);
        assert!(foot[0] != 0x26 && steps(foot)[7] > steps(felt(&car(Now::default()), o)[R2])[7] && rests[0] == 0x26);
        assert_eq!(felt(&motorcycle(Now { idles: 1, ..Now::default() }), o)[R2][9], BEATS);
        // A gear change, the ABS, a landing and a crash remain unchanged.
        for (now, i) in [
            (crate::feel::Now { shift: Some((crate::ride::Phase::Snap, true)), ..car(thumps) }, R2), (crate::feel::Now { abs: true, ..car(thumps) }, L2), (crate::feel::Now { landed: true, ..car(thumps) }, R2),
            (crate::feel::Now { knocks: [Some(t::Knock { hard: 6, hz: 10 }); 2], ..car(thumps) }, L2),
        ] {
            assert_eq!(felt(&now, o)[i], felt(&crate::feel::Now { drive: Now::default(), ..now }, o)[i], "{now:?}");
        }
        // The added resistance depends on the strength of the pulse.
        let hard = |hard: u8| steps(felt(&crate::feel::Now { pulls: [0, 200], ..car(Now { flops: [0, hard], ..Now::default() }) }, o)[R2])[7];
        assert!(hard(2) < hard(3) && hard(3) < hard(5), "{:?}", [2, 3, 5].map(hard));
        // With the front wheel up, the throttle has neither resistance nor a wall, but the notch of the limiter
        // remains.
        let up = Now { light: [false, true], walls: [None, Some(6)], ..Now::default() };
        let o = configured(Set { lifts: 1, edge: 3, ..Set::default() });
        assert_eq!(felt(&motorcycle(up), o)[R2], FREE);
        let notch = Options { bike_notch: 1, notch_zone: 7, ..o };
        assert_eq!(steps(felt(&motorcycle(up), notch)[R2])[7], steps(felt(&motorcycle(Now::default()), notch)[R2])[7]);
        assert_eq!(steps(felt(&car(up), configured(Set { edge: 1, ..Set::default() }))[R2])[6], 3.0, "not with a car");
    }

    /// The complete sequence: the script reports the model, the title's hook runs every frame, and the state is
    /// queried. The player gets out, takes another car, and returns to the first one.
    #[test]
    fn learnt_values_of_a_vehicle_are_kept_after_leaving_it() {
        let api = crate::vh::fake::game(Box::new(|id, _| (id == BURST || id == crate::abs::HANDBRAKE).then_some([0, 0])));
        let o = Set { edge: 2, ..Set::default() };
        let mut ms = 50_000;
        let mut drives = |car: &mut crate::grip::tests::Road, which: u64, stops: usize| {
            gets_in(which, 60.0);
            let mut walls = Vec::new();
            for _ in 0..stops {
                walls.push(car.stops(&mut |wheels, pulls, step| {
                    ms += step;
                    asks(&api, [9, 1], &o, ms);
                    goes(&o, &Look { ms, bike: false, heavy: false, engine: Some(engine(6200.0, 5)), stands: false, pulls }, || wheels);
                    let now = is(&o, pulls, ms);
                    assert!(!now.dead && now.air == 0.0);
                    now.walls[L2]
                }));
            }
            // The player gets out: no effect remains on the triggers.
            clear();
            assert_eq!((is(&o, [0; 2], ms + 1), model(), crate::grip::walls(ms + 1)), (Now::default(), 0, [None; 2]));
            walls
        };
        let (mut strong, mut weak) = (crate::grip::tests::Road::strong(), crate::grip::tests::Road::weak());
        let first = drives(&mut strong, 0x11, 3);
        assert!(first[0].is_none() && first[1].is_some() && first[2] == first[1], "{first:?}");
        // The other car cannot lock its wheels: it has no wall, and does not take over that of the first car.
        assert_eq!(drives(&mut weak, 0x22, 3), [None; 3]);
        assert_eq!(drives(&mut strong, 0x11, 1), [first[2]], "from the first stop on");
        // Without a known model nothing is learnt, and there is no wall.
        assert_eq!(drives(&mut strong, 0, 3), [None; 3]);
    }

    /// Hot brakes: L2 begins later and is lighter, at every setting and for every type of vehicle. R2 does not change, also
    /// not by the power of the trigger motors, which both triggers share.
    #[test]
    fn a_hot_brake_begins_later_and_is_lighter() {
        let begins = |b: Bytes| steps(b).iter().position(|s| *s > 0.0).unwrap();
        let sorts = [Sort::Usual, Sort::Old, Sort::Sport, Sort::Heavy, Sort::Electric, Sort::Chopper, Sort::SportBike, Sort::LightBike];
        let all = sorts.into_iter().flat_map(|sort| [1, 2, 3, t::FEATHER].map(|brake| (sort, brake)));
        for ((sort, brake), n) in all.flat_map(|of| (0..48).map(move |n| (of, n))) {
            let (from, bike, rest) = (n % 4, n / 4 % 2 == 1, n / 8 % 2 == 1);
            let strength = [Intensity::Weak, Intensity::Medium, Intensity::Strong][usize::from(n / 16)];
            let set = Set { own: [true; 2], bike_own: [true; 2], rest, ..Set::default() };
            let o = Options { brake, bike_brake: brake, brake_from: from, bike_brake_from: from, strength: [strength; 3], ..configured(set) };
            let now = if bike { motorcycle } else { car }(Now { sort, ..Now::default() });
            let [cold, gas] = felt(&now, o);
            let mut last = steps(cold);
            for (longer, lighter) in [(1, 0), (2, 1), (2, 2)] {
                let is = felt(&crate::feel::Now { hot: crate::heat::Hot { longer, lighter }, ..now }, o);
                let what = format!("{sort:?} {brake} {from} {bike} {rest} {strength:?}, {longer} {lighter}: {:?} {:?}", steps(cold), steps(is[L2]));
                assert_eq!(is[R2], gas, "{what}");
                assert_eq!(begins(is[L2]), (begins(cold) + usize::from(longer)).min(6), "{what}");
                let zones = steps(is[L2]);
                assert!((0..10).all(|z| zones[z] <= last[z]) && zones.windows(2).all(|z| z[0] <= z[1]), "{what}");
                assert!(zones[9] >= (last[9] - 1.0).max(0.5), "{what}");
                for r2 in [gas, t::encode(Trigger::Halves([1; 10])), t::encode(Trigger::MultiFeedback([3; 10])), t::encode(Trigger::MultiFeedback([8; 10]))] {
                    let [with_hot, with_cold] = [is[L2], cold].map(|l2| {
                        let ([_, r2], less) = t::settle([Some(l2), Some(r2)], true);
                        t::strengths(&r2.unwrap()).map(|s| if less > 0 { s } else { 2 * s })
                    });
                    assert_eq!(with_hot, with_cold, "{what}, R2 {r2:?}");
                }
                last = zones;
            }
            assert!(last != steps(cold));
        }
    }

    /// The throttle in reverse, the rigid brake of a dead engine and the levers of other vehicles are not affected.
    #[test]
    fn only_a_brake_gets_hot() {
        let hot = crate::heat::Hot { longer: 2, lighter: 2 };
        let drive = Set { own: [true; 2], bike_own: [true; 2], ..Set::default() };
        let is = car(Now::default());
        for now in [
            crate::feel::Now { titles: [Some(Trigger::Off); 2], rolls: Rolls::Back, ..is },
            crate::feel::Now { kind: Kind::Motorcycle, titles: [Some(Trigger::Off); 2], rolls: Rolls::Back, ..is },
            car(Now { dead: true, stone: true, ..Now::default() }),
            crate::feel::Now { kind: Kind::Bicycle, ..is },
            crate::feel::Now { kind: Kind::Boat, ..is },
            crate::feel::Now { kind: Kind::Plane, ..is },
            crate::feel::Now { in_vehicle: false, titles: [Some(Trigger::Off); 2], ..is },
        ] {
            assert_eq!(felt(&crate::feel::Now { hot, ..now }, configured(drive)), felt(&now, configured(drive)), "{now:?}");
        }
        let off = Options { brake: 0, ..configured(Set::default()) };
        assert_eq!(felt(&crate::feel::Now { hot, ..is }, off)[L2], FREE);
    }
}
