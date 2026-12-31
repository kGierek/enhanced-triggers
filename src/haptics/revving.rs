//! The engine of a stationary car, truck or motorcycle in the grips: while the player holds the vehicle with the handbrake or the
//! brake and revs the engine up, both hands feel it run, as through the steering wheel. Nothing is felt at idle, nothing as the vehicle
//! sets off, and nothing while driving: from the configured speed on it is gone, and with it the title's own sound of an engine
//! that runs (level.rs). Only with the camera close behind the vehicle
//! (behind.rs) its sound at idle is felt as well: the closer, the stronger ([`Revving::behind`]).
//!
//! - What is felt is the title's own sound of this engine (motor.rs), with everything that makes one engine different from
//!   another. Its strength follows the engine speed and the accelerator ([`LEVELS`]).
//! - If the title does not mix such a sound, single combustions take its place ([`Fires`]): one short pulse for each
//!   stroke. At low revs they are felt one by one, at high revs they merge into a rough growl. The cylinders of an engine
//!   differ from each other in a fixed pattern, and no two combustions are identical. When the throttle is opened
//!   suddenly, the car rocks: one soft push.
//! - The roar before a gear change (roar.rs) takes the place of all this, at a standstill as well.
//! - Under power an engine vibrates more than while it runs down ([`RUNS_DOWN`]). At the rev limiter the revs fall
//!   several times a second, which is felt as its stutter.
//! - The shell of the controller resonates at 57 Hz, and the sensitivity of the hand depends on the frequency as well.
//!   Both are compensated for ([`faintest`]).

use std::f32::consts::SQRT_2;

use super::LOUDER;
use super::grain::{Grains, Shape};
use super::motor::Motor;
use super::rain::{Dice, RATE, mix};
use super::road::Glide;
use super::roar::Roar;
use super::soft::Filter;

/// Type of the vehicle, for the pitch of its engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(crate) enum Sort {
    Car,
    Motorcycle,
    Truck,
}

/// The engine in one game frame. Contains four-byte numbers only, as it is a part of [`super::road::Rolls`].
#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[repr(C)]
pub(crate) struct Runs {
    /// Engine speed, idle speed and redline (revolutions per minute). All 0: no combustion engine is running.
    pub rpm: f32,
    pub idle: f32,
    pub redline: f32,
    /// [`Sort`].
    pub sort: u32,
}

/// Number of combustions per second just above idle and at the redline, and the frequency of each pulse (Hz), for each
/// [`Sort`].
const HZ: [[f32; 2]; 3] = [[28.0, 92.0], [32.0, 108.0], [24.0, 80.0]];
const PULSE: [[f32; 2]; 3] = [[84.0, 122.0], [92.0, 134.0], [76.0, 108.0]];
/// Numbers of cylinders of which one is selected for each engine, by which share the weakest cylinder can be weaker than
/// the strongest one, and by which share of the interval a cylinder can fire late, for each [`Sort`].
const CYLINDERS: [[usize; 3]; 3] = [[4, 6, 8], [2, 3, 4], [6, 6, 8]];
const UNEVEN: [f32; 3] = [0.60, 0.65, 0.55];
const LATE: [f32; 3] = [0.14, 0.22, 0.12];
/// The same from one combustion to the next (plus or minus).
const UNLIKE: [f32; 2] = [0.16, 0.05];
/// The push as the throttle is opened: its frequency (Hz) and level (dB above the perception threshold); the change of
/// the revs per second, as a share of the range, that counts as sudden; the share of the range below which the engine
/// must have been before, and the time during which no further push follows (s).
const ROCKS: (f32, f32) = (47.0, 21.0);
const SUDDEN: f32 = 1.2;
const CALM: f32 = 0.30;
const ONCE: f32 = 0.60;
/// Level just above idle and at the redline under power (dB above the perception threshold, on average; the maxima are 3
/// to 6 dB higher), and the exponent of its course over the range. Below that, the difference of the title's sound and
/// of the combustions, whose maxima are higher in relation to the average.
const LEVELS: [f32; 2] = [13.5, 24.7];
const COURSE: f32 = 0.6;
const OF_SOUND: f32 = 1.0;
const OF_FIRES: f32 = 0.0;
/// Peak of a pulse relative to the amplitude of a wave of the same average strength; and by which power of their rate
/// the combustions are weaker at high revs, where they overlap.
const PEAKS: f32 = 2.2;
const MERGE: f32 = 0.42;
/// Reduction of the level while the revs fall (dB), and the change of the revs per second, as a share of the range, at
/// which it is complete. Share of the full power at constant revs with a released and with a fully pressed accelerator.
const RUNS_DOWN: f32 = 5.0;
const FAST: f32 = 0.5;
const STEADY: [f32; 2] = [0.3, 1.0];
/// Reduction while driven wheels spin in snow as the vehicle sets off (dB).
const BESIDE: f32 = 3.0;
/// The same for the roar (dB).
const UNDER_SKIDS: f32 = 8.0;
/// The effect comes in between these multiples of the idle speed. It fades out from this share of the speed of the vehicle
/// at which it is gone, as configured.
const COMES: [f32; 2] = [1.06, 1.40];
const LEAVES: f32 = 1.0 / 3.0;
/// Speed of the vehicle below which it stands, and up to which the title's sound is analysed in any case (m/s).
const STANDS: f32 = 1.0;
const SLOW: f32 = 3.0;
/// The idle speed is the one at which the engine rests for this time (s) while the vehicle stands and the accelerator is
/// released, or at which it is close to the reported one: for some vehicles the latter is wrong. If the accelerator is
/// pressed further than [`PRESSED`] before the engine has rested, the reported one applies until then. An electric motor does
/// not turn at rest, and is not felt.
const RESTS: f32 = 0.30;
const PRESSED: f32 = 0.2;
/// Without a report for this time (s) the effect ends: the game's menu is open.
const OLD: f32 = 0.25;
/// Frequencies below this one (Hz) are not raised any further, as the actuators would have to move too far.
const LOWEST: f32 = 30.0;
/// Share of [`RUNS_DOWN`] that applies to the title's sound, which becomes quieter by itself; and the time in which one
/// source replaces the other (s).
const BY_ITSELF: f32 = 0.6;
const CHANGES: f32 = 0.05;
/// The analysis of that sound continues for this time (s) while other effects take the place of this one, as in a cutscene (scenes.rs).
const REMAINS: f32 = 5.0;

/// In the roar and with the camera close behind the vehicle: as with an engine that starts (starter.rs), what is sharp in the sound is
/// raised: frequency (Hz) and Q factor of the filter, and by how much (dB); and it has the whole range of the actuators ([`ROUNDS`]).
const SHARP: [f32; 3] = [210.0, 0.8, 10.5];
const WHOLE: f32 = 0.66;

/// With the camera close behind the stationary vehicle: level of the sound at idle, with the camera at the largest distance and at the
/// smallest (dB, as [`LEVELS`]; what is sharp in it is raised here, too, so that its maxima have 24 to 30 dB); by how much it is stronger at
/// the redline (dB); how close the camera is as the sound has come in; and the time constant with which this follows the camera (s).
const CLOSE: [f32; 2] = [16.5, 24.0];
const CLIMBS: f32 = 5.0;
const COMES_IN: f32 = 0.2;
const FOLLOWS: f32 = 0.15;
/// From this share of the strength at a standstill on the sound of the roar, or that with the camera behind the vehicle, takes its place.
const ALIKE: f32 = 0.7;

/// Interval at which everything but the signal itself is updated (frames).
pub(super) const STEP: usize = 64;

/// Resonance of the shell: frequency (Hz) and Q factor; its acceleration above that at the actuators' full scale (m/s²);
/// and the sensitivity of a hand, as in felt.rs.
const RINGS: [f32; 2] = [57.0, 2.6];
const SHAKES: f32 = 4.9;
const FROM: f32 = 300.0;
const TO: [[f32; 2]; 2] = [[213.5, 0.826], [195.0, 0.553]];
const MUCH: f32 = 125.3;

/// Amplitude at the actuators (1: full scale) of the wave of this frequency (Hz) that a hand just perceives.
fn faintest(hz: f32) -> f32 {
    let hz = hz.max(LOWEST);
    let filter = |[at, sharp]: [f32; 2]| (1.0 - (hz / at).powi(2)).hypot(hz / at / sharp);
    let shell = SHAKES * (hz / RINGS[0]).powi(2) / filter(RINGS);
    let hand = MUCH / ((FROM / hz).hypot(1.0) * filter(TO[0]) * filter(TO[1]));
    SQRT_2 / (shell * hand)
}

fn part(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// Above this level at the actuators the peaks of the title's sound are rounded off, up to 1.5 times this level.
const ROUNDS: f32 = 0.36;

fn rounds(x: f32, most: f32) -> f32 {
    let over = x.abs() / most - 1.0;
    if over > 0.0 { (most * (1.0 + 0.5 * (2.0 * over).tanh())).copysign(x) } else { x }
}

/// Single combustions, for an engine whose sound is not known.
struct Fires {
    grains: Grains,
    /// Strength of each cylinder (0 to 1) and its delay as a share of the interval, and their number.
    each: [[f32; 2]; 8],
    many: usize,
    /// Which one is next, the time until then as a share of the interval, and the number of combustions so far.
    next: usize,
    after: f32,
    fired: u32,
}

impl Fires {
    fn new(seed: u64) -> Self {
        Self { grains: Grains::new(seed), each: [[1.0, 0.0]; 8], many: 4, next: 0, after: 0.0, fired: 0 }
    }

    /// Another engine: its number of cylinders and their pattern depend on nothing but its idle speed, its redline and
    /// the type of the vehicle, so the same engine always feels the same.
    fn of(&mut self, engine: &Runs) {
        let sort = engine.sort.min(2) as usize;
        let [idle, redline] = [engine.idle, engine.redline].map(|rpm| (rpm / 100.0).round() as u64);
        let mut dice = Dice((idle << 40 ^ redline << 16 ^ engine.sort as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        (0..4).for_each(|_| _ = dice.roll());
        self.many = CYLINDERS[sort][((dice.roll() * 3.0) as usize).min(2)];
        self.each = std::array::from_fn(|_| [1.0 - UNEVEN[sort] * dice.roll(), LATE[sort] * dice.roll()]);
        // One cylinder is the strongest, and one of the others the weakest.
        let weakest = 1 + ((dice.roll() * (self.many - 1) as f32) as usize).min(self.many - 2);
        (self.each[0][0], self.each[weakest][0]) = (1.0, 1.0 - UNEVEN[sort]);
        self.next = 0;
    }

    /// Schedules the combustions of the next `dt` seconds. `hz`: how many there are per second; `pulse`: frequency of
    /// each (Hz); `loud`: their level at the actuators.
    fn turn(&mut self, dt: f32, hz: f32, pulse: f32, loud: f32) {
        self.after -= dt * hz;
        while self.after < 0.0 {
            let [strong, late] = self.each[self.next];
            let after = dt + (self.after + late + UNLIKE[1] * self.grains.dice.roll()) / hz;
            let loud = loud * strong * self.grains.unlike(UNLIKE[0]);
            // All with the same polarity, as the rhythm would otherwise not be felt as a pitch.
            self.grains.click(after.max(0.0), pulse, loud, 0.0, false);
            (self.next, self.after, self.fired) = ((self.next + 1) % self.many, self.after + 1.0, self.fired + 1);
        }
    }
}

pub(super) struct Revving {
    motor: Motor,
    sharp: Filter,
    fires: Fires,
    /// The latest report, the time since then (s), and the change of the revs per second as a share of the range.
    now: Runs,
    since: f32,
    rises: f32,
    /// Engine speed (rpm) and speed of the vehicle (m/s) between the reports.
    rpm: Glide,
    goes: Glide,
    /// For how long the engine has rested (s), and its idle speed (rpm; 0: not known yet).
    rested: f32,
    idle: f32,
    /// Whether this engine has been on without turning: an electric motor.
    still: bool,
    /// Whether the vehicle stands, or rolls so slowly that the engine can be felt; and whether the player holds it in place.
    slow: bool,
    held: bool,
    /// Position of the accelerator (0 to 1), whether driven wheels spin in snow, and the configured strength (1 at 100%).
    gas: f32,
    skids: bool,
    strong: f32,
    /// Speed of the vehicle at which nothing is left of the effect (m/s).
    until: f32,
    roar: Roar,
    /// How close behind the stationary vehicle the camera is (0 to 1), as told and as it is felt, and the configured strength of that.
    close: f32,
    behind: f32,
    by: f32,
    /// Share of the filter that raises what is sharp.
    crisp: f32,
    /// Time since the strength was last above 0 (s).
    muted: f32,
    /// Whether the title's sound is analysed, and its share in what is felt (0: only the combustions).
    listens: bool,
    real: f32,
    /// The effect as a whole and its part at a standstill (0 to 1), and the reduction by falling revs and by a skid (dB).
    there: f32,
    stands: f32,
    down: f32,
    beside: f32,
    /// Share of the range between idle and redline, the type of the vehicle, whether the revs rise suddenly, and the time
    /// since the engine was last calm, since the throttle was opened suddenly, and since the last push (s).
    share: f32,
    sort: usize,
    sudden: bool,
    calm: f32,
    opened: f32,
    pushed: f32,
    /// Gain of the title's sound and level of the combustions (relative to the perception threshold) at the end of the
    /// last step, and the peak of the last block.
    was: [f32; 2],
    top: f32,
    /// For the log, since the last summary: duration (s), highest share of the range, duration with the title's sound, and duration at idle
    /// with the camera close behind the vehicle.
    told: [f32; 4],
}

impl Revving {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            motor: Motor::new(), sharp: Filter::hill(SHARP[0], SHARP[1], SHARP[2]), fires: Fires::new(seed), now: Runs::default(), since: 9.0, rises: 0.0, rpm: Glide::default(), goes: Glide::default(), rested: 0.0, idle: 0.0, still: false, slow: false, held: false, gas: 0.0, skids: false, strong: 0.0, until: SLOW, roar: Roar::new(seed.rotate_left(23)), close: 0.0, behind: 0.0, by: 0.0, crisp: 0.0, muted: 9.0,
            listens: false, real: 0.0, there: 0.0, stands: 0.0, down: RUNS_DOWN, beside: 0.0, share: 0.0, sort: 0, sudden: false, calm: 9.0, opened: 9.0, pushed: 9.0, was: [0.0; 2], top: 0.0, told: [0.0; 4],
        }
    }

    /// The engine, once per game frame. `goes`: speed of the vehicle (m/s).
    pub(super) fn tells(&mut self, now: Runs, goes: f32) {
        let took = std::mem::replace(&mut self.since, 0.0).clamp(0.008, OLD);
        let valid = now.rpm.is_finite() && now.idle.is_finite() && now.redline.is_finite() && goes.is_finite() && now.idle > 0.0 && now.redline > now.idle;
        // Another engine, not only slightly different values.
        let same = now.sort == self.now.sort && [(now.idle, self.now.idle), (now.redline, self.now.redline)].iter().all(|(is, was)| (is - was).abs() <= 0.02 * is.abs());
        if goes.is_finite() {
            self.goes.tells(goes.abs());
        }
        if !valid || !same || now.rpm < 0.5 * now.idle {
            (self.idle, self.rested, self.rises) = (0.0, 0.0, 0.0);
        }
        if valid && !same {
            self.fires.of(&now);
        }
        if !valid {
            self.now = Runs::default();
            return;
        }
        if same {
            self.rises = (now.rpm - self.now.rpm) / (now.redline - now.idle) / took;
        }
        // An engine that is on without turning has an electric motor, unless it rests at an idle speed later.
        self.still = same && self.still || now.rpm < 0.5 * now.idle;
        if self.idle == 0.0 && same && !self.still && self.gas > PRESSED {
            self.idle = now.idle;
        }
        let released = self.gas < 0.05 || (now.rpm / now.idle - 1.0).abs() < 0.03;
        let rests = same && goes.abs() < STANDS && self.rises.abs() < 0.06 && released && now.rpm >= 0.5 * now.idle;
        self.rested = if rests { self.rested + took } else { 0.0 };
        if self.rested >= RESTS {
            self.idle = now.rpm;
        }
        self.slow = goes.abs() < self.until.max(SLOW) || self.roar.listens();
        self.rpm.tells(now.rpm);
        self.now = now;
    }

    /// Called before each block. `gas`: position of the accelerator (0 to 1). `skids`: whether driven wheels spin
    /// in snow at the same time. `strong`: configured strength, 1 at 100%. `until`: speed at which nothing is left (m/s).
    pub(super) fn turn(&mut self, gas: f32, skids: bool, strong: f32, until: f32) {
        (self.gas, self.skids, self.strong, self.until, self.top) = (part(gas), skids, strong, until.max(0.1), 0.0);
        self.muted = if strong > 0.0 || self.roar.listens() { 0.0 } else { self.muted };
    }

    /// Called before each block, first: the roar as crate::roar gives it, and with which strength it is wanted.
    pub(super) fn roars(&mut self, now: crate::roar::Now, by: Option<f32>) {
        let under = UNDER_SKIDS * self.beside / BESIDE;
        self.roar.turn(if let crate::roar::Now::Roars(level) = now { crate::roar::Now::Roars(level - under) } else { now }, by);
    }

    /// Called before each block as well: whether the player holds the vehicle in place, with the handbrake or the brake.
    pub(super) fn holds(&mut self, held: bool) {
        self.held = held;
    }

    /// Called before each block as well: how close the camera is behind the vehicle while this stands (0 to 1), and the configured strength.
    pub(super) fn behind(&mut self, close: f32, strong: f32) {
        (self.close, self.by) = (part(close), strong);
    }

    /// Called before each block as well. `from`: number of its first frame in the title's mix. The title's sound is
    /// analysed before the engine revs up, so that its level is known by then.
    pub(super) fn hears(&mut self, from: u64) {
        self.motor.notes(self.now.rpm, self.real, self.there());
        self.listens = self.muted < REMAINS && self.since < OLD && self.now.idle > 0.0 && self.slow;
        self.motor.hears(from, self.listens);
    }

    /// Resets the state when the player is no longer in a vehicle.
    pub(super) fn rests(&mut self) {
        (self.now, self.since, self.idle, self.rested, self.goes) = (Runs::default(), 9.0, 0.0, 0.0, Glide::default());
    }

    /// Share of the engine that is left at this speed of the vehicle (m/s).
    fn left(&self, goes: f32) -> f32 {
        if self.held { part((self.until - goes) / ((1.0 - LEAVES) * self.until)) } else { 0.0 }
    }

    /// The same at the present speed.
    pub(super) fn stays(&self) -> f32 {
        self.left(self.goes.now())
    }

    /// Whether the engine is felt now.
    pub(super) fn there(&self) -> bool {
        self.was[0] + self.was[1] > 0.0 || self.roar.there()
    }

    /// Adds the effect to `block`, at the level of the title's mix.
    pub(super) fn add(&mut self, block: &mut [[f32; 2]]) {
        for piece in block.chunks_mut(STEP) {
            let dt = piece.len() as f32 / RATE;
            let (was, crisp, now) = (self.was, self.crisp, self.step(dt));
            self.was = now;
            if self.listens {
                let len = piece.len() as f32;
                for (i, to) in piece.iter_mut().enumerate() {
                    // The analysis continues at idle as well.
                    let part = (i + 1) as f32 / len;
                    let (x, top) = (self.motor.next(), mix([crisp, self.crisp], part));
                    let x = x + top * (self.sharp.step(0, x) - x);
                    let x = rounds(x * mix([was[0], now[0]], part), mix([ROUNDS, WHOLE], top));
                    self.top = self.top.max(x.abs());
                    *to = to.map(|to| to + x / LOUDER);
                }
            }
            if now[1] > 0.0 {
                let [hz, pulse] = [HZ, PULSE].map(|of| mix(of[self.sort], self.share));
                self.fires.turn(dt, hz, pulse, now[1] * faintest(pulse) * PEAKS * (HZ[self.sort][0] / hz).powf(MERGE));
            }
            self.top = self.top.max(self.fires.grains.levels()[0]).max(self.roar.soon());
            self.fires.grains.add(piece, 1.0 / LOUDER);
            self.roar.add(piece);
        }
    }

    /// The gain of the title's sound and the level of the combustions after the next `dt` seconds.
    fn step(&mut self, dt: f32) -> [f32; 2] {
        (self.since, self.muted) = (self.since + dt, self.muted + dt);
        let (rpm, goes, redline) = (self.rpm.step(dt), self.goes.step(dt), self.now.redline);
        let known = self.since < OLD && self.idle > 0.0 && redline > 1.2 * self.idle;
        let near = |is: &mut f32, to: f32, time: f32| *is += (to - *is) * (dt / time).min(1.0);
        let mut to = 0.0;
        if known {
            (self.share, self.sort) = (part((rpm - self.idle) / (redline - self.idle)), self.now.sort.min(2) as usize);
            let comes = part((rpm / self.idle - COMES[0]) / (COMES[1] - COMES[0]));
            to = comes * comes * (3.0 - 2.0 * comes) * self.left(goes);
            let power = mix(STEADY, self.gas);
            let power = if self.rises > 0.0 { mix([power, 1.0], part(self.rises / FAST)) } else { power * part(1.0 + self.rises / FAST) };
            near(&mut self.down, RUNS_DOWN * (1.0 - power), 0.030);
        }
        // The combustions take the place of a missing sound.
        near(&mut self.stands, if self.strong > 0.0 { to } else { 0.0 }, 0.030);
        near(&mut self.there, if self.strong > 0.0 { to } else { 0.0 }, 0.030);
        let own = self.roar.step(dt, rpm / redline.max(1.0), self.sort, self.listens && self.motor.there());
        let rest = self.roar.rest();
        near(&mut self.behind, if known { self.close } else { 0.0 }, FOLLOWS);
        near(&mut self.beside, if self.skids { BESIDE } else { 0.0 }, 0.080);
        let real = if self.listens && self.motor.there() { 1.0 } else { 0.0 };
        self.real = if self.there < 0.01 { real } else { self.real + (real - self.real).clamp(-dt / CHANGES, dt / CHANGES) };
        self.calm = if self.share < CALM && self.rises < 0.5 * SUDDEN { 0.0 } else { self.calm + dt };
        self.pushed += dt;
        self.opened += dt;
        let was = std::mem::replace(&mut self.sudden, self.rises > SUDDEN);
        if self.sudden && !was && self.calm < 0.25 && self.pushed > ONCE {
            self.opened = 0.0;
        }
        let loud = |level: f32, share: f32| 10f32.powf(level / 20.0) * self.strong * share;
        // With the camera behind the vehicle there is nothing but the title's own sound.
        let climbs = self.share.powf(COURSE) * (CLIMBS - BY_ITSELF * self.down);
        let close = if self.behind < 0.01 { 0.0 } else { loud(mix(CLOSE, self.behind) + climbs, part(self.behind / COMES_IN) * self.by * self.real) };
        let close = close * rest;
        let other = close.max(own);
        if close > 0.0 {
            self.told[3] += dt;
        }
        if self.there < 0.01 {
            self.crisp = if other > 0.0 { 1.0 } else { 0.0 };
            return [other, 0.0];
        }
        self.told = [self.told[0] + dt, self.told[1].max(self.share), self.told[2] + dt * self.real, self.told[3]];
        let level = mix(LEVELS, self.share.powf(COURSE)) - self.beside;
        if self.opened < 0.15 && self.real < 0.5 && self.stands >= 0.01 {
            (self.opened, self.pushed) = (9.0, 0.0);
            self.fires.grains.hit(0.0, ROCKS.0, Shape::Round, 10f32.powf(ROCKS.1 / 20.0) * faintest(ROCKS.0) * PEAKS * self.strong, 0.0);
        }
        let revs = loud(level + OF_SOUND - BY_ITSELF * self.down, self.there * self.real) * rest;
        self.crisp = part((other / revs.max(1e-9) - ALIKE) / (1.0 - ALIKE));
        [revs.max(other), loud(level + OF_FIRES - self.down, self.stands * (1.0 - self.real)) * rest]
    }

    /// Expected level at the actuators.
    pub(super) fn soon(&self) -> f32 {
        self.top
    }

    /// Summary for the log since the last call; None: it was not felt.
    pub(super) fn told(&mut self) -> Option<String> {
        let ([time, share, real, idle], fired) = (std::mem::take(&mut self.told), std::mem::take(&mut self.fires.fired));
        let revs = (time > 0.1).then(|| format!("the engine felt for {time:.1} s on the spot, up to {:.0}% of its range; {:.0}% of the time its own sound, {fired} combustions", 100.0 * share, 100.0 * real / time));
        let idles = (idle > 0.1).then(|| format!("its sound with the camera behind the vehicle for {idle:.1} s"));
        let all: Vec<_> = revs.into_iter().chain(idles).chain(self.roar.told()).collect();
        (!all.is_empty()).then(|| all.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::super::felt::levels;
    use super::super::motor::tests::{Mixer, sounds};
    use super::super::road::tests as road;
    use crate::roar::Now;
    use super::super::{FRAME, RING};
    use super::*;
    use std::f32::consts::TAU;

    const IDLE: f32 = 1000.0;
    const RED: f32 = 6200.0;

    fn engine(rpm: f32) -> Runs {
        Runs { rpm, idle: IDLE, redline: RED, sort: Sort::Car as u32 }
    }

    /// Engine speed at this share of the range.
    fn at(share: f32) -> f32 {
        IDLE + (RED - IDLE) * share
    }

    /// `seconds` of output at the actuators. `does`: the engine, the speed of the vehicle (m/s) and the accelerator at a
    /// time (s), reported `fps` times per second at slightly irregular intervals. None: no report.
    fn runs(of: &mut Revving, fps: f32, seconds: f32, strong: f32, does: impl Fn(f32) -> Option<(Runs, f32, f32)>) -> Vec<f32> {
        runs_until(SLOW, of, fps, seconds, strong, does)
    }

    /// The same with this speed at which nothing is left (m/s).
    fn runs_until(until: f32, of: &mut Revving, fps: f32, seconds: f32, strong: f32, does: impl Fn(f32) -> Option<(Runs, f32, f32)>) -> Vec<f32> {
        let (mut all, mut next) = (vec![[0.0f32; 2]; (seconds * RATE) as usize], 0.0f32);
        for (i, block) in all.chunks_mut(480).enumerate() {
            let t = i as f32 * 0.01;
            if let Some((engine, goes, gas)) = does(t) {
                if t + 0.005 >= next {
                    of.tells(engine, goes);
                    next += (1.0 + 0.25 * (37.0 * t).sin()) / fps;
                }
                of.turn(gas, false, strong, until);
            }
            of.add(block);
        }
        assert!(all.iter().all(|x| x[0] == x[1] && x[0].is_finite()), "the same in both hands");
        all.iter().map(|x| x[0] * LOUDER).collect()
    }

    /// The engine of a vehicle that the player holds in place.
    fn held() -> Revving {
        let mut of = Revving::new(5);
        of.holds(true);
        of
    }

    /// An engine that has idled for a second.
    fn idles() -> Revving {
        let mut of = held();
        assert_eq!(top(&runs(&mut of, 30.0, 1.0, 1.0, |_| Some((engine(IDLE), 0.0, 0.0)))), 0.0, "silent at idle");
        of
    }

    fn top(of: &[f32]) -> f32 {
        of.iter().fold(0.0, |top, x| top.max(x.abs()))
    }

    /// Median of the maxima over 100 ms (dB above the perception threshold), as for the skids (road.rs).
    fn felt(of: &[f32]) -> f32 {
        let ms = levels(of, 3);
        let mut tenths: Vec<f32> = ms[..of.len() / 4800 * 100].chunks_exact(100).map(|c| c.iter().copied().fold(f32::MIN, f32::max)).collect();
        tenths.sort_by(f32::total_cmp);
        tenths[tenths.len() / 2]
    }

    /// A wave of the amplitude given by [`faintest`] is at the perception threshold at every frequency.
    #[test]
    fn the_resonance_and_the_hand_are_compensated() {
        for hz in [34.0f32, 38.0, 46.0, 57.0, 78.0, 98.0, 118.0, 138.0, 177.0, 236.0] {
            let wave: Vec<f32> = (0..48_000).map(|i| 10.0 * faintest(hz) * (TAU * hz * i as f32 / RATE).sin()).collect();
            let is = levels(&wave, 100)[500];
            assert!((is - 20.0).abs() < 0.7, "{hz} Hz: {is}");
        }
    }

    #[test]
    fn the_strength_follows_the_revs_and_the_accelerator() {
        let steady = |share: f32, gas: f32| runs(&mut idles(), 30.0, 4.0, 1.0, |_| Some((engine(at(share)), 0.0, gas)))[48_000..].to_vec();
        let all = [(0.08, [18.5, 22.5]), (0.25, [21.5, 25.0]), (0.5, [23.5, 26.8]), (0.75, [25.0, 28.0]), (1.0, [26.3, 28.8])].map(|(share, [from, to])| {
            let [full, light] = [1.0, 0.1].map(|gas| steady(share, gas));
            let (is, less) = (felt(&full), felt(&light));
            println!("{:.0}% of the range: {is:.1} dB with full throttle, {less:.1} with a tenth, {:.2} at the actuators", 100.0 * share, top(&full));
            (from..to).contains(&is) && (1.5..5.5).contains(&(is - less)) && top(&full) < 0.45
        });
        assert_eq!(all, [true; 5]);
        // The revs climb and fall with 0.4 of the range per second: the same revs feel stronger on the way up.
        let sweep = |up: bool| {
            let all = runs(&mut idles(), 30.0, 4.0, 1.0, |t| Some((engine(at(if up { 0.4 * t } else { 1.0 - 0.4 * t }.clamp(0.1, 1.0))), 0.0, if up { 1.0 } else { 0.0 })));
            felt(&all[(0.95 * RATE) as usize..(1.55 * RATE) as usize])
        };
        let [climbs, falls] = [sweep(true), sweep(false)];
        println!("at half of the range: {climbs:.1} dB as they climb, {falls:.1} dB as they fall");
        assert!((3.0..6.0).contains(&(climbs - falls)), "{climbs} {falls}");
    }

    /// It fades from a third of the configured speed on, and nothing is left at that speed.
    #[test]
    fn the_speed_at_which_it_is_gone_is_configurable() {
        for until in [2.0, 4.0, 10.0, 50.0].map(|kmh| kmh / 3.6) {
            let [stands, third, half, gone] = [0.0, 0.32, 2.0 / 3.0, 1.01].map(|part| {
                let mut of = idles();
                let all = runs_until(until, &mut of, 30.0, 3.0, 1.0, |_| Some((engine(at(0.8)), part * until, 1.0)));
                assert!((of.stays() - ((1.0 - part) * 1.5).clamp(0.0, 1.0)).abs() < 0.01, "{}", of.stays());
                if part > 1.0 { top(&all[24_000..]) } else { felt(&all[48_000..]) }
            });
            assert!((stands - third).abs() < 0.5 && (4.5..7.5).contains(&(stands - half)) && gone == 0.0, "{until}: {stands} {third} {half} {gone}");
        }
    }

    /// A vehicle that is not held sets off: nothing is felt, even if it does not move yet.
    #[test]
    fn it_is_only_felt_while_the_vehicle_is_held() {
        let revs = |t: f32| Some((engine(at((2.0 * t).min(1.0))), 0.0, 1.0));
        let mut of = idles();
        assert!(top(&runs(&mut of, 30.0, 1.0, 1.0, revs)[24_000..]) > 0.05);
        of.holds(false);
        let all = runs(&mut of, 30.0, 1.0, 1.0, |_| Some((engine(RED), 0.0, 1.0)));
        assert!(top(&all[14_400..]) < 1e-3 && of.stays() == 0.0, "{}", top(&all[14_400..]));
        let mut of = idles();
        of.holds(false);
        assert!(top(&runs(&mut of, 30.0, 1.0, 1.0, revs)) < 1e-3);
    }

    #[test]
    fn it_is_silent_at_idle_while_driving_and_without_an_engine() {
        let of = |does: &dyn Fn(f32) -> Option<(Runs, f32, f32)>| runs(&mut idles(), 30.0, 3.0, 1.0, does);
        let revs = |t: f32| engine(at((0.5 * t).min(1.0)));
        assert!(top(&of(&|t| Some((revs(t), 0.0, 1.0)))) > 0.05);
        assert_eq!(top(&of(&|_| Some((engine(1.05 * IDLE), 0.0, 0.0)))), 0.0, "just above idle");
        assert_eq!(top(&of(&|t| Some((revs(t), 3.1, 1.0)))), 0.0, "it drives");
        assert_eq!(top(&of(&|t| Some((Runs { redline: 0.0, idle: 0.0, ..revs(t) }, 0.0, 1.0)))), 0.0, "the engine is off");
        // Between 1 and 3 m/s it fades out.
        let [slow, faster] = [1.0, 2.0].map(|goes| felt(&of(&|_| Some((engine(at(0.8)), goes, 1.0)))[48_000..]));
        assert!((4.5..7.5).contains(&(slow - faster)), "{slow} {faster}");
        // The accelerator is pressed before the engine has rested at its idle speed, as after a stop.
        let rolls = |t: f32| Some((engine(at(if t < 0.5 { 0.3 } else { 0.8 })), if t < 0.5 { 6.0 } else { 0.0 }, 1.0));
        assert!(top(&runs(&mut held(), 30.0, 1.5, 1.0, rolls)) > 0.05, "it is felt all the same");
        // An electric motor does not turn at a standstill, whatever idle speed is reported.
        let mut motor = held();
        assert_eq!(top(&runs(&mut motor, 30.0, 6.0, 1.0, |t| Some((engine(if t < 2.0 { 0.0 } else { (3000.0 * (t - 2.0)).min(RED) }), 0.0, f32::from(u8::from(t > 2.0)))))), 0.0);
        // An engine that rests at 1490 rpm although 850 are reported: silent until it revs up.
        let mut odd = held();
        let truck = |rpm: f32| Runs { rpm, idle: 850.0, redline: 2483.0, sort: Sort::Truck as u32 };
        assert_eq!(top(&runs(&mut odd, 30.0, 20.0, 1.0, |_| Some((truck(1490.0), 0.0, 0.0)))), 0.0);
        assert!(top(&runs(&mut odd, 30.0, 2.0, 1.0, |_| Some((truck(2300.0), 0.0, 1.0)))) > 0.05);
        // Slightly different values do not make another engine, but those of another vehicle do: its idle speed is not known
        // while the accelerator is not pressed.
        let noisy = |t: f32| Runs { redline: RED * (1.0 + 0.01 * (50.0 * t).sin()), ..engine(at(0.8)) };
        assert!(top(&of(&|t| Some((noisy(t), 0.0, 1.0)))[96_000..]) > 0.05);
        assert_eq!(top(&of(&|t| Some((Runs { redline: if t < 1.0 { RED } else { 9000.0 }, ..engine(at(0.8)) }, 0.0, if t < 1.0 { 1.0 } else { 0.1 })))[72_000..]), 0.0);
        // The game's menu is open: no more reports. And nothing remains after the player has got out.
        let mut of = idles();
        let all = runs(&mut of, 30.0, 3.0, 1.0, |t| (t < 1.0).then(|| (engine(at(0.8)), 0.0, 1.0)));
        assert!(top(&all[..48_000]) > 0.05 && top(&all[72_000..]) == 0.0 && !of.there());
        of.rests();
        assert_eq!(top(&runs(&mut of, 30.0, 0.2, 1.0, |_| Some((engine(at(0.8)), 0.0, 0.1)))), 0.0, "its idle speed is not known yet");
    }

    /// Between the reports the engine speed is interpolated: the combustions follow each other evenly at any frame rate.
    #[test]
    fn the_combustions_are_even_at_any_frame_rate() {
        // From idle to the redline within 0.8 s, and back.
        let course = |t: f32| (engine(at(if t < 1.0 { t / 0.8 } else { 1.0 - (t - 1.0) / 1.2 }.clamp(0.0, 1.0))), 0.0, if t < 1.0 { 1.0 } else { 0.0 });
        let [few, many] = [25.0, 100.0].map(|fps| {
            let mut of = idles();
            let mut counts = Vec::new();
            for tenth in 0..24 {
                let was = of.fires.fired;
                runs(&mut of, fps, 0.1, 1.0, |t| Some(course(0.1 * tenth as f32 + t)));
                counts.push(of.fires.fired - was);
            }
            counts
        });
        println!("combustions in each tenth of a second at 25 frames per second {few:?}, at 100 {many:?}");
        assert!(few.iter().zip(&many).all(|(a, b)| a.abs_diff(*b) <= 2) && few.iter().sum::<u32>().abs_diff(many.iter().sum()) <= 6);
        assert!(few[1..8].windows(2).all(|w| w[1] >= w[0]) && few[8] >= 8 && few[2] <= 6);
    }

    /// The cylinders of an engine always have the same pattern. Those of different engines differ.
    #[test]
    fn each_engine_has_its_own_pattern() {
        let of = |idle: f32, redline: f32, sort: Sort| {
            let mut fires = Fires::new(3);
            fires.of(&Runs { rpm: idle, idle, redline, sort: sort as u32 });
            (fires.many, fires.each)
        };
        assert_eq!(of(1000.0, 6200.0, Sort::Car), of(1000.0, 6204.0, Sort::Car));
        let all = [(850.0, 5800.0, Sort::Car), (1000.0, 6200.0, Sort::Car), (900.0, 7000.0, Sort::Car), (1200.0, 9500.0, Sort::Motorcycle), (700.0, 2500.0, Sort::Truck)].map(|(idle, redline, sort)| of(idle, redline, sort));
        for (i, (many, each)) in all.iter().enumerate() {
            println!("{many} cylinders: {:.2?}", &each[..*many]);
            let [low, high] = each[..*many].iter().fold([1.0f32, 0.0], |[a, b], x| [a.min(x[0]), b.max(x[0])]);
            assert!(low < 0.5 && high == 1.0 && all[..i].iter().all(|other| other.1 != *each));
        }
    }

    /// A sudden opening of the throttle is one push; a slow one, and one while the engine is already at high revs, is
    /// none.
    #[test]
    fn the_car_rocks_as_the_throttle_is_opened() {
        let pushes = |rpm: &dyn Fn(f32) -> f32| {
            let mut of = idles();
            let mut n = 0;
            for hundredth in 0..200 {
                runs(&mut of, 100.0, 0.01, 1.0, |t| Some((engine(at(rpm(0.01 * hundredth as f32 + t).clamp(0.0, 1.0))), 0.0, 1.0)));
                n += u32::from(of.pushed < 0.0099);
            }
            n
        };
        assert_eq!([pushes(&|t| 2.5 * t), pushes(&|t| 0.3 * t), pushes(&|t| if t < 1.0 { 0.5 * t } else { 0.5 + 3.0 * (t - 1.0) })], [1, 0, 0]);
        // The throttle is opened every 0.55 s: each second push is omitted. Every 0.7 s: none.
        let blips = |every: f32| move |t: f32| { let t = t % every; if t < 0.32 { 2.5 * t } else { 0.8 * (1.0 - (t - 0.32) / (every - 0.36)) } };
        assert_eq!([pushes(&blips(0.55)), pushes(&blips(0.7))], [2, 3]);
    }

    /// At the rev limiter the revs fall by 3% eight times a second.
    #[test]
    fn the_rev_limiter_stutters() {
        let cuts = |t: f32| if (8.0 * t).fract() < 0.6 { 1.0 } else { 1.0 - 0.03 * (((8.0 * t).fract() - 0.6) / 0.2).min(1.0) };
        let all = runs(&mut idles(), 40.0, 4.0, 1.0, |t| Some((engine(at(cuts(t))), 0.0, 1.0)));
        let level = &levels(&all, 20)[1000..3900];
        let [low, high] = [level.iter().copied().fold(f32::MAX, f32::min), level.iter().copied().fold(f32::MIN, f32::max)];
        let steady = levels(&runs(&mut idles(), 40.0, 4.0, 1.0, |_| Some((engine(RED), 0.0, 1.0))), 20)[1000..3900].iter().copied().fold([f32::MAX, f32::MIN], |[a, b], x| [a.min(x), b.max(x)]);
        println!("at the limiter the level varies between {low:.1} and {high:.1} dB, at constant revs between {:.1} and {:.1}", steady[0], steady[1]);
        assert!(high - low > steady[1] - steady[0] + 1.0);
    }

    #[test]
    fn a_motorcycle_is_higher_a_truck_lower_and_the_option_sets_the_strength() {
        let of = |sort: Sort, strong: f32| runs(&mut idles_as(sort), 30.0, 3.0, strong, |_| Some((Runs { sort: sort as u32, ..engine(RED) }, 0.0, 1.0)))[48_000..].to_vec();
        let rate = |sort: Sort| {
            let mut of = idles_as(sort);
            runs(&mut of, 30.0, 2.0, 1.0, |_| Some((Runs { sort: sort as u32, ..engine(RED) }, 0.0, 1.0)));
            0.5 * of.fires.fired as f32
        };
        let [car, bike, truck] = [Sort::Car, Sort::Motorcycle, Sort::Truck].map(|sort| (rate(sort), felt(&of(sort, 1.0))));
        println!("at the redline: car {car:.1?}, motorcycle {bike:.1?}, truck {truck:.1?} (combustions per second, dB)");
        assert!(bike.0 > car.0 + 12.0 && truck.0 < car.0 - 8.0 && [car, bike, truck].iter().all(|x| (26.0..29.5).contains(&x.1)));
        let half = felt(&of(Sort::Car, 0.5));
        assert!((5.0..7.0).contains(&(car.1 - half)) && top(&of(Sort::Car, 0.0)) == 0.0, "{car:?} {half}");
    }

    fn idles_as(sort: Sort) -> Revving {
        let mut of = held();
        runs(&mut of, 30.0, 1.0, 1.0, |_| Some((Runs { sort: sort as u32, ..engine(IDLE) }, 0.0, 0.0)));
        of
    }

    /// A burnout: the engine at its redline. The tyres add nothing to it.
    #[test]
    fn a_burnout_is_the_engine_and_no_louder_with_the_tyres() {
        let (all, alone) = road::burnout(&mut idles(), engine(RED));
        let ([sum, most], engine) = (road::strong(&all), felt(&alone));
        println!("a burnout: {sum:.1} dB, 90% {most:.1}; the engine alone {engine:.1}");
        assert!(sum < 29.5 && most < 30.0 && (26.5..29.5).contains(&engine), "{sum} {most} {engine}");
    }

    /// The title's sound of an engine with these cylinders from the mixer to the actuators. `does`: share of the range,
    /// position of the accelerator and level of the sound by the time (s).
    fn heard(cylinders: &[f32], seconds: f32, does: impl Fn(f32) -> (f32, f32, f32)) -> (Vec<f32>, Revving) {
        heard_at(cylinders, seconds, |_| 1.0, does)
    }

    /// The same with the configured strength by the time.
    fn heard_at(cylinders: &[f32], seconds: f32, strong: impl Fn(f32) -> f32, does: impl Fn(f32) -> (f32, f32, f32)) -> (Vec<f32>, Revving) {
        let (all, of) = heard_in_each_hand(cylinders, seconds, strong, |_| (0.0, None), does);
        assert!(all.iter().all(|x| x[0] == x[1]), "the same in both hands");
        (all.into_iter().map(|x| x[0]).collect(), of)
    }

    /// The same in the left and in the right hand. `drives`: speed of the vehicle (m/s), and the roar as crate::roar gives it (None: not
    /// wanted), by the time.
    fn heard_in_each_hand(cylinders: &[f32], seconds: f32, strong: impl Fn(f32) -> f32, drives: impl Fn(f32) -> (f32, Option<Now>), does: impl Fn(f32) -> (f32, f32, f32)) -> (Vec<[f32; 2]>, Revving) {
        let before = 0.6;
        let state = |t: f32| if t < before { (0.0, 0.0, 0.05) } else { does(t - before) };
        let parts = sounds(cylinders, before + seconds, 0.6, |t| at(state(t).0), |t| state(t).2);
        let mut mixer = Mixer::new(&[1, 1, 1]);
        mixer.has(&[0, 1]);
        let (mut of, mut all, from) = (held(), Vec::new(), RING.got());
        let mut fed = from;
        for frame in 0..parts[0].len() / FRAME {
            (0..2).for_each(|n| mixer.plays(n, 0, &parts[n][frame * FRAME..][..FRAME]));
            mixer.done();
            while fed + 480 <= RING.got() {
                let block = ((fed - from) / 480) as usize;
                let (share, gas, _) = state(0.01 * block as f32);
                let (goes, roar) = drives(0.01 * block as f32 - before);
                of.roars(roar.unwrap_or(Now::Rests), roar.map(|_| 1.0));
                of.behind(if block as f32 * 0.01 < before { 0.0 } else { CAMERA.get() }, 1.0);
                if block % 3 == 0 {
                    of.tells(engine(at(share)), goes);
                }
                of.turn(gas, false, strong(0.01 * block as f32 - before), SLOW);
                of.hears(fed);
                let mut out = [[0.0f32; 2]; 480];
                of.add(&mut out);
                all.extend(out.iter().map(|x| x.map(|x| x * LOUDER)));
                fed += 480;
            }
        }
        let rest = (before * RATE) as usize;
        assert!(all[..rest].iter().flatten().all(|x| *x == 0.0), "silent at idle");
        (all.split_off(rest), of)
    }

    thread_local! {
        /// How close behind the vehicle the camera is, see [`Revving::behind`].
        static CAMERA: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
    }

    /// With the camera behind the stationary vehicle, the title's sound is felt at idle: the closer, the stronger. It is not weaker as the
    /// engine revs up. Without that sound there is nothing at idle.
    #[test]
    fn the_engine_is_felt_at_idle_with_the_camera_close_behind_it() {
        for cylinders in [&[1.0, 0.7, 0.9, 0.6, 1.0, 0.75, 0.55, 0.9][..], &[1.0, 0.93, 0.97, 0.9], &[1.0, 0.6]] {
            let of = |close: f32, share: f32| {
                CAMERA.set(close);
                let (all, mut of) = heard(cylinders, 2.0, |_| (share, share.ceil(), 0.2));
                CAMERA.set(0.0);
                assert!(top(&all) <= 1.0 && (close > 0.0) == of.told().is_some_and(|told| told.contains("with the camera behind the vehicle for 1.") || told.contains("with the camera behind the vehicle for 2.")));
                if top(&all) == 0.0 { 0.0 } else { felt(&all[24_000..]) }
            };
            let idle = [0.0, 0.25, 0.6, 1.0].map(|close| of(close, 0.0));
            let revs = [0.3, 0.6, 1.0].map(|share| of(1.0, share));
            println!("{} cylinders at idle: {idle:.1?} dB; with rising revs: {revs:.1?}", cylinders.len());
            assert!(idle[0] == 0.0 && (22.0..27.5).contains(&idle[1]) && idle[2] > idle[1] + 1.5 && idle[3] > idle[2] + 1.5 && (27.5..33.5).contains(&idle[3]));
            assert!(revs[0] > idle[3] - 1.0 && revs[1] > idle[3] && revs[2] > idle[3] + 1.0 && revs[2] < 39.0);
        }
        let mut of = idles();
        of.behind(1.0, 1.0);
        assert_eq!(top(&runs(&mut of, 30.0, 1.0, 1.0, |_| Some((engine(IDLE), 0.0, 0.0)))), 0.0);
    }

    /// The title's own sound is as strong as the combustions at the same revs, for each engine and for a sound of any
    /// level.
    #[test]
    fn the_sound_of_the_engine_is_as_strong_as_the_combustions() {
        let mut fits = true;
        for (name, cylinders) in [("V8", &[1.0, 0.7, 0.9, 0.6, 1.0, 0.75, 0.55, 0.9][..]), ("four cylinders", &[1.0, 0.93, 0.97, 0.9]), ("two cylinders", &[1.0, 0.6])] {
            for (share, loud, [from, to]) in [(0.08, 0.1, [19.0, 25.5]), (0.25, 0.2, [21.0, 26.5]), (0.5, 0.6, [22.5, 28.0]), (1.0, 1.2, [25.0, 29.5])] {
                let (all, of) = heard(cylinders, 2.0, |_| (share, 1.0, loud));
                let is = felt(&all[24_000..]);
                println!("{name} at {:.0}% of the range: {is:.1} dB, {:.2} at the actuators", 100.0 * share, top(&all));
                fits &= (from..to).contains(&is) && top(&all) < 0.55 && of.fires.fired == 0 && of.real == 1.0;
            }
        }
        assert!(fits);
    }

    /// Neither the sound nor the combustions are a tone: within a twentieth of a second the level varies by several dB,
    /// at high revs too.
    #[test]
    fn it_is_rough_and_no_tone() {
        let rough = |of: &[f32]| {
            let level = &levels(of, 8)[500..1800];
            let spread: Vec<f32> = level.chunks_exact(50).map(|c| c.iter().copied().fold(f32::MIN, f32::max) - c.iter().copied().fold(f32::MAX, f32::min)).collect();
            spread.iter().sum::<f32>() / spread.len() as f32
        };
        for share in [0.1, 0.5, 1.0] {
            let of_fires = rough(&runs(&mut idles(), 30.0, 2.0, 1.0, |_| Some((engine(at(share)), 0.0, 1.0))));
            let of_sounds = [&[1.0, 0.7, 0.9, 0.6, 1.0, 0.75, 0.55, 0.9][..], &[1.0, 0.93, 0.97, 0.9], &[1.0, 0.6]].map(|cylinders| rough(&heard(cylinders, 2.0, |_| (share, 1.0, 0.5)).0));
            println!("at {:.0}% of the range the level varies by {of_fires:.1} dB with combustions, by {of_sounds:.1?} dB with the sound of 8, 4 and 2 cylinders", 100.0 * share);
            assert!(of_fires > 6.0 && of_sounds.iter().all(|x| *x > 2.4));
        }
    }

    /// While driving, the engine is felt in a roar only: the title's own sound at the level of the roar, the same in both hands. While the
    /// title has no such sound, the pulses of the other version take its place.
    #[test]
    fn a_roar_consists_of_the_engines_own_sound() {
        let does = |t: f32| (if t < 1.5 { 0.5 } else { 0.95 }, 1.0, 0.3);
        let drive = |loud: f32| {
            let roar = |t: f32| (if t < 0.0 { 0.0 } else { 40.0 }, Some(if t < 1.5 { Now::Rests } else { Now::Roars(42.0) }));
            heard_in_each_hand(&[1.0, 0.8, 0.9, 0.7], 3.0, |_| 1.0, roar, |t| (does(t).0, does(t).1, loud)).0
        };
        let part = |of: &[[f32; 2]], side: usize, from: f32, to: f32| of[(from * RATE) as usize..(to * RATE) as usize].iter().map(|x| x[side]).collect::<Vec<_>>();
        let [with, without] = [0.3, 0.0].map(drive);
        for all in [&with, &without] {
            assert!([0, 1].iter().all(|&side| top(&part(all, side, 0.5, 1.4)) < 1e-3), "no roar yet");
        }
        assert!(with.iter().all(|x| x[0] == x[1]) && without.iter().any(|x| x[0] != x[1]));
        let [own, pulses] = [&with, &without].map(|all| felt(&part(all, 1, 2.0, 3.0)));
        println!("its own sound: {own:.1} dB; pulses: {pulses:.1} dB");
        assert!((42.0..46.0).contains(&own) && (38.0..43.0).contains(&pulses));
    }

    /// While the wheels spin in snow, the roar is weaker.
    #[test]
    fn a_roar_gives_way_to_spinning_wheels() {
        let of = |skids: bool| {
            let (mut of, mut all) = (idles(), Vec::new());
            for block in 0..60 {
                of.roars(Now::Roars(42.0), Some(1.0));
                if block % 3 == 0 {
                    of.tells(engine(RED), 10.0);
                }
                of.turn(1.0, skids, 0.0, SLOW);
                let mut out = [[0.0f32; 2]; 480];
                of.add(&mut out);
                all.extend(out.iter().map(|x| x[0] * LOUDER));
            }
            felt(&all[14_400..])
        };
        let [alone, skids] = [false, true].map(of);
        println!("alone {alone:.1} dB, with spinning wheels {skids:.1}");
        assert!((6.0..10.0).contains(&(alone - skids)));
    }

    /// Without a sound of the title the combustions are felt, and a sound that begins later replaces them.
    #[test]
    fn combustions_take_the_place_of_a_missing_sound() {
        let (all, of) = heard(&[1.0, 0.8], 1.0, |_| (0.6, 1.0, 0.0));
        assert!(of.fires.fired > 40 && of.real == 0.0 && (22.0..29.0).contains(&felt(&all[12_000..])));
        let (all, of) = heard(&[1.0, 0.8, 0.9, 0.7], 2.0, |t| (0.6, 1.0, if t < 1.0 { 0.0 } else { 0.5 }));
        let [before, after] = [felt(&all[12_000..44_000]), felt(&all[60_000..])];
        println!("combustions {before:.1} dB, then the title's sound {after:.1} dB");
        assert!(of.real == 1.0 && (before - after).abs() < 3.0);
    }

    /// While other effects take its place, the engine is silent, but its sound is still analysed: it returns at
    /// once, without combustions in between.
    #[test]
    fn the_sound_returns_at_once_after_a_pause() {
        let pause = 0.5..1.2;
        let (all, of) = heard_at(&[1.0, 0.8, 0.9, 0.7], 2.0, |t| if pause.contains(&t) { 0.0 } else { 1.0 }, |_| (0.95, 1.0, 0.5));
        let (meanwhile, after) = (top(&all[33_600..57_120]), felt(&all[62_400..]));
        println!("meanwhile {meanwhile:.4}, then {after:.1} dB");
        assert!(meanwhile < 0.01 && of.fires.fired == 0 && (24.0..30.0).contains(&after));
        // After a longer time, or with the option switched off, nothing is analysed any more.
        let (_, of) = heard_at(&[1.0, 0.8], 6.0, |t| if t > 0.5 { 0.0 } else { 1.0 }, |_| (0.95, 1.0, 0.5));
        assert!(!of.listens);
    }
}
