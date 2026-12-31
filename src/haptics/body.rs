//! Falls of the player. The title uses the same low tone for a fall from a height as for a crash. Here the effect
//! follows the sequence of a landing:
//!
//! - The feet, one slightly after the other: hard and heavy, in the frequency range in which the actuators are
//!   strongest (grain.rs).
//! - The knees and one or two hands, each on its own side.
//! - A roll: several soft, irregular brushes from one side to the other.
//!
//! When the player is thrown or knocked over, each body part that hits something is one round pulse. A light contact, as with
//! someone or something in the way, is a short knock.
//!
//! The script knows the fall speed and the surface below before the landing (src/wheels.rs). It also detects the
//! landing itself, as a sudden stop, up to 70 ms before the title's sounds begin (measured). This compensates for most
//! of the output latency, which is 72 ms in shared mode (latency.rs). If the stop is not detected, those sounds trigger
//! the effect (heard.rs). The title's own effect for a jump from a kerb is kept: only landings hard enough to bend the
//! knees are rendered here.
//!
//! When the player leaves a moving vehicle or a parachute and stays on their feet, the first contact is a landing by
//! the speed at that moment, and each further step until they have slowed down is a heavy one (steps.rs).
//!
//! On sheet metal, such as a bonnet, a tin roof or a bench, a landing is one short knock with a sharper edge and a ring, and so is
//! what follows it. This applies from the height of a step on.
//!
//! On snow an impact is softer and shorter: one push, and one crunch (crunch.rs). The body sinks in instead of rolling, as a
//! series of soft low pulses after the landing is perceived as a rumble. The title's own effect for a jump from a kerb is kept
//! there as well, and the snow crunches under it.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};

use super::LOUDER;
use super::crash::{PIECE, by_ear};
use super::crunch::Crunch;
use super::grain::{Grains, Shape::*};
use super::heard::What;
use super::rain::{RATE, mix};
use crate::snow::Under;

/// Minimum fall speed of a landing that is rendered here (m/s), corresponding to a height of about one metre (a jump on
/// the spot reaches 4 m/s); and the speed above which it does not become stronger.
pub(super) const FALL: [f32; 2] = [4.6, 17.0];
/// A small jump into snow: minimum fall speed for a crunch under the title's own effect (m/s), and its level at this speed and
/// at the one from which a landing is rendered here, as [`CRUNCHES`]; and the minimum time between two of them (s).
const HOPS: (f32, [f32; 2]) = (2.8, [0.19, 0.25]);
const HOPS_APART: f32 = 0.25;
/// Level of a landing, and of a body part that hits something, for the weakest and the hardest (1 = full scale). Above
/// 1 the soft limiter flattens the pulse: its energy increases, not its peak (grain.rs).
const LANDS: [f32; 2] = [0.36, 2.05];
const TOUCHES: [f32; 2] = [0.18, 1.05];
/// Times (s): how long a sound is given to reach its full level; the time within which sounds belong to the same
/// contact; and the maximum delay and age of the script's report of a jolt.
const WAITS: f32 = 0.0095;
const ONE: f32 = 0.055;
const LATE: f32 = 0.090;
/// Time within which the title's sounds follow a landing that was detected by the stop (s). The stop counts as a
/// landing if at least this share of the fall speed is lost at once (a parachute or water slows more gradually).
const ITS_OWN: f32 = 0.110;
const STOPS: f32 = 0.5;
/// Delay between the feet and the rest of the body, unless the title's sounds indicate it earlier (s).
const KNEES: [f32; 2] = [0.080, 0.135];
/// Landings on sheet metal: minimum fall speed (m/s), and the speed at which the level reaches the second value; the level for both, at
/// 100%; and the ring: delay (s), frequency (Hz) and level relative to the landing.
const ONTO: [f32; 2] = [1.8, 9.0];
const SHEET: [f32; 2] = [0.24, 0.66];
const RING: (f32, f32, f32) = (0.012, 226.0, 0.36);
/// As [`LANDS`] for a fall onto sheet metal, if it is higher than [`SHEET`], and into snow.
const OTHERS: [f32; 2] = [0.34, 1.25];
/// Frequency of the low-frequency pulse of a knock: of the feet, and of a knee or a hand (Hz). Severity from which on a hand follows
/// the knees on sheet metal.
const LOW: [f32; 2] = [92.0, 97.0];
const ALSO: f32 = 0.45;
/// A body part that hits something below this severity is a knock, with these levels for the severities 0 and 1.
const LIGHT: f32 = 0.35;
const KNOCKS: [f32; 2] = [0.16, 0.85];
/// On snow of usual depth: level of the crunch for an impact of full scale, for the feet and for the rest of the body, which
/// depends on the square root of the impact; its duration under the feet, under a knee or a hand, and under a body part that
/// hits something (s); and its delay after the impact (s).
const CRUNCHES: [f32; 2] = [0.43, 0.295];
const SINKS: [f32; 3] = [0.130, 0.080, 0.110];
const THEN: f32 = 0.012;
/// Severity from which on more than the feet sinks into the snow, and the level of this contact relative to the landing.
const SINKS_IN: f32 = 0.35;
const DEEPER: f32 = 0.40;

/// The first contact after leaving a moving vehicle or a parachute, and each heavy step after it: level at 100% for the
/// weakest and the strongest. Measured above the perception threshold: 34 to 37 dB, and 28 to 33 dB.
const ARRIVES: [f32; 2] = [0.25, 0.355];
const STRIDES: [f32; 2] = [0.143, 0.255];
/// Panning of a heavy step towards the side of the foot: the other hand is 6 dB weaker. Minimum time since the previous
/// contact (s): closer ones, as in a stumble, would merge into a rumble.
const SIDE: f32 = 0.62;
const APART: f32 = 0.10;

/// A heavy step of a player who has left a moving vehicle or a parachute.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Stride {
    pub right: bool,
    /// The first contact with the ground.
    pub first: bool,
    /// Severity, 0 to 1.
    pub hard: f32,
    /// Time until the contact (s).
    pub after: f32,
}

/// Queue from the script to the audio thread, as for the steps (feet.rs): each entry is packed into one number, 0 is
/// empty.
static QUEUE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static PUT: AtomicUsize = AtomicUsize::new(0);

/// From the script. Dropped if the queue is full.
pub(crate) fn stride(stride: Stride) {
    let after = (stride.after.clamp(0.0, 0.1) * RATE) as u64;
    let is = u64::from(stride.hard.clamp(0.0, 1.0).to_bits()) << 32 | after << 8 | u64::from(stride.first) << 2 | u64::from(stride.right) << 1 | 1;
    let at = PUT.load(Relaxed);
    if QUEUE[at % QUEUE.len()].compare_exchange(0, is, Release, Relaxed).is_ok() {
        PUT.store(at.wrapping_add(1), Relaxed);
    }
}

/// Takes an entry from the queue. Steps are far enough apart that their order in it does not matter.
fn next() -> Option<Stride> {
    let is = QUEUE.iter().find_map(|q| (q.load(Relaxed) != 0).then(|| q.swap(0, Acquire)))?;
    Some(Stride { right: is & 2 != 0, first: is & 4 != 0, hard: f32::from_bits((is >> 32) as u32), after: (is >> 8 & 0xFFFF) as f32 / RATE })
}

/// For tests: all queued entries.
#[cfg(test)]
pub(crate) fn taken() -> Vec<Stride> {
    std::iter::from_fn(next).collect()
}

/// Minimum fall speed of a landing that is rendered here (m/s).
fn least(sheet: bool) -> f32 {
    if sheet { ONTO[0] } else { FALL[0] }
}

/// The player's shoes.
fn shoes(what: What) -> bool {
    matches!(what, What::Bank(16 | 35 | 1571) | What::Piece(0x554B_6D55 | 0x5885_4B02))
}

/// Whether this sound begins as the player comes down from a small jump that the title renders itself.
pub(super) fn hops(what: What, falls: f32) -> bool {
    shoes(what) && (HOPS.0..FALL[0]).contains(&falls)
}

/// Whether an effect of the mod replaces a sound of the title that begins with the level `first` while the player is on
/// foot. `falls`: fall speed now or until a moment ago (m/s); `sheet`: onto sheet metal.
pub(super) fn takes(what: What, first: f32, falls: f32, sheet: bool) -> bool {
    let hard = falls >= least(sheet);
    match what {
        What::Bank(1570 | 1572) => true,
        // Impacts of any object (level.rs excludes those that the player threw). It also plays faintly at each
        // footstep, which is not replaced.
        What::Bank(1642) | What::Piece(PIECE) => hard || first >= 0.035,
        _ => hard && shoes(what),
    }
}

/// Severity (0 to 1) from the level of the title's sound.
fn by_sound(what: What, loud: f32) -> f32 {
    if what == What::Piece(PIECE) { by_ear(loud) } else { ((loud - 0.02) / 0.20).clamp(0.0, 1.0).powf(0.7) }
}

/// Severity (0 to 1) from the speed of the impact (m/s).
fn by_speed(speed: f32) -> f32 {
    ((speed - FALL[0]) / (FALL[1] - FALL[0])).clamp(0.0, 1.0).powf(0.75)
}

/// Level of a landing with this severity. It rises slowly at first, so that a vault over a low fence stays light.
fn landing(hard: f32) -> f32 {
    falling(LANDS, hard)
}

fn falling(range: [f32; 2], hard: f32) -> f32 {
    mix(range, hard.powf(1.35))
}

pub(super) struct Body {
    grains: Grains,
    /// The snow below the player, if any; the generator of its crunch; and the time since the last small jump into it (s).
    pub snow: Option<Under>,
    crunch: Crunch,
    hopped: f32,
    /// Whether sheet metal is below the player; and whether anything solid is, including sheet metal.
    pub sheet: bool,
    pub solid: bool,
    /// A sound that is still being evaluated ([`WAITS`]): its severity so far, and the time since it began (s).
    heard: Option<(f32, f32)>,
    /// Upward change of velocity in the current jolt (m/s), and the time since it was reported (s); whether the last
    /// landing was detected by it; and the last sound, for the log.
    stop: (f32, f32),
    seen: bool,
    what: Option<What>,
    /// Fall speed now or until a moment ago (m/s), and the fall speed of a landing that has already been rendered.
    falls: f32,
    felt: f32,
    /// The last jolt of the player's body: number, severity, side, and time since then (s).
    jolt: (u32, f32, f32, f32),
    /// The last contact: level at 100%, side, and time since then (s).
    last: f32,
    side: f32,
    ago: f32,
    /// After a landing: its severity, and the time until the rest of the body follows (s); and whether it was on sheet metal.
    knees: Option<(f32, f32)>,
    onto: bool,
    /// Strength as configured, for the feet and for the rest of the body.
    strong: [f32; 2],
    /// For the log: severity of each contact since the last summary, and whether it was on the feet; and the number of
    /// lines written by diagnostic builds.
    told: Vec<(f32, bool)>,
    lines: u32,
}

impl Body {
    pub(super) fn new(seed: u64) -> Self {
        // Discards steps that were queued while no output was active.
        while next().is_some() {}
        Self { grains: Grains::new(seed), snow: None, crunch: Crunch::new(seed.rotate_left(31)), hopped: 9.0, sheet: false, solid: false, heard: None, stop: (0.0, 9.0), seen: false, what: None, falls: 0.0, felt: 0.0, jolt: (0, 0.0, 0.0, 9.0), last: 0.0, side: 1.0, ago: 9.0, knees: None, onto: false, strong: [0.0; 2], told: Vec::with_capacity(TOLD), lines: 0 }
    }

    /// A sound of the title that is replaced here has begun, or has become louder.
    pub(super) fn hears(&mut self, what: What, loud: [f32; 2]) {
        let hard = by_sound(what, loud[0].max(loud[1]));
        self.what = Some(what);
        self.heard = Some(self.heard.map_or((hard, 0.0), |(h, ago)| (h.max(hard), ago)));
    }

    /// The `n`th jolt of the player's body: a sudden change of velocity (m/s: to the right, forward, up). It may be
    /// reported again while it increases.
    pub(super) fn jolts(&mut self, n: u32, [right, ahead, up]: [f32; 3]) {
        let flat = right.hypot(ahead);
        let hard = by_speed(flat.hypot(up));
        if n != self.jolt.0 {
            (self.jolt, self.stop.0) = ((n, 0.0, 0.0, 9.0), 0.0);
        }
        if up > self.stop.0 + 0.3 {
            self.stop = (up, 0.0);
        }
        if hard > self.jolt.1 {
            self.jolt = (n, hard, if flat > 0.3 { (-1.3 * right / flat).clamp(-1.0, 1.0) } else { 0.0 }, 0.0);
        }
    }

    /// Called once per block of `frames`. `falls`: fall speed now or until a moment ago (m/s); `strong`: strength for
    /// the feet and for the rest of the body, 1 at 100%.
    pub(super) fn turn(&mut self, frames: usize, falls: f32, strong: [f32; 2]) {
        (self.falls, self.strong) = (falls, strong);
        if falls < least(self.sheet) {
            self.felt = 0.0;
        }
        self.looks();
        while let Some(stride) = next() {
            self.strides(stride);
        }
        let dt = frames as f32 / RATE;
        self.hopped += dt;
        (self.ago, self.jolt.3, self.stop.1) = (self.ago + dt, self.jolt.3 + dt, self.stop.1 + dt);
        if let Some((_, ago)) = &mut self.heard {
            *ago += dt;
        }
        if let Some((hard, after)) = self.knees {
            self.knees = Some((hard, after - dt));
            if after < dt {
                self.kneels(hard, after);
            }
        }
    }

    fn looks(&mut self) {
        let (_, thrown, side, since) = self.jolt;
        let more = |hard: f32| mix(TOUCHES, hard) > 1.35 * self.last + 0.03;
        // `fell`: a fall whose landing has not been rendered yet. `stops`: a solid surface has just stopped it.
        let fell = self.falls >= least(self.sheet) && self.falls > 1.15 * self.felt;
        let stops = fell && self.solid && self.stop.1 == 0.0 && self.stop.0 >= STOPS * self.falls;
        let Some((ear, ago)) = self.heard.or(stops.then_some((0.0, 0.0))) else {
            // The jolt was harder than its sound suggested: another contact is added.
            if since == 0.0 && self.ago < LATE && self.knees.is_none() && more(thrown) {
                self.touches(thrown, side);
            }
            return;
        };
        // The player has landed.
        if fell {
            (self.heard, self.felt, self.seen) = (None, self.falls, stops);
            return match self.falls {
                _ if self.sheet => self.onto_sheet(),
                fast => self.lands(by_speed(fast)),
            };
        }
        if ago < WAITS {
            return;
        }
        self.heard = None;
        // These sounds belong to a landing that has already been rendered.
        let one = if self.seen { ITS_OWN } else { ONE };
        if self.seen && self.ago < one {
            return;
        }
        let hard = if since < LATE { ear.max(thrown) } else { ear };
        if let Some((hard, _)) = self.knees {
            // The title's sounds indicate when the rest of the body follows.
            if self.ago > one {
                self.kneels(hard, 0.0);
            }
        // At a severity of 0, the sound is only that of the player's clothes.
        } else if hard > 0.0 && (self.ago > ONE || more(hard)) {
            // If the side is unknown, the one opposite to the last contact is used.
            let other = -self.side * mix([0.25, 0.95], self.grains.dice.roll());
            self.touches(hard, if since < LATE && side.abs() > 0.15 { side } else { other });
        }
    }

    fn tells(&mut self, what: &str, hard: f32) {
        if self.told.len() < TOLD {
            self.told.push((hard, what == "lands"));
        }
        if super::measure::ON && self.lines < 100 {
            self.lines += 1;
            let (n, thrown, side, since) = self.jolt;
            let onto = if self.sheet { " onto sheet metal" } else { "" };
            let by = if self.seen { "as seen".into() } else { self.what.map_or("nothing heard".into(), |what| format!("heard {what:?}")) };
            tracing::info!("body: {what} {hard:.2}{onto}, {by}; falls at {:.1} m/s, stopped by {:.1} {:.0} ms ago; jolt {n} {:.0} ms ago of {thrown:.2}, side {side:.2}", self.falls, self.stop.0, self.stop.1 * 1000.0, since * 1000.0);
        }
    }

    /// A landing from a height on the feet, with this severity.
    fn lands(&mut self, hard: f32) {
        self.tells("lands", hard);
        let (range, weight) = if self.snow.is_some() { (OTHERS, 0.75) } else { (LANDS, 0.60) };
        self.feet(falling(range, hard), mix([weight, 1.0], hard));
        (self.knees, self.onto) = (Some((hard, mix(KNEES, self.grains.dice.roll()))), false);
    }

    /// The title's sound of a landing after a small jump has begun ([`hops`]): the snow, if any, crunches.
    pub(super) fn hops(&mut self) {
        if self.snow.is_some() && !self.sheet && self.hopped > HOPS_APART && self.ago > HOPS_APART {
            self.hopped = 0.0;
            let part = (self.falls - HOPS.0) / (FALL[0] - HOPS.0);
            let side = 0.4 * (self.grains.dice.roll() - 0.5);
            self.sinks(0.0, SINKS[0], mix(HOPS.1, part.clamp(0.0, 1.0)) * self.strong[0], side);
        }
    }

    /// A landing on sheet metal. After a high fall the rest of the body follows.
    fn onto_sheet(&mut self) {
        let hard = by_speed(self.falls);
        self.tells("lands", hard);
        let g = &mut self.grains;
        let first = if g.dice.roll() < 0.5 { -1.0 } else { 1.0 };
        let part = ((self.falls - ONTO[0]) / (ONTO[1] - ONTO[0])).clamp(0.0, 1.0).powf(0.75);
        let high = mix(SHEET, part).max(if self.falls >= FALL[0] { falling(OTHERS, hard) } else { 0.0 });
        let loud = high * g.unlike(0.10) * self.strong[0];
        let [a, b, c] = [0.06, 0.07, 0.06].map(|by| g.unlike(by));
        g.strike(0.0, (214.0 * a, Crisp, (1.15 * loud).min(0.95)), (1.04 * LOW[0] * b, Knock, 0.97 * loud), 0.002, 0.10 * first);
        g.hit(RING.0, RING.1 * c, Long, (RING.2 * loud).min(0.40), 0.10 * first);
        let knees = (self.falls >= FALL[0]).then(|| (hard, mix(KNEES, g.dice.roll())));
        (self.last, self.side, self.ago, self.knees, self.onto) = (high, first, 0.0, knees, true);
    }

    /// Both feet, one slightly after the other. `high`: level at 100%; `weight`: share of the low-frequency part.
    fn feet(&mut self, high: f32, weight: f32) {
        let (soft, g) = (self.soft(), &mut self.grains);
        // The foot that lands first is random.
        let first = if g.dice.roll() < 0.5 { -1.0 } else { 1.0 };
        let all = high * g.unlike(0.10) * self.strong[0];
        let loud = all * soft;
        let [a, b, c, d] = [0.09, 0.08, 0.10, 0.09].map(|by| g.unlike(by));
        if self.snow.is_some() {
            g.strike(0.0, (132.0 * a, Round, (0.95 * loud).min(0.95)), (74.0 * b, Round, 1.2 * weight * loud), 0.003, 0.25 * first);
            self.sinks(0.0, SINKS[0], CRUNCHES[0] * all.min(1.0).sqrt(), 0.35 * first);
            (self.last, self.side, self.ago, self.knees) = (high, first, 0.0, None);
            return;
        }
        // The harder the landing, the more likely the pulse has four oscillations instead of two.
        let long = g.dice.roll() < 1.1 * (high - 1.1);
        g.strike(0.0, (132.0 * a, Round, (0.80 * loud).min(0.95)), (61.0 * b, if long { Heavy } else { Thud }, weight * loud), 0.004, 0.30 * first);
        let (late, part) = (mix([0.013, 0.027], g.dice.roll()), mix([0.40, 0.62], g.dice.roll()));
        g.strike(late, (142.0 * c, Round, part * loud.min(1.1)), (69.0 * d, Thud, 0.8 * part * weight * loud), 0.004, -0.70 * first);
        (self.last, self.side, self.ago, self.knees) = (high, first, 0.0, None);
    }

    /// A step of a player who still has the speed of the vehicle or the parachute that they have left.
    fn strides(&mut self, stride: Stride) {
        // A contact that has just been rendered takes precedence, such as a landing after a fall.
        if self.ago < if stride.first { ONE } else { APART } || self.knees.is_some() {
            return;
        }
        self.tells(if stride.first { "lands" } else { "runs on" }, stride.hard);
        // On snow the level is reduced by half as many decibels as that of a fall: the feet reach the ground below.
        let soft = self.soft().sqrt();
        if stride.first {
            // The report precedes the contact by at most one frame, which compensates for part of the output latency.
            return self.feet(mix(ARRIVES, stride.hard) * soft / self.soft(), 1.0);
        }
        let (side, high) = (if stride.right { SIDE } else { -SIDE }, mix(STRIDES, stride.hard));
        let g = &mut self.grains;
        let all = high * g.unlike(0.08) * self.strong[0];
        let [a, b] = [0.07, 0.06].map(|by| g.unlike(by));
        g.strike(stride.after, (134.0 * a, Round, 0.80 * all * soft), (64.0 * b, Thud, all * soft), 0.004, side);
        self.sinks(stride.after, 0.7 * SINKS[0], CRUNCHES[0] * all.min(1.0).sqrt(), side);
        (self.last, self.side, self.ago) = (high, side.signum(), 0.0);
    }

    /// Share of an impact that remains, relative to hard ground.
    fn soft(&self) -> f32 {
        self.snow.map_or(1.0, |snow| snow.softens())
    }

    /// Crunch of the snow, if any, in `after` seconds. `long`: duration on snow of usual depth (s); `loud`: level.
    fn sinks(&mut self, after: f32, long: f32, loud: f32, side: f32) {
        if let Some(snow) = &self.snow {
            self.crunch.sinks(snow, after + THEN, long, loud, side, true);
        }
    }

    /// The knees, one or two hands, and a roll, in `after` seconds. `hard`: severity of the landing.
    fn kneels(&mut self, hard: f32, after: f32) {
        (self.last, self.ago, self.knees) = (0.6 * landing(hard), 0.0, None);
        let (soft, g, first) = (self.soft(), &mut self.grains, self.side);
        // After a low jump the knees only bend, they do not touch the ground.
        let bends = mix([0.45, 1.0], (hard / 0.40).min(1.0));
        let all = bends * if self.snow.is_some() { falling(OTHERS, hard) } else { landing(hard) } * g.unlike(0.12) * self.strong[1];
        let (loud, mut at) = (all * soft, after);
        if self.snow.is_some() {
            if hard >= SINKS_IN {
                let (part, [a, b]) = (DEEPER * g.unlike(0.15), [0.10, 0.08].map(|by| g.unlike(by)));
                g.strike(at, (132.0 * a, Round, part * loud.min(1.4)), (80.0 * b, Round, 0.9 * part * loud), 0.004, 0.7 * first);
                self.sinks(at, SINKS[1], CRUNCHES[1] * all.min(1.0).sqrt(), 0.7 * first);
            }
            return;
        }
        if self.onto {
            // Single knocks here as well.
            let loud = bends * falling(OTHERS, hard) * g.unlike(0.12) * self.strong[1];
            for (i, part) in [0.58, 0.40].into_iter().enumerate().take(if hard < ALSO { 1 } else { 2 }) {
                let [a, b, c] = [0.10, 0.07, 0.14].map(|by| g.unlike(by));
                let side = if i % 2 == 0 { 0.9 } else { -0.9 } * first;
                g.strike(at, (150.0 * a, Round, part * c * loud), (LOW[1] * b, Knock, 0.85 * part * c * loud), 0.002, side);
                at += mix([0.060, 0.090], g.dice.roll());
            }
            return;
        }
        for (i, part) in [0.52, 0.36, 0.26].into_iter().enumerate() {
            // The harder the landing, the more body parts follow.
            if i > 0 && g.dice.roll() > 0.45 + 0.9 * hard {
                break;
            }
            let [a, b, c] = [0.12, 0.08, 0.18].map(|by| g.unlike(by));
            let side = if i % 2 == 0 { 0.9 } else { -0.9 } * first;
            g.strike(at, (138.0 * a, Round, part * c * loud.min(1.4)), (71.0 * b, Thud, 0.85 * part * c * loud), 0.004, side);
            at += mix([0.024, 0.062], g.dice.roll());
        }
        let many = 4 + (4.9 * hard * g.unlike(0.3)) as usize;
        let long = mix([0.13, 0.24], hard) * g.unlike(0.15);
        self.rolls(at + 0.012, long, many, 0.34 * loud.min(1.4));
    }

    /// Clothes and soft body parts, from one side to the other: `many` irregular brushes, none stronger than `loud`.
    fn rolls(&mut self, after: f32, long: f32, many: usize, loud: f32) {
        let (g, first) = (&mut self.grains, self.side);
        for i in 0..many {
            let at = (i as f32 + g.dice.roll()) / many as f32;
            let by = mix([1.0, 0.35], at) * mix([0.35, 1.0], g.dice.roll());
            let hz = mix([72.0, 128.0], g.dice.roll());
            let shape = if g.dice.roll() < 0.6 { Round } else { Long };
            let side = (first * mix([0.9, -0.9], at) + 0.5 * (g.dice.roll() - 0.5)).clamp(-1.0, 1.0);
            g.hit(after + long * at, hz, shape, by * loud, side);
        }
    }

    /// A body part hits something: a knock, or from the severity [`LIGHT`] on one round pulse and the brush of the clothes.
    fn touches(&mut self, hard: f32, side: f32) {
        self.seen = false;
        self.tells("touches", hard);
        let (soft, g) = (self.soft(), &mut self.grains);
        if hard < LIGHT {
            let all = mix(KNOCKS, hard) * g.unlike(0.12) * self.strong[1];
            let loud = all * soft;
            let [a, b, c] = [0.10, 0.07, 0.15].map(|by| g.unlike(by));
            g.strike(0.0, (mix([156.0, 138.0], hard) * a, Round, 0.95 * loud), (mix([98.0, LOW[0]], hard) * b, Knock, mix([0.55, 1.0], hard) * c * loud), 0.002, side);
            (self.last, self.side, self.ago) = (mix(TOUCHES, hard), if side < 0.0 { -1.0 } else { 1.0 }, 0.0);
            return self.sinks(0.0, SINKS[2], CRUNCHES[1] * all.min(1.0).sqrt(), side);
        }
        let all = mix(TOUCHES, hard) * g.unlike(0.12) * self.strong[1];
        let loud = all * soft;
        let [a, b, c] = [0.12, 0.10, 0.20].map(|by| g.unlike(by));
        g.strike(0.0, (mix([148.0, 126.0], hard) * a, Round, (0.95 * loud).min(0.95)), (mix([80.0, 62.0], hard) * b, Thud, mix([0.55, 1.0], hard) * c * loud), 0.004, side);
        let many = 1 + (2.9 * g.dice.roll()) as usize;
        (self.last, self.side, self.ago) = (mix(TOUCHES, hard), if side < 0.0 { -1.0 } else { 1.0 }, 0.0);
        if self.snow.is_some() {
            return self.sinks(0.0, SINKS[2], CRUNCHES[1] * all.min(1.0).sqrt(), side);
        }
        self.rolls(0.024, 0.030 * many as f32, many, 0.34 * loud.min(1.0));
    }

    /// Resets the state when the player is no longer on foot. Pulses that are already scheduled are completed.
    pub(super) fn rests(&mut self) {
        (self.heard, self.falls, self.felt, self.jolt.3, self.ago, self.knees) = (None, 0.0, 0.0, 9.0, 9.0, None);
    }

    /// Expected level within the next `frames`, at the level of the title's mix (for order.rs).
    pub(super) fn soon(&self, frames: i32) -> f32 {
        self.grains.soon(frames).max(self.crunch.soon(frames)) / LOUDER
    }

    /// Adds the effect to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        self.grains.blend(block);
        self.crunch.add(block, 1.0 / LOUDER);
    }

    /// Summary for the log since the last call; None: no contact.
    pub(super) fn told(&mut self) -> Option<String> {
        let told = std::mem::replace(&mut self.told, Vec::with_capacity(TOLD));
        let each: Vec<_> = told.iter().map(|(hard, lands)| format!("{hard:.2}{}", if *lands { "f" } else { "" })).collect();
        (!each.is_empty()).then(|| format!("falls {} (0 a touch, 1 all there is; f: on the feet)", each.join(" ")))
    }
}

/// Maximum number of contacts per summary.
const TOLD: usize = 12;

#[cfg(test)]
pub(super) mod tests {
    use super::super::felt;
    use super::super::grain::{HIGHEST, tests::{between, force}};
    use super::*;

    /// Input to a [`Body`]: the fall speed (0: no fall), a sound of the title with its level, or a jolt.
    #[derive(Clone, Copy)]
    pub(crate) enum News {
        Falls(f32),
        Sound(What, f32),
        Jolt(u32, [f32; 3]),
    }
    use News::*;

    const THUD: What = What::Bank(1570);

    /// `seconds` of output at the actuators, with each input applied at its time (s).
    fn made(body: &mut Body, seconds: f32, news: &[(f32, News)]) -> Vec<[f32; 2]> {
        let (mut all, mut falls) = (vec![[0.0; 2]; (seconds * RATE) as usize], 0.0);
        for (i, block) in all.chunks_mut(480).enumerate() {
            for (_, n) in news.iter().filter(|n| ((n.0 * 100.0).round() as usize) == i) {
                match *n {
                    Falls(v) => falls = v,
                    Sound(what, loud) => body.hears(what, [loud; 2]),
                    Jolt(n, by) => body.jolts(n, by),
                }
            }
            body.turn(block.len(), falls, [1.0; 2]);
            body.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    /// A fall with this speed (m/s) that ends after 0.1 s.
    fn falls(seed: u64, fast: f32) -> Vec<[f32; 2]> {
        made(&mut Body::new(seed), 1.0, &[(0.0, Falls(fast)), (0.1, Sound(What::Bank(35), 0.05)), (0.45, Falls(0.0))])
    }

    const SNOW: Under = Under { deep: 0.67, trodden: false, wet: 0.0 };

    /// The same on this snow.
    fn into(seed: u64, fast: f32, snow: Option<Under>) -> Vec<[f32; 2]> {
        let mut body = Body { snow, ..Body::new(seed) };
        made(&mut body, 1.0, &[(0.0, Falls(fast)), (0.1, Sound(What::Bank(35), 0.05)), (0.45, Falls(0.0))])
    }

    fn top(of: &[[f32; 2]]) -> f32 {
        of.iter().flatten().fold(0.0, |t, x| t.max(x.abs()))
    }

    fn mean(of: impl Fn(u64) -> f32) -> f32 {
        (0..24).map(|s| of(2 * s + 1)).sum::<f32>() / 24.0
    }

    #[test]
    fn a_fall_starts_with_the_feet_and_ends_with_the_body() {
        for (seed, fast) in [(1, 6.0), (3, 9.0), (5, 12.0), (7, 17.0), (9, 30.0)] {
            let all = falls(seed, fast);
            let cut = |from: f32, to: f32| &all[(from * RATE) as usize..(to * RATE) as usize];
            assert_eq!(top(cut(0.0, 0.1)), 0.0);
            let of = |from: f32, to: f32| force(cut(from, to), 0).max(force(cut(from, to), 1));
            let [feet, knees, rest] = [of(0.1, 0.175), of(0.175, 0.32), of(0.36, 0.52)];
            assert!(feet > if fast < 7.0 { 0.8 } else { 1.2 } && (0.15..0.95).contains(&(knees / feet)) && rest < 0.6 * feet, "{fast}: {feet} {knees} {rest}");
            assert!(top(cut(0.80, 1.0)) == 0.0, "{fast}: it is over");
        }
        // The force increases with the fall speed, in distinguishable steps. The signal stays within the limit.
        let forces = [4.7, 6.3, 8.5, 12.0, 17.0].map(|v| mean(|s| force(&falls(s, v), 0)));
        assert!(forces.windows(2).all(|w| w[1] > 1.20 * w[0]) && (0.3..1.0).contains(&forces[0]) && (4.0..7.5).contains(&forces[4]), "{forces:?} m/s2");
        assert!((0..40).all(|s| top(&falls(s, 30.0)) <= HIGHEST));
    }

    /// The script detects the stop at 0.1 s, and the title's sounds follow after 70 ms (measured for a fall off a
    /// roof).
    #[test]
    fn a_landing_is_made_as_it_is_seen_and_its_sounds_are_no_other() {
        let news = |fast: f32, up: f32| [
            (0.0, Falls(fast)), (0.1, Jolt(4, [0.2, 0.0, up])), (0.17, Sound(What::Bank(35), 0.05)), (0.17, Sound(THUD, 0.10)), (0.18, Sound(What::Bank(1642), 0.09)), (0.45, Falls(0.0)),
        ];
        let of = |solid: bool, sheet: bool, fast: f32, up: f32| {
            let mut body = Body { solid, sheet, ..Body::new(5) };
            let all = made(&mut body, 1.0, &news(fast, up));
            (all.iter().position(|x| x[0].abs().max(x[1].abs()) > 0.1).map_or(0, |i| i / 48), body.told)
        };
        for (sheet, fast) in [(false, 6.3), (false, 16.1), (true, 3.0)] {
            let (at, told) = of(true, sheet, fast, 0.9 * fast);
            assert!((100..104).contains(&at) && told.len() == 1 && told[0].1, "{fast}: {at} ms, {told:?}");
        }
        // Nothing solid is below (a dive), or a parachute opens: only the title's sounds trigger a landing.
        for (solid, up) in [(false, 5.7), (true, 1.5)] {
            let (at, told) = of(solid, false, 6.3, up);
            assert!((170..174).contains(&at) && told.len() == 1, "{at} ms, {told:?}");
        }
        // Walking, or jumping off the ground: no effect.
        let mut body = Body { solid: true, ..Body::new(5) };
        assert_eq!(top(&made(&mut body, 0.5, &[(0.0, Falls(0.3)), (0.1, Jolt(1, [0.0, 0.0, 4.0])), (0.3, Falls(3.9)), (0.35, Jolt(2, [0.0, 0.0, 3.9]))])), 0.0);
    }

    #[test]
    fn the_energy_of_an_impact_lies_in_the_effective_range() {
        for (v, snow) in [(6.0, None), (10.0, None), (17.0, None), (5.0, Some(SNOW)), (10.0, Some(SNOW)), (17.0, Some(SNOW))] {
            let all: Vec<f32> = (0..12).flat_map(|s| into(2 * s + 1, v, snow)[4800..24_000].to_vec()).map(|x| x[0]).collect();
            let [low, high] = [between(&all, 5, 60), between(&all, 320, 800)];
            assert!(low < 0.20 && high < if snow.is_some() { 0.06 } else { 0.02 }, "{v} {snow:?}: {low} under 60 Hz, {high} over 320");
        }
    }

    /// The deeper the snow, the weaker the impact. It is one short push and a crunch, not a series of low pulses.
    #[test]
    fn a_landing_in_snow_is_soft_and_brief() {
        let feet = |of: &[[f32; 2]]| force(&of[4800..8400], 0) + force(&of[4800..8400], 1);
        let strong = |of: &[[f32; 2]], from: usize, to: usize| of[from..to].iter().flatten().map(|x| x * x).sum::<f32>().sqrt();
        for v in [5.0, 7.0, 10.0, 15.0] {
            let of = |snow: Option<Under>| move |s: u64| into(s, v, snow);
            let (hard, usual, deep, firm) = (of(None), of(Some(SNOW)), of(Some(Under { deep: 1.0, ..SNOW })), of(Some(Under { deep: 0.45, trodden: true, ..SNOW })));
            let blows = [mean(|s| feet(&hard(s))), mean(|s| feet(&firm(s))), mean(|s| feet(&usual(s))), mean(|s| feet(&deep(s)))];
            assert!(blows.windows(2).all(|w| w[1] < 0.97 * w[0]) && blows[2] < 0.75 * blows[0], "{v}: {blows:?}");
            // The crunch: from 40 to 90 ms after the feet, mostly above 110 Hz. The deeper the snow, the longer.
            let after = |of: &dyn Fn(u64) -> Vec<[f32; 2]>| mean(|s| strong(&of(s), 6900, 9120));
            assert!(after(&usual) > 0.5 && after(&deep) > after(&firm), "{v}: {} {} {}", after(&usual), after(&deep), after(&firm));
            let crunch: Vec<f32> = (0..12).flat_map(|s| usual(2 * s + 1)[6900..8600].to_vec()).map(|x| x[0] + x[1]).collect();
            let level = |of: &[f32]| felt::over(of);
            let [push, crunches] = [(4800, 6700), (6900, 9120)].map(|(from, to)| mean(|s| { let all = usual(s); (0..2).map(|hand| level(&all[from..to].iter().map(|x| x[hand]).collect::<Vec<_>>())).fold(f32::MIN, f32::max) }));
            println!("{v} m/s into snow: push {push:.1} dB, crunch {crunches:.1} dB, {:.0}% of it under 110 Hz", 100.0 * between(&crunch, 5, 110));
            assert!((25.0..34.0).contains(&crunches) && push > crunches + 2.0 && between(&crunch, 5, 110) < 0.25, "{v}: {push} {crunches} {}", between(&crunch, 5, 110));
            // It is over within 270 ms, after a small fall within 170 ms. On hard ground it lasts longer.
            let ends = |of: &dyn Fn(u64) -> Vec<[f32; 2]>| (0..24).map(|s| of(2 * s + 1).iter().rposition(|x| x[0].abs().max(x[1].abs()) > 0.004).unwrap() as f32 / 48.0 - 100.0).fold(0.0, f32::max);
            assert!(ends(&usual) < if v < 8.0 { 170.0 } else { 270.0 } && ends(&hard) > ends(&usual) + 40.0, "{v}: {} {} ms", ends(&usual), ends(&hard));
        }
        // A body part that hits the ground.
        let thud = |snow: Option<Under>, s: u64| made(&mut Body { snow, ..Body::new(s) }, 0.6, &[(0.1, Sound(THUD, 0.1))]);
        let [bare, white] = [None, Some(SNOW)].map(|snow| mean(|s| top(&thud(snow, s))));
        assert!(white < 0.8 * bare && (0..12).all(|s| top(&thud(Some(SNOW), s)[4800 + 48 * 150..]) < 0.004), "{bare} {white}");
    }

    /// A small jump, on the spot or from a kerb: the title's own effect is kept on any ground, and snow crunches under it once.
    #[test]
    fn snow_crunches_under_a_small_jump() {
        let shoe = What::Bank(35);
        assert_eq!([(2.0, shoe), (3.0, shoe), (4.5, shoe), (4.7, shoe), (3.5, THUD)].map(|(falls, what)| hops(what, falls)), [false, true, true, false, false]);
        assert_eq!([3.0, 4.5, 4.7].map(|falls| takes(shoe, 0.02, falls, false)), [false, false, true]);
        let hop = |snow: Option<Under>, falls: f32, seed: u64| {
            let mut body = Body { snow, ..Body::new(seed) };
            let mut all = vec![[0.0f32; 2]; 24_000];
            for (i, block) in all.chunks_mut(480).enumerate() {
                body.turn(480, if i < 12 { falls } else { 0.0 }, [1.0; 2]);
                // Two sounds of the shoes, 20 ms apart.
                if i == 10 || i == 12 {
                    body.hops();
                }
                body.add(block);
            }
            assert!(body.told.is_empty());
            all.into_iter().map(|x| x.map(|x| x * LOUDER)).collect::<Vec<_>>()
        };
        assert_eq!(top(&hop(None, 4.0, 3)), 0.0);
        let level = |falls: f32| mean(|s| { let all = hop(Some(SNOW), falls, s); (0..2).map(|hand| felt::over(&all.iter().map(|x| x[hand]).collect::<Vec<_>>())).fold(f32::MIN, f32::max) });
        let [low, high] = [2.9, 4.5].map(level);
        println!("a small jump into snow: {low:.1} to {high:.1} dB");
        assert!((23.0..27.0).contains(&low) && (25.0..29.0).contains(&high) && high > low + 1.0, "{low} {high}");
        assert!((0..20).all(|s| { let all = hop(Some(SNOW), 4.0, s); top(&all[..4800]) == 0.0 && top(&all[4800 + 48 * 160..]) < 0.004 }));
    }

    /// On sheet metal a landing begins with a lower fall, and is one short knock with a ring.
    #[test]
    fn sheet_metal_rings_under_the_body() {
        let onto = |s: u64, v: f32, sheet: bool| made(&mut Body { sheet, ..Body::new(s) }, 1.0, &[(0.0, Falls(v)), (0.1, Sound(What::Bank(35), 0.05)), (0.45, Falls(0.0))]);
        let of = |v: f32| mean(|s| felt_as(&onto(s, v, true), 95, 150).0);
        let levels = [2.0, 3.0, 4.0, 6.5, 9.0, 14.0].map(of);
        assert!(levels.windows(2).all(|w| w[1] > w[0] + 0.5) && (32.0..37.0).contains(&levels[0]), "{levels:?} dB");
        let sharp = |sheet: bool| mean(|s| between(&onto(s, 9.0, sheet)[4800..6240].iter().map(|x| x[0] + x[1]).collect::<Vec<_>>(), 180, 800));
        assert!(sharp(true) > 1.3 * sharp(false), "{} {}", sharp(true), sharp(false));
        // One knock and its ring. After such a low fall the knees do not follow; off a roof they do.
        assert!((0..20).all(|s| top(&onto(s, 3.8, true)[4800 + 48 * 40..]) == 0.0));
        assert!(mean(|s| top(&onto(s, 9.0, true)[4800 + 48 * 70..])) > 0.1);
        let shoes = What::Bank(35);
        assert_eq!([(1.5, true), (2.5, true), (2.5, false), (4.8, false)].map(|(v, sheet)| takes(shoes, 0.02, v, sheet)), [false, true, false, true]);
    }

    /// Each contact on sheet metal and each light one is perceived as an impact: it stays within 10 dB of its peak for less than
    /// 30 ms. A harder one of a body part is a round pulse with the clothes after it.
    #[test]
    fn a_knock_is_not_a_vibration() {
        let down = |v: f32| [(0.0, Falls(v)), (0.1, Sound(What::Bank(35), 0.05)), (0.45, Falls(0.0))];
        let longest = |of: &dyn Fn(u64) -> Vec<[f32; 2]>| (0..24).map(|s| felt_as(&of(2 * s + 1), 95, 150).1).fold(0.0, f32::max);
        for v in [2.5, 5.0, 8.0, 12.0, 17.0, 30.0] {
            let long = longest(&|s| made(&mut Body { sheet: true, ..Body::new(s) }, 0.6, &down(v)));
            assert!(long < 30.0, "{v} m/s: {long} ms");
        }
        let part = |loud: f32| longest(&|s| made(&mut Body::new(s), 0.6, &[(0.1, Sound(THUD, loud))]));
        assert!([0.03, 0.04, 0.05].iter().all(|loud| by_sound(THUD, *loud) < LIGHT && part(*loud) < 30.0), "{} {}", part(0.03), part(0.05));
        assert!(by_sound(THUD, 0.2) > LIGHT && part(0.2) > 30.0);
    }

    /// Highest strength from `from` to `to` ms (dB above the perception threshold), and for how long it stays within 10 dB of it (ms):
    /// of both hands the stronger one.
    fn felt_as(all: &[[f32; 2]], from: usize, to: usize) -> (f32, f32) {
        [0, 1].map(|hand| felt::lasts(&all[48 * from..48 * to].iter().map(|x| x[hand]).collect::<Vec<_>>())).into_iter().fold((f32::MIN, 0.0), |a, b| if b.0 > a.0 { b } else { a })
    }

    /// Severity of each contact, and whether it was on the feet.
    fn told(news: &[(f32, News)]) -> Vec<(f32, bool)> {
        let mut body = Body::new(5);
        made(&mut body, 1.5, news);
        body.told
    }

    #[test]
    fn the_contact_of_the_knees_is_read() {
        let first = |news: &[(f32, News)]| {
            let all = made(&mut Body::new(11), 1.0, news);
            // Time after the feet at which the signal starts again after a pause (ms).
            let ms: Vec<f32> = all[4800..].chunks(48).map(top).collect();
            (66..200).find(|&i| ms[i] > 0.05).unwrap()
        };
        let down = [(0.0, Falls(7.0)), (0.1, Sound(THUD, 0.05))];
        let by_itself = first(&down);
        assert!((80..140).contains(&by_itself), "{by_itself}");
        let heard = first(&[down[0], down[1], (0.16, Sound(THUD, 0.10))]);
        assert!((68..76).contains(&heard), "{heard}");
        // A sound that begins 30 ms after the landing belongs to the feet.
        assert_eq!(first(&[down[0], down[1], (0.13, Sound(THUD, 0.10))]), by_itself);
    }

    #[test]
    fn each_body_part_is_one_knock_in_a_tumble() {
        // Falling down stairs: three groups of sounds.
        let stairs = [(0.10, 0.05), (0.12, 0.10), (0.14, 0.10), (0.40, 0.18), (0.41, 0.05), (0.70, 0.08), (0.72, 0.08)];
        let all = told(&stairs.map(|(at, loud)| (at, Sound(THUD, loud))));
        assert!(all.len() == 4 && all.iter().all(|t| !t.1), "the second is twice as loud as the first: {all:?}");
        // Off a roof onto a car, and then off the car: two landings.
        let twice = told(&[(0.0, Falls(8.0)), (0.1, Sound(THUD, 0.1)), (0.5, Falls(0.0)), (0.6, Falls(7.0)), (0.7, Sound(THUD, 0.1))]);
        assert_eq!(twice.iter().filter(|t| t.1).count(), 2, "{twice:?}");
        // Hit by a car: the script's report arrives before, with or after the sound.
        for at in [0.17, 0.20, 0.24] {
            let hit = told(&[(0.20, Sound(THUD, 0.05)), (at, Jolt(1, [-9.0, 6.0, 0.0]))]);
            assert!(hit.last().is_some_and(|t| t.0 > 0.45) && hit.len() <= 2, "{at}: {hit:?}");
        }
        assert_eq!(told(&[(0.20, Sound(THUD, 0.05)), (0.40, Jolt(1, [-9.0, 6.0, 0.0]))]).len(), 1, "much later it is not of this");
        let mut body = Body::new(3);
        let struck = made(&mut body, 0.5, &[(0.1, Jolt(1, [-9.0, 1.0, 0.0])), (0.1, Sound(THUD, 0.05))]);
        assert!(struck.iter().fold(0.0f32, |t, x| t.max(x[1].abs())) > 1.5 * struck.iter().fold(0.0f32, |t, x| t.max(x[0].abs())), "from the right");
    }

    /// Output of steps of a player who runs on after an exit, each at its time (s).
    fn runs_on(seed: u64, snow: Option<Under>, strong: f32, steps: &[(f32, Stride)]) -> Vec<[f32; 2]> {
        let mut body = Body::new(seed);
        body.snow = snow;
        let mut all = vec![[0.0; 2]; 38_400];
        for (i, block) in all.chunks_mut(480).enumerate() {
            let now = i as f32 * 0.01;
            steps.iter().filter(|s| (now..now + 0.01).contains(&s.0)).for_each(|s| stride(s.1));
            body.turn(block.len(), 0.0, [strong; 2]);
            body.add(block);
        }
        all.iter().map(|x| x.map(|x| x * LOUDER)).collect()
    }

    /// The first contact after an exit is felt equally in both hands, at 33 to 38 dB; each heavy step after it at 27.5
    /// to 33.5 dB, 6 dB more strongly on the side of the foot. On snow both are weaker by at most 3 dB.
    #[test]
    fn steps_after_an_exit_have_their_levels() {
        let level = |of: &[[f32; 2]]| [0, 1].map(|hand| felt::over(&of.iter().map(|x| x[hand]).collect::<Vec<_>>()));
        let snow = Some(Under { deep: 0.66, trodden: false, wet: 0.0 });
        for (first, hard, range) in [(true, 0.0, 32.8..35.2), (true, 1.0, 35.8..38.2), (false, 0.0, 27.5..28.5), (false, 1.0, 32.5..33.5)] {
            let mean = |snow: Option<Under>, right: bool| {
                let all: Vec<_> = (1..24).map(|seed| level(&runs_on(seed, snow, 1.0, &[(0.1, Stride { right, first, hard, after: 0.0 })]))).collect();
                [0, 1].map(|hand| all.iter().map(|x| x[hand]).sum::<f32>() / all.len() as f32)
            };
            let ([left, right], [other, _]) = (mean(None, true), mean(None, false));
            assert!(range.contains(&right.max(left)), "{first}, {hard}: {left} and {right}");
            assert!(if first { (left - right).abs() < 1.0 } else { (5.0..7.0).contains(&(right - left)) && (other - right).abs() < 0.3 }, "{first}, {hard}: {left} and {right}, {other}");
            let [_, white] = mean(snow, true);
            assert!((-0.5..4.5).contains(&(right - white)), "{first}, {hard}: {right}, on snow {white}");
        }
    }

    /// Steps closer than 0.1 s are omitted, as are all if the strength of landings is 0.
    #[test]
    fn steps_after_an_exit_remain_separate() {
        let of = |right: bool| Stride { right, first: false, hard: 1.0, after: 0.0 };
        let steps = [(0.10, of(true)), (0.16, of(false)), (0.36, of(false))];
        let all = runs_on(3, None, 1.0, &steps);
        let peak = |from: f32, hand: usize| all[(from * RATE) as usize..][..4800].iter().fold(0.0f32, |t, x| t.max(x[hand].abs()));
        assert!(peak(0.10, 1) > 1.8 * peak(0.10, 0) && peak(0.36, 0) > 1.8 * peak(0.36, 1), "{} {} {} {}", peak(0.10, 0), peak(0.10, 1), peak(0.36, 0), peak(0.36, 1));
        assert_eq!(top(&runs_on(3, None, 0.0, &steps)), 0.0);
        assert!(taken().is_empty());
    }

    #[test]
    fn no_two_are_alike() {
        let all: Vec<_> = (0..40).map(|s| falls(2 * s + 1, 10.0)).collect();
        let strong = |of: &[[f32; 2]]| of.iter().flatten().map(|x| x * x).sum::<f32>().sqrt();
        let like = |a: &[[f32; 2]], b: &[[f32; 2]]| (a.iter().zip(b).map(|(a, b)| a[0] * b[0] + a[1] * b[1]).sum::<f32>() / strong(a) / strong(b)).abs();
        let alike: Vec<f32> = all.windows(2).map(|w| like(&w[0], &w[1])).collect();
        assert!(alike.iter().sum::<f32>() < 0.75 * alike.len() as f32, "{alike:?}");
    }

    #[test]
    fn each_of_the_two_options_disables_its_own_part() {
        let one = |strong: [f32; 2]| {
            let mut body = Body::new(3);
            body.hears(THUD, [0.1; 2]);
            let mut all = vec![[0.0f32; 2]; 48_000];
            all.chunks_mut(480).for_each(|b| { body.turn(480, 9.0, strong); body.add(b); });
            [top(&all[..3600]), top(&all[3600..])]
        };
        assert_eq!(one([0.0; 2]), [0.0; 2]);
        let [feet, rest, thrice] = [one([1.0, 0.0]), one([0.0, 1.0]), one([3.0; 2])];
        assert!(feet[0] > 0.0 && feet[1] == 0.0 && rest[0] == 0.0 && rest[1] > 0.0, "{feet:?} {rest:?}");
        assert!(thrice[0] * LOUDER <= HIGHEST && thrice[0] > feet[0]);
    }
}
