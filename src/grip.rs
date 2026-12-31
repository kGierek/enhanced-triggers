//! Grip limit of the tyres on the pedals: the position of L2 at which the wheels of this vehicle begin to lock on the
//! current ground, and that of R2 at which they begin to spin. There the pedal has a wall, one zone wide, on which the
//! finger can rest: at this point the tyres transmit as much force as they can. When the pedal is pushed through the
//! wall, its resistance drops at the moment the tyres lose their grip.
//!
//! The position is calculated from the title's data. For each wheel the title provides the slip, the force that the
//! tyre transmits as a result, the load, the friction of the ground, and the torque of the pedals
//! ([`crate::ground::Works`]):
//!
//! - Any moment in which a tyre slips but still holds shows the maximum force that it can transmit: at the share s of
//!   its optimum slip, the force is s (2 - s) of that maximum.
//! - The load moves to the front wheels when braking and to the rear wheels when accelerating, in proportion to the
//!   force. This is measured while it happens.
//! - The wall is where the pedal demands as much from a wheel as it can transmit with the load that it will have at
//!   that moment, on the ground on which the wheels are now. On another ground the wall moves as soon as the wheels are
//!   on it.
//!
//! The values learnt for a vehicle are kept until the game is closed. There is no wall until all of them are known, and
//! none if the limit is not reached even with the pedal fully pressed. The wall never appears, disappears or moves
//! under the finger.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::ground::{Wheel, Works};

/// Whether this is a diagnostic build, which logs the result of each press of a pedal.
const TEST: bool = option_env!("ET_TEST").is_some();

/// Maximum number of wheels that are evaluated, in the title's order. A lorry has ten.
pub(crate) const WHEELS: usize = 10;
/// Indices of the pedals: the brake is on L2, the throttle on R2.
pub(crate) const BRAKE: usize = 0;
pub(crate) const GAS: usize = 1;

// ---- Input reports, on the thread that reads them --------------------------

/// Whether the positions are needed.
static WATCHED: AtomicBool = AtomicBool::new(false);
/// Minimum and maximum position of L2 and R2 since the last query.
static SPANS: [[AtomicU8; 2]; 2] = [const { [AtomicU8::new(u8::MAX), AtomicU8::new(0)] }; 2];

/// Registers the positions of L2 and R2 from an input report.
pub(crate) fn pulled(pulls: [u8; 2]) {
    if WATCHED.load(Relaxed) {
        for (span, pull) in SPANS.iter().zip(pulls) {
            span[0].fetch_min(pull, Relaxed);
            span[1].fetch_max(pull, Relaxed);
        }
    }
}

/// The ranges since the last query, or the current positions `now` if there was no report.
fn looked(now: [u8; 2]) -> [[u8; 2]; 2] {
    std::array::from_fn(|i| {
        let span = [SPANS[i][0].swap(u8::MAX, Relaxed), SPANS[i][1].swap(0, Relaxed)];
        if span[0] > span[1] { [now[i]; 2] } else { span }
    })
}

// ---- Learnt values ---------------------------------------------------------

/// A zone of the controller is a ninth of the pull (shot.rs).
const NINTH: f32 = 255.0 / 9.0;
/// Positions (of 255) below which a pedal counts as released, and from which on it counts as fully pressed.
const LET_GO: u8 = 25;
const DOWN: u8 = 245;

/// Running mean: the more values it contains, the less a new one changes it, down to a share of 1 / `most`.
#[derive(Clone, Copy, Default, Debug)]
struct Mean {
    is: f32,
    seen: f32,
}

impl Mean {
    fn add(&mut self, now: f32, weight: f32, most: f32) {
        self.seen = (self.seen + weight).min(most).max(weight);
        self.is += (now - self.is) * weight / self.seen;
    }
}

/// Share of its maximum torque that a pedal applies at each ninth of its pull. It depends on the launcher and on the
/// title, and is therefore learnt from the result. The initial curve is a straight line with a small dead zone at both
/// ends.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Curve([f32; 10]);

impl Curve {
    const LINE: Self = Self([0.0, 0.084, 0.201, 0.318, 0.435, 0.552, 0.669, 0.786, 0.904, 1.0]);

    fn at(&self, pull: f32) -> f32 {
        let place = (pull / NINTH).clamp(0.0, 9.0);
        let i = (place as usize).min(8);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (place - i as f32)
    }

    /// Position at which the pedal applies this share.
    fn pull_of(&self, share: f32) -> f32 {
        let i = (0..8).find(|&i| self.0[i + 1] >= share).unwrap_or(8);
        let [from, to] = [self.0[i], self.0[i + 1]];
        NINTH * (i as f32 + if to > from { ((share - from) / (to - from)).clamp(0.0, 1.0) } else { 1.0 })
    }

    /// Adjusts the curve to a share that was observed at this position. The ends are fixed, and the curve never falls.
    fn learns(&mut self, pull: f32, share: f32) {
        let place = (pull / NINTH).clamp(0.0, 8.999);
        let (i, part) = (place as usize, place.fract());
        let more = 0.3 * (share.clamp(0.0, 1.0) - self.at(pull));
        for (at, by) in [(i, 1.0 - part), (i + 1, part)] {
            if (1..9).contains(&at) {
                self.0[at] += more * by;
            }
        }
        (1..=8).for_each(|n| self.0[n] = self.0[n].max(self.0[n - 1]));
        (1..=8).rev().for_each(|n| self.0[n] = self.0[n].min(self.0[n + 1]));
    }
}

/// Detects a pedal that is held still. After the number of frames and the time (ms) in [`STILL`], the title's values
/// result from the position that the controller reports.
#[derive(Clone, Copy)]
struct Still {
    span: [u8; 2],
    since: u64,
    frames: u8,
}

const STILL: (u8, u64) = (3, 60);
/// Movement (of 255) up to which a pedal counts as held still.
const TREMBLES: u8 = 8;

impl Still {
    const NEW: Self = Self { span: [0; 2], since: 0, frames: 0 };

    /// Returns the position of the pedal if it is held still.
    fn step(&mut self, ms: u64, [least, most]: [u8; 2]) -> Option<f32> {
        let all = [self.span[0].min(least), self.span[1].max(most)];
        if all[1] - all[0] > TREMBLES {
            *self = Self { span: [least, most], since: ms, frames: 0 };
            return None;
        }
        (self.span, self.frames) = (all, self.frames.saturating_add(1));
        (self.frames >= STILL.0 && ms.saturating_sub(self.since) >= STILL.1).then(|| (f32::from(all[0]) + f32::from(all[1])) / 2.0)
    }
}

/// Maximum torque of a pedal on a wheel (Nm). It is measured with the pedal fully pressed (`sure`), or estimated from
/// one that is held still at another position; 0 as long as neither has occurred.
#[derive(Clone, Copy, Default, Debug)]
struct All {
    torque: f32,
    sure: bool,
    /// Number of consecutive measurements with a clearly different value.
    other: u8,
}

impl All {
    /// Registers `torque` at the position `pull`, at which the pedal applies `share` of its maximum.
    fn told(&mut self, pull: f32, share: f32, torque: f32) {
        if pull >= f32::from(DOWN) {
            let near = self.sure && (torque / self.torque - 1.0).abs() < 0.15;
            self.other = if near || !self.sure { 0 } else { self.other + 1 };
            // A lasting change, such as better brakes or failed ones, is adopted at the third measurement; a single
            // wrong reading is not.
            if near {
                self.torque += 0.3 * (torque - self.torque);
            } else if self.other == 0 || self.other >= 3 {
                *self = Self { torque, sure: true, other: 0 };
            }
        } else if !self.sure && share >= 0.2 {
            let all = torque / share;
            self.torque = if self.torque > 0.0 { self.torque + 0.2 * (all - self.torque) } else { all };
        }
    }
}

/// Load on each wheel (N) at this total force of all wheels (N; positive: braking, negative: accelerating).
#[derive(Clone, Copy, Default, Debug)]
struct Weights {
    back: Mean,
    on: [Mean; WHEELS],
}

/// Driving states: rolling, braking, accelerating. Limits of the total force as a share of the weight: rolling is below
/// the first one (absolute), braking above the second one, accelerating below the third one.
const ROLLS: usize = 0;
const BRAKES: usize = 1;
const DRIVES: usize = 2;
const PARTS: [f32; 3] = [0.12, 0.25, -0.16];
/// Number of frames after which a value counts as known, and number of frames over which it is averaged.
const FRAMES: [f32; 2] = [5.0, 40.0];

/// The torque of the engine depends on its speed, which is divided into three ranges at these shares of the maximum.
const REVS: [f32; 2] = [0.55, 0.8];
/// Entries of the engine table: reverse, no or unknown gear, and the gears 1 to 8.
const GEARS: usize = 10;

/// Learnt values of one vehicle.
struct Known {
    model: u64,
    /// Friction coefficient of each tyre (maximum force per load, on ground with a friction of 1), relative to the
    /// value in the title's table for this type of tyre.
    sticks: [Mean; WHEELS],
    weights: [Weights; 3],
    /// Maximum torque of the brakes on each wheel; and that of the engine, by gear and range of the engine speed.
    brakes: [All; WHEELS],
    engine: [[[All; WHEELS]; 3]; GEARS],
}

impl Known {
    fn new(model: u64) -> Self {
        Self { model, sticks: Default::default(), weights: Default::default(), brakes: Default::default(), engine: Default::default() }
    }

    /// Maximum torque of this pedal on this wheel (Nm). For the engine: the higher value of the current range of its
    /// speed and the next one, in the current gear.
    fn all(&self, pedal: usize, i: usize, engine: Engine) -> f32 {
        if pedal == BRAKE {
            return self.brakes[i].torque;
        }
        let of = |part: usize| self.engine[engine.gear()][part][i].torque;
        let part = engine.part();
        let most = of(part).max(of((part + 1).min(2)));
        if most > 0.0 { most } else { of(0) }
    }

    /// Friction coefficient of a wheel's tyre. A wheel that locks at once, such as a front wheel under hard braking, is
    /// hardly ever observed while it still holds: its value is then derived from the title's table and from what was
    /// observed at the other wheels.
    fn sticks(&self, i: usize, works: &Works) -> Option<f32> {
        const SEEN: f32 = 0.4;
        if self.sticks[i].seen >= SEEN {
            return Some(self.sticks[i].is * by_table(works));
        }
        let [sum, seen] = self.sticks.iter().filter(|s| s.seen >= SEEN).fold([0.0; 2], |[sum, seen], s| [sum + s.is * s.seen, seen + s.seen]);
        (works.table > 0.0 && seen > 0.0).then(|| sum / seen * works.table)
    }

    /// Load on a wheel without any force from the wheels (N), and its increase per newton of total braking force. None:
    /// not observed yet.
    fn weight(&self, pedal: usize, i: usize) -> Option<[f32; 2]> {
        let seen = |w: &Weights| w.back.seen >= FRAMES[0] && w.on[i].seen >= FRAMES[0];
        let rolls = &self.weights[ROLLS];
        let share = |w: &Weights| (w.back.is / rolls.on.iter().map(|w| w.is).sum::<f32>()).abs();
        let own = if pedal == BRAKE { [BRAKES, DRIVES] } else { [DRIVES, BRAKES] }.map(|at| &self.weights[at]);
        // Observations with the other pedal are valid too, provided that the force was high enough.
        let by = own.iter().enumerate().find(|(n, w)| seen(w) && (*n == 0 || share(w) > 0.2))?.1;
        let more = (by.on[i].is - rolls.on[i].is) / (by.back.is - rolls.back.is);
        seen(rolls).then(|| [rolls.on[i].is - more * rolls.back.is, more])
    }
}

/// Value of the title's table for a tyre; 1 if it is unknown.
fn by_table(works: &Works) -> f32 {
    if works.table > 0.0 { works.table } else { 1.0 }
}

/// State of the engine: its gear (-1 reverse, 0 unknown), and its speed as a share of the maximum.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Engine {
    gear: i32,
    revs: f32,
}

impl Engine {
    fn gear(self) -> usize {
        (self.gear + 1).clamp(0, GEARS as i32 - 1) as usize
    }

    fn part(self) -> usize {
        REVS.iter().filter(|&&r| self.revs >= r).count()
    }
}

/// One frame of the title.
#[derive(Clone, Copy, Debug)]
struct Frame {
    ms: u64,
    /// Minimum and maximum position of L2 and R2 during the frame.
    pulls: [[u8; 2]; 2],
    wheels: [Option<(Wheel, Works)>; WHEELS],
    engine: Engine,
    /// Whether the handbrake is on.
    hand: bool,
}

/// Time after a gear change (ms) for which the torque of the engine is not yet that of the new gear.
const SETTLES: u64 = 300;
/// Minimum speed for the wall on L2 (m/s): a stationary vehicle cannot slide.
const MOVES: f32 = 3.0;
/// How far the finger presses into a wall on which it rests (of 255). At this position the tyres still have to hold.
const RESTS: f32 = 10.0;
/// If the limit is beyond this position (of 255), the pedal does not reach it.
const NEVER: f32 = 251.0;

struct Grip {
    known: Known,
    others: Vec<Known>,
    curves: [Curve; 2],
    still: [Still; 2],
    /// Current zone of the wall on each pedal.
    shown: [Option<u8>; 2],
    /// Total braking force of all wheels, averaged over a short time (N); lateral slip of each wheel, as a share of the
    /// optimum; and braking force of the engine on each wheel while the throttle is released (N).
    back: f32,
    aside: [f32; WHEELS],
    drags: [f32; WHEELS],
    ms: u64,
    /// The gear, and since when it has been engaged.
    gear: (i32, u64),
    /// Diagnostic builds: the current press of each pedal; the number of frames, and in how many of them the title was
    /// just updating its wheels; the time of the last complete log entry, and the number of such entries.
    presses: [Press; 2],
    looks: [u32; 2],
    raw: (u64, u32),
}

/// Diagnostic builds: maximum position of a pedal; and for the moment at which the first wheel exceeded its optimum
/// slip: the position of the pedal, the zone of the wall, the calculated limit, and the index of the wheel.
#[derive(Clone, Copy, Default, Debug)]
struct Press {
    most: u8,
    gave: Option<([u8; 2], Option<u8>, Option<f32>, usize)>,
}

static GRIP: Mutex<Option<Grip>> = Mutex::new(None);

impl Grip {
    fn new() -> Self {
        Self {
            known: Known::new(0), others: Vec::new(), curves: [Curve::LINE; 2], still: [Still::NEW; 2], shown: [None; 2], back: 0.0, aside: [0.0; WHEELS], drags: [0.0; WHEELS],
            ms: 0, gear: (0, 0), presses: Default::default(), looks: [0; 2], raw: (0, 0),
        }
    }

    /// Selects the vehicle of the player by its model, with the values learnt for it.
    fn takes(&mut self, model: u64) {
        if model == self.known.model {
            return;
        }
        let next = self.others.iter().position(|k| k.model == model).map_or_else(|| Known::new(model), |at| self.others.remove(at));
        let was = std::mem::replace(&mut self.known, next);
        if was.model != 0 {
            self.others.push(was);
        }
        // There are several hundred models, of which only a few are driven.
        if self.others.len() > 24 {
            self.others.remove(0);
        }
        self.rests();
    }

    /// Resets everything that applies only to the current moment.
    fn rests(&mut self) {
        (self.shown, self.back, self.aside, self.drags, self.gear, self.presses) = ([None; 2], 0.0, [0.0; WHEELS], [0.0; WHEELS], (0, 0), Default::default());
    }

    /// Processes one frame. Returns the zone of the wall on each pedal.
    fn step(&mut self, f: &Frame) -> [Option<u8>; 2] {
        let since = f.ms.saturating_sub(self.ms).clamp(1, 250) as f32;
        let part = |of: f32| 1.0 - (-since / of).exp();
        self.ms = f.ms;
        if f.engine.gear != self.gear.0 {
            self.gear = (f.engine.gear, f.ms);
        }
        let still: [Option<f32>; 2] = std::array::from_fn(|pedal| self.still[pedal].step(f.ms, f.pulls[pedal]));
        let there = || f.wheels.iter().enumerate().filter_map(|(i, w)| w.as_ref().map(|w| (i, &w.0, &w.1)));
        let touch = || there().filter(|(_, wheel, works)| wheel.touching && works.load > 100.0);
        // The title is just updating its wheels, so that the values are incomplete.
        let torn = touch().any(|(.., w)| w.slip() > 0.02 && w.pushes == [0.0; 2]);
        if TEST {
            self.writes(torn, f);
        }
        if torn {
            return self.shown;
        }
        for (i, _, w) in touch() {
            self.aside[i] += part(200.0) * (w.slips[0].abs().min(1.0) - self.aside[i]);
            // Friction coefficient of the tyre, from any slip that is mainly longitudinal.
            let (slip, ahead) = (w.slip(), w.slips[1]);
            let near = slip * (2.0 - slip);
            if (0.1..1.0).contains(&slip) && w.slips[0].abs() < 0.35 * ahead.abs() && ahead * w.pushes[1] > 0.0 && w.grip > 0.01 {
                let sticks = w.pushes[1].abs() / (near * w.load * w.grip * by_table(w));
                if (0.1..10.0).contains(&sticks) {
                    self.known.sticks[i].add(sticks, near * near, 12.0);
                }
            }
            self.gives(i, w, still, f);
        }
        self.weighs(there().count(), touch().map(|(i, _, w)| (i, *w)), part(150.0));
        let many = touch().count();
        let pace = touch().map(|(_, wheel, _)| wheel.pace[1]).sum::<f32>() / many.max(1) as f32;
        for pedal in [BRAKE, GAS] {
            let on = f.engine.gear != -1 && many > 0 && (pedal == GAS || pace > MOVES);
            let edge = if on { self.edge(pedal, f) } else { None };
            if TEST {
                self.tells(pedal, edge, f);
            }
            self.shows(pedal, edge.and_then(|at| zone(at, self.shown[pedal])), f.pulls[pedal]);
        }
        self.shown
    }

    /// Learns the torque of the pedals on a wheel, and its share at each position.
    fn gives(&mut self, i: usize, works: &Works, still: [Option<f32>; 2], f: &Frame) {
        if f.pulls[GAS][1] < LET_GO {
            self.drags[i] += 0.1 * ((-works.driven / works.high).max(0.0) - self.drags[i]);
        }
        let settled = f.ms.saturating_sub(self.gear.1) >= SETTLES && f.engine.gear > 0;
        for (pedal, gives, right) in [(BRAKE, works.braked, !f.hand && !works.eased), (GAS, works.driven, settled)] {
            let Some(pull) = still[pedal].filter(|&pull| right && gives > 1.0 && pull > f32::from(LET_GO)) else { continue };
            let all = match pedal {
                BRAKE => &mut self.known.brakes[i],
                _ => &mut self.known.engine[f.engine.gear()][f.engine.part()][i],
            };
            if all.sure && pull < f32::from(DOWN) && gives <= 1.02 * all.torque {
                self.curves[pedal].learns(pull, gives / all.torque);
            } else {
                all.told(pull, self.curves[pedal].at(pull), gives);
            }
        }
    }

    /// Learns the load on the wheels, while all of them touch the ground and the vehicle drives straight ahead. The
    /// force has to be steady, as the springs respond with a delay.
    fn weighs(&mut self, all: usize, down: impl Iterator<Item = (usize, Works)> + Clone, part: f32) {
        let sum = |of: fn(&Works) -> f32| down.clone().map(|(_, w)| of(&w)).sum::<f32>();
        let (weight, back) = (sum(|w| w.load), -sum(|w| w.pushes[1]));
        self.back += part * (back - self.back);
        if down.clone().count() < all.max(2) || sum(|w| w.pushes[0].abs()) > 0.2 * weight || (back - self.back).abs() > 0.08 * weight {
            return;
        }
        let share = self.back / weight;
        let how = if share.abs() < PARTS[ROLLS] { ROLLS } else if share > PARTS[BRAKES] { BRAKES } else if share < PARTS[DRIVES] { DRIVES } else { return };
        let is = &mut self.known.weights[how];
        is.back.add(self.back, 1.0, FRAMES[1]);
        down.for_each(|(i, w)| is.on[i].add(w.load, 1.0, FRAMES[1]));
    }

    /// Position of the pedal at which the first of the wheels loses its grip on the current ground, or lifts off it.
    /// None: unknown. Infinite: the pedal does not reach the limit.
    fn edge(&self, pedal: usize, f: &Frame) -> Option<f32> {
        let wheels = || f.wheels.iter().enumerate().filter_map(|(i, w)| w.as_ref().filter(|w| w.0.touching).map(|w| (i, &w.1)));
        let (known, brakes) = (&self.known, pedal == BRAKE);
        // Force of the fully pressed pedal on each wheel (`asks`), and braking force of the engine (`drags`). Then the
        // sum of the first, its maximum, and the sum of the second (N).
        let asks = |i: usize, w: &Works| known.all(pedal, i, f.engine) / w.high;
        let drags = |i: usize| if brakes { self.drags[i] } else { 0.0 };
        let [all, most, dragged] = wheels().fold([0.0f32; 3], |[all, most, dragged], (i, w)| [all + asks(i, w), most.max(asks(i, w)), dragged + drags(i)]);
        if all <= 0.0 {
            return None;
        }
        let ways = if brakes { 1.0 } else { -1.0 };
        let mut least = f32::INFINITY;
        let mut at = |share: f32| if share > 0.0 && share < least { least = share };
        for (i, w) in wheels() {
            let [rests, more] = known.weight(pedal, i)?;
            // Without any load left, the wheel lifts off.
            if ways * more < 0.0 {
                at((rests + ways * more * dragged) / (-ways * more * all));
            }
            // Every wheel has a brake, and that of this one has not been observed yet.
            if brakes && asks(i, w) == 0.0 {
                return None;
            }
            // The pedal does not act on this wheel.
            if asks(i, w) < 0.05 * most {
                continue;
            }
            let sticks = known.sticks(i, w)?;
            // Grip that is used for cornering is not available.
            let holds = sticks * w.grip * (1.0 - self.aside[i].min(0.95).powi(2)).sqrt();
            let [has, wants] = [holds * (rests + ways * more * dragged) - drags(i), asks(i, w) - ways * holds * more * all];
            if has <= 0.0 {
                at(1e-3);
            } else if wants > 0.0 {
                at(has / wants);
            }
        }
        Some(if least > 1.0 { f32::INFINITY } else { self.curves[pedal].pull_of(least) })
    }

    /// Moves the wall to the zone `wants`. It appears, disappears and moves only while the pedal is released, or
    /// clearly before both the old and the new position, or clearly behind both. While the finger is on the wall or has
    /// just passed it, the wall remains unchanged.
    fn shows(&mut self, pedal: usize, wants: Option<u8>, [least, most]: [u8; 2]) {
        let shown = self.shown[pedal];
        if wants == shown {
            return;
        }
        let [least, most] = [least, most].map(|pull| f32::from(pull) / NINTH);
        let before = |zone: Option<u8>| zone.is_none_or(|zone| most + 0.4 < f32::from(zone));
        let behind = |zone: Option<u8>| zone.is_none_or(|zone| least > f32::from(zone) + 2.4);
        if most * NINTH < f32::from(LET_GO) || before(shown) && before(wants) || behind(shown) && behind(wants) {
            self.shown[pedal] = wants;
            static LINES: AtomicU32 = AtomicU32::new(0);
            if LINES.fetch_add(1, Relaxed) < 60 {
                let at = wants.map_or("no pull".into(), |zone| format!("{:.0} of 255", NINTH * f32::from(zone) + RESTS));
                tracing::info!("grip: the wheels {} at {at} of {}", ["lock", "spin"][pedal], ["L2", "R2"][pedal]);
            }
        }
    }

    /// Diagnostic builds: logs all values that were read, at most every 2 s, while a pedal is pressed.
    fn writes(&mut self, torn: bool, f: &Frame) {
        const APART: (u64, u32) = (2000, 60);
        self.looks = [self.looks[0] + 1, self.looks[1] + u32::from(torn)];
        if f.pulls.iter().all(|p| p[1] < 60) || f.ms.saturating_sub(self.raw.0) < APART.0 || self.raw.1 >= APART.1 {
            return;
        }
        self.raw = (f.ms, self.raw.1 + 1);
        let wheels: Vec<_> = f.wheels.iter().flatten().map(|(wheel, w)| {
            format!(
                "at {:.1} m, {:.1} m/s, touches {}: slips {:.2?}, pushes {:.0?} N, driven {:.0}, braked {:.0} Nm, eased {}, weight {:.0} N, ground {:.2}, {:.2} m high, table {:.2}",
                wheel.place[1], wheel.pace[1], wheel.touching, w.slips, w.pushes, w.driven, w.braked, w.eased, w.load, w.grip, w.high, w.table
            )
        }).collect();
        tracing::info!("TEST grip: {} of {} looks found the title at its wheels; pulls {:?}, {:.2?}, handbrake {}; {}", self.looks[1], self.looks[0], f.pulls, f.engine, f.hand, wheels.join(" | "));
    }

    /// Diagnostic builds: logs one line per press of a pedal, with the values from which the limit was calculated.
    fn tells(&mut self, pedal: usize, edge: Option<f32>, f: &Frame) {
        let press = &mut self.presses[pedal];
        if f.pulls[pedal][1] >= LET_GO {
            press.most = press.most.max(f.pulls[pedal][1]);
            let over = |w: &Works| if pedal == BRAKE { w.slips[1] < -1.0 } else { w.slips[1] > 1.0 };
            if press.gave.is_none() && let Some(i) = f.wheels.iter().position(|w| w.is_some_and(|w| w.0.touching && over(&w.1))) {
                press.gave = Some((f.pulls[pedal], self.shown[pedal], edge, i));
            }
            return;
        }
        let press = std::mem::take(press);
        static LINES: AtomicU32 = AtomicU32::new(0);
        if press.most < 60 || LINES.fetch_add(1, Relaxed) > 150 {
            return;
        }
        let known = &self.known;
        let wheels: Vec<_> = f.wheels.iter().enumerate().filter_map(|(i, w)| w.as_ref().map(|w| (i, &w.1))).map(|(i, w)| {
            let on = known.weights.map(|w| w.on[i].is);
            format!("sticks {:.2} of {:.2} ({:.1}) ground {:.2} weight {:.0}/{:.0}/{:.0} all {:.0} Nm", known.sticks[i].is, w.table, known.sticks[i].seen, w.grip, on[0], on[1], on[2], known.all(pedal, i, f.engine))
        }).collect();
        tracing::info!("TEST grip: {} {:016x}, up to {} of 255 in gear {}: the edge is at {edge:?} now; as the first wheel gave way (pull, wall, edge, wheel): {:?}; pushed back {:.0}/{:.0}/{:.0}; {}; pedal {:.2?}",
            ["brake", "gas"][pedal], known.model, press.most, f.engine.gear, press.gave, known.weights[0].back.is, known.weights[1].back.is, known.weights[2].back.is, wheels.join(" | "), self.curves[pedal].0);
    }
}

/// Zone of the wall for a limit at this position: the last one that begins before it, so that a finger resting on the
/// wall has not passed the limit yet. None: there is no limit, or it is before the first perceptible position. `now`:
/// the current zone, which is kept unless another one is clearly right.
fn zone(edge: f32, now: Option<u8>) -> Option<u8> {
    let of = |edge: f32| (NINTH + RESTS..=NEVER).contains(&edge).then(|| (((edge - RESTS) / NINTH) as u8).min(8));
    if [-4.0, 4.0].iter().any(|by| of(edge + by) == now) { now } else { of(edge) }
}

// ---- Input and output ------------------------------------------------------

/// Zones of the walls, each plus one (0: none), and the time of the last frame.
static WALLS: [AtomicU8; 2] = [const { AtomicU8::new(0) }; 2];
static AT: AtomicU64 = AtomicU64::new(0);

/// Zones of the walls on L2 and R2 at `ms`. None if the last frame is too old: the title's hook does not run in the
/// pause menu.
pub(crate) fn walls(ms: u64) -> [Option<u8>; 2] {
    let fresh = ms.saturating_sub(AT.load(Relaxed)) < 400;
    WALLS.each_ref().map(|w| w.load(Relaxed).checked_sub(1).filter(|_| fresh))
}

/// Called by pedals.rs every frame, on the title's thread: the wheels, the positions of L2 and R2, and the engine.
pub(crate) fn frame(wheels: &[Option<(Wheel, Works)>; WHEELS], ms: u64, pulls: [u8; 2], engine: Option<crate::telemetry::Engine>) {
    WATCHED.store(true, Relaxed);
    let engine = engine.map_or(Engine::default(), |e| Engine { gear: e.gear, revs: if e.redline > 0.0 { e.rpm / e.redline } else { 0.0 } });
    let f = Frame { ms, pulls: looked(pulls), wheels: *wheels, engine, hand: crate::pedals::hand() };
    let mut slot = GRIP.lock().unwrap_or_else(|e| e.into_inner());
    let grip = slot.get_or_insert_with(Grip::new);
    grip.takes(crate::pedals::model());
    let shown = grip.step(&f);
    WALLS.iter().zip(shown).for_each(|(to, zone)| to.store(zone.map_or(0, |z| z + 1), Relaxed));
    AT.store(ms, Relaxed);
}

/// The player is not in a vehicle, or the option is off. The learnt values are kept.
pub(crate) fn clear() {
    if WATCHED.swap(false, Relaxed) {
        WALLS.iter().for_each(|w| w.store(0, Relaxed));
        if let Some(grip) = &mut *GRIP.lock().unwrap_or_else(|e| e.into_inner()) {
            grip.rests();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Simulated vehicle that behaves like those of the title: tyres that transmit force by their slip, load that moves
    /// between front and rear, and wheels that lock and spin. It receives the positions of the pedals with a delay and
    /// through a curve of its own.
    #[derive(Clone)]
    struct Car {
        /// Load on each wheel at rest (N); share of the total force that is added to the load on the front axle; number
        /// of wheels, the first half of which are front wheels; and friction coefficient of each tyre.
        rests: [f32; 4],
        sways: f32,
        wheels: usize,
        sticks: [f32; 4],
        /// Value of the title's table relative to that coefficient, the same for all wheels; 0: there is no table.
        table: f32,
        best: f32,
        brakes: [f32; 4],
        /// Torque of the engine on each wheel in the gears 1 to 3 (Nm), and maximum speed in each gear (m/s).
        engine: [[f32; 4]; 3],
        tops: [f32; 3],
        /// Whether the title itself eases the brake.
        eases: bool,
        /// Curve from the position of each pedal to the share of its maximum: start, end, and exponent.
        way: [[f32; 3]; 2],
        ground: [f32; 4],
        pace: f32,
        turns: [f32; 4],
        slips: [f32; 4],
        pushes: [f32; 4],
        gives: [[f32; 2]; 4],
        eased: [bool; 4],
        sway: [f32; 2],
        gear: usize,
        late: VecDeque<[u8; 2]>,
        /// Maximum variation of the loads by a rough road, as a share.
        rough: f32,
        shakes: [f32; 4],
        /// The speed remains constant whatever the wheels do, to determine the actual limit.
        held: bool,
        rng: u32,
    }

    const HIGH: f32 = 0.33;
    /// Time step of the simulation (s).
    const STEP: f32 = 0.0005;

    impl Car {
        /// Rear-wheel drive, 1500 kg, slightly more weight in front. The brakes can lock the wheels, and the engine
        /// makes them spin in first gear.
        fn new() -> Self {
            Self {
                rests: [3900.0, 3900.0, 3450.0, 3450.0], sways: 0.2, wheels: 4, sticks: [1.15, 1.15, 1.25, 1.25], table: 0.9, best: 0.12, brakes: [2100.0, 2100.0, 1200.0, 1200.0],
                engine: [[0.0, 0.0, 2100.0, 2100.0], [0.0, 0.0, 1150.0, 1150.0], [0.0, 0.0, 700.0, 700.0]], tops: [16.0, 28.0, 45.0], eases: false,
                way: [[8.0, 250.0, 1.0]; 2], ground: [1.0; 4], pace: 0.0, turns: [0.0; 4], slips: [0.0; 4], pushes: [0.0; 4], gives: [[0.0; 2]; 4], eased: [false; 4],
                sway: [0.0; 2], gear: 0, late: VecDeque::from(vec![[0; 2]; 35]), rough: 0.0, shakes: [0.0; 4], held: false, rng: 1,
            }
        }

        /// Two wheels, one behind the other.
        fn motorcycle() -> Self {
            Self {
                rests: [1250.0, 1250.0, 0.0, 0.0], sways: 0.42, wheels: 2, sticks: [1.3; 4], best: 0.1, brakes: [900.0, 260.0, 0.0, 0.0],
                engine: [[0.0, 1300.0, 0.0, 0.0], [0.0, 800.0, 0.0, 0.0], [0.0, 500.0, 0.0, 0.0]], tops: [22.0, 36.0, 60.0], ..Self::new()
            }
        }

        fn front(&self, i: usize) -> bool {
            i < self.wheels / 2
        }

        fn share(&self, pedal: usize, pull: u8) -> f32 {
            let [from, to, power] = self.way[pedal];
            ((f32::from(pull) - from) / (to - from)).clamp(0.0, 1.0).powf(power)
        }

        fn load(&self, i: usize) -> f32 {
            let sways = if self.front(i) { self.sway[0] } else { -self.sway[0] } / (self.wheels / 2) as f32;
            ((self.rests[i] + sways) * (1.0 + self.rough * self.shakes[i])).max(0.0)
        }

        fn random(&mut self) -> f32 {
            self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.rng >> 16) as f32 / 65536.0
        }

        /// Runs for `seconds` with these positions of the pedals. They are registered once per millisecond.
        fn goes(&mut self, seconds: f32, pulls: [u8; 2]) {
            for step in 0..(seconds / STEP).round() as usize {
                if step % 2 == 0 {
                    self.late.push_back(pulls);
                    self.late.pop_front();
                }
                if self.rough > 0.0 && step % 80 == 0 {
                    self.shakes = std::array::from_fn(|_| 2.0 * self.random() - 1.0);
                }
                self.once();
            }
        }

        fn once(&mut self) {
            let pulls = self.late[0];
            let [brake, gas] = [BRAKE, GAS].map(|pedal| self.share(pedal, pulls[pedal]));
            let turn = (0..self.wheels).filter(|&i| self.engine[0][i] > 0.0).map(|i| self.turns[i] * HIGH).fold(0.0f32, f32::max);
            if turn > 0.95 * self.tops[self.gear] && self.gear < 2 {
                self.gear += 1;
            } else if self.gear > 0 && turn < 0.6 * self.tops[self.gear - 1] {
                self.gear -= 1;
            }
            let revs = turn / self.tops[self.gear];
            for i in 0..self.wheels {
                let way = self.pace.max(0.3);
                let slip = (self.turns[i] * HIGH - self.pace) / way;
                self.slips[i] = slip.clamp(-10.0, 10.0) / self.best;
                let s = self.slips[i].abs();
                let holds = if s <= 1.0 { s * (2.0 - s) } else { let t = ((s - 1.0) / 3.0).min(1.0); 1.0 - 0.25 * t * t * (3.0 - 2.0 * t) };
                self.pushes[i] = self.load(i) * self.sticks[i] * self.ground[i] * holds * slip.signum();
                let all = self.engine[self.gear][i];
                let driven = all * (gas * (1.0 - 0.25 * (2.0 * revs - 1.0).powi(2)) - (1.0 - gas) * 0.06);
                let mut braked = self.brakes[i] * brake + 15.0;
                self.eased[i] = self.eases && self.pace > 5.0 && (slip < -1.1 * self.best || self.eased[i] && slip < -0.6 * self.best);
                if self.eased[i] {
                    braked *= 0.5;
                }
                self.gives[i] = [driven, braked];
                // The brake can stop a wheel but not turn it backwards. A driven wheel also has the inertia of the
                // engine.
                let heavy = 1.3 + if all > 0.0 { [6.0, 3.0, 1.5][self.gear] } else { 0.0 };
                let free = self.turns[i] + STEP * (driven - self.pushes[i] * HIGH) / heavy;
                let brakes = STEP * braked / heavy;
                let next = if free.abs() < brakes { 0.0 } else { free - brakes * free.signum() };
                // At a very low speed, the tyre is too stiff for the time step.
                let rolls = self.pace / HIGH;
                self.turns[i] = if self.pace < 4.0 && s < 1.0 && (next - rolls) * (self.turns[i] - rolls) < 0.0 { rolls } else { next };
            }
            let all: f32 = self.pushes[..self.wheels].iter().sum();
            let mass: f32 = self.rests.iter().sum::<f32>() / 9.81;
            if !self.held {
                self.pace = (self.pace + STEP * all / mass).max(0.0);
            }
            // The springs overshoot slightly before they settle.
            let to = -all * self.sways;
            self.sway[1] += STEP * (90.0 * (to - self.sway[0]) - 11.0 * self.sway[1]);
            self.sway[0] += STEP * self.sway[1];
        }

        /// The wheels as the title would report them at this moment.
        fn wheels(&self) -> [Option<(Wheel, Works)>; WHEELS] {
            std::array::from_fn(|i| (i < self.wheels).then(|| {
                let (load, pushes) = (self.load(i), [0.0, self.pushes[i]]);
                let wheel = Wheel {
                    place: [0.0; 3], touching: load > 0.0, at: [0.0; 3], kind: 3, ground: crate::haptics::feet::Ground::Stone, whose: crate::ground::Whose::Map, sinks: 0.0, wet: false,
                    slip: [0.0; 2], slides: 0.0, pace: [0.0, self.pace], squeezed: 0.05, stop: 0.2, steered: 0.0,
                };
                let [driven, braked] = self.gives[i];
                (wheel, Works { slips: [0.0, self.slips[i]], pushes, driven, braked, eased: self.eased[i], load, grip: self.ground[i], high: HIGH, table: self.table * self.sticks[i] })
            }))
        }

        /// Actual limit: the position at which the first wheel exceeds its optimum slip or lifts off when the pedal is
        /// pressed very slowly at the current speed.
        fn really(&self, pedal: usize) -> Option<f32> {
            let mut car = self.clone();
            (car.turns, car.sway, car.held, car.rough) = ([car.pace / HIGH; 4], [0.0; 2], true, 0.0);
            for pull in 0..=255u8 {
                let mut pulls = [0; 2];
                pulls[pedal] = pull;
                car.goes(0.12, pulls);
                if (0..car.wheels).any(|i| car.slips[i].abs() > 1.0 || car.load(i) <= 0.0) {
                    return Some(f32::from(pull));
                }
            }
            None
        }
    }

    /// Drives the vehicle: the title's frames, some of them late, each with the range of the pedals since the last one.
    pub(super) struct Drive {
        car: Car,
        grip: Grip,
        ms: f32,
        rate: f32,
        shown: [Option<u8>; 2],
        pulls: [u8; 2],
    }

    impl Drive {
        fn new(car: Car, rate: f32) -> Self {
            let mut grip = Grip::new();
            grip.takes(7);
            Self { car, grip, ms: 1000.0, rate, shown: [None; 2], pulls: [0; 2] }
        }

        /// Moves the pedals to these positions within the first time (s) and holds them until the second one, or until
        /// the condition is met.
        fn feet(&mut self, to: [u8; 2], [moves, stays]: [f32; 2], until: impl Fn(&Car) -> bool) {
            let (from, mut gone) = (self.pulls, 0.0);
            while gone < stays && !until(&self.car) {
                let frame = (1.0 + 0.5 * (self.car.random() - 0.5)) / self.rate;
                let at = |t: f32| [0, 1].map(|i| (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * (t / moves).min(1.0)) as u8);
                let (first, last) = (at(gone), at(gone + frame));
                for part in 0..4 {
                    self.car.goes(frame / 4.0, at(gone + frame * part as f32 / 4.0));
                }
                (gone, self.pulls) = (gone + frame, last);
                self.ms += 1000.0 * frame;
                let spans = [0, 1].map(|i| [first[i].min(last[i]), first[i].max(last[i])]);
                let turn = self.car.turns[1].max(self.car.turns[3]) * HIGH;
                let engine = Engine { gear: self.car.gear as i32 + 1, revs: (turn / self.car.tops[self.car.gear]).clamp(0.15, 1.0) };
                let shown = self.grip.step(&Frame { ms: self.ms as u64, pulls: spans, wheels: self.car.wheels(), engine, hand: false });
                for (i, &[_, most]) in spans.iter().enumerate() {
                    // The wall never changes under the finger: the pedal is released, or it is near neither the old nor
                    // the new position.
                    if shown[i] != self.shown[i] && most >= LET_GO {
                        let near = |z: Option<u8>| z.is_some_and(|z| (-0.4..2.4).contains(&(f32::from(most) / NINTH - f32::from(z))));
                        assert!(!near(shown[i]) && !near(self.shown[i]), "{:?} to {:?} at {spans:?}", self.shown, shown);
                    }
                }
                self.shown = shown;
            }
        }

        /// Accelerates to this speed, releases the throttle and brakes to a standstill. Returns the wall of the brake
        /// at the beginning of the braking.
        fn round(&mut self, gas: u8, pace: f32, brake: u8, moves: f32) -> Option<u8> {
            self.feet([0, gas], [0.15, 30.0], |car| car.pace > pace);
            self.feet([0, 0], [0.08, 0.5], |_| false);
            let wall = self.shown[BRAKE];
            self.feet([brake, 0], [moves, 12.0], |car| car.pace < 0.5);
            self.feet([0, 0], [0.08, 0.6], |_| false);
            wall
        }

        /// Accelerates to this speed and rolls with both pedals released.
        fn rolls(&mut self, pace: f32) {
            self.feet([0, 110], [0.3, 30.0], |car| car.pace > pace);
            self.feet([0, 0], [0.05, 0.4], |_| false);
        }

        /// Distance from the position of a finger that rests on this wall to the actual limit (of 255).
        fn late(&self, pedal: usize, wall: Option<u8>, pace: f32) -> Option<f32> {
            let mut car = self.car.clone();
            car.pace = pace;
            Some(car.really(pedal)? - NINTH * f32::from(wall?) - RESTS)
        }
    }

    /// The same for the tests of other modules. `sees` receives the wheels, the positions of the pedals and the time
    /// since the last frame, and returns the wall on L2.
    pub(crate) struct Road(Car, [u8; 2]);
    pub(crate) type Sees<'a> = &'a mut dyn FnMut([Option<(Wheel, Works)>; WHEELS], [u8; 2], u64) -> Option<u8>;

    impl Road {
        pub(crate) fn strong() -> Self {
            Self(Car::new(), [0; 2])
        }

        /// The brakes cannot lock the wheels.
        pub(crate) fn weak() -> Self {
            Self(Car { brakes: [700.0, 700.0, 380.0, 380.0], ..Car::new() }, [0; 2])
        }

        /// Accelerates to 25 m/s and brakes to a standstill. Returns the wall at the beginning of the braking.
        pub(crate) fn stops(&mut self, sees: Sees) -> Option<u8> {
            let mut wall = None;
            let mut feet = |to: [u8; 2], most: usize, until: fn(&Car) -> bool| {
                for _ in 0..most {
                    if until(&self.0) {
                        break;
                    }
                    self.1 = [0, 1].map(|i| to[i].clamp(self.1[i].saturating_sub(60), self.1[i].saturating_add(60)));
                    self.0.goes(0.04, self.1);
                    wall = sees(self.0.wheels(), self.1, 40);
                }
                wall
            };
            feet([0, 200], 600, |car| car.pace > 25.0);
            let wall = feet([0, 0], 12, |_| false);
            feet([255, 0], 300, |car| car.pace < 0.5);
            feet([0, 0], 15, |_| false);
            wall
        }
    }

    /// A wall is right if the wheels still hold while the finger rests on it, and lose their grip soon after it: at
    /// most 1.6 zones behind the position of the finger.
    fn right(late: Option<f32>) -> bool {
        late.is_some_and(|late| (-9.0..=1.6 * NINTH).contains(&late))
    }

    #[test]
    fn the_locking_point_is_found_after_a_few_stops_with_any_input() {
        // The brake is pressed abruptly, slowly, or only lightly.
        for (brake, moves) in [(255, 0.06), (255, 0.5), (130, 0.3), (90, 0.2)] {
            // The title's frame rate can fall to 13.5 FPS.
            for rate in [10.0, 13.5, 22.0, 60.0] {
                let mut d = Drive::new(Car::new(), rate);
                assert_eq!(d.round(200, 25.0, brake, moves), None, "nothing is known yet");
                // The wall is right from the second stop on.
                for _ in 0..3 {
                    let wall = d.round(200, 25.0, brake, moves);
                    let late = d.late(BRAKE, wall, 20.0);
                    assert!(right(late), "brake {brake} in {moves} s at {rate} frames: {wall:?} {late:?}");
                }
            }
        }
    }

    /// A random car: its weight and the distribution of it, the strength of the brakes and of the engine, the driven
    /// wheels, and the curves of the pedals vary.
    fn any(rng: &mut Car) -> Car {
        let mut r = |from: f32, to: f32| from + (to - from) * rng.random();
        let (weight, ahead) = (r(9000.0, 32000.0), r(0.42, 0.62));
        let [front, rear] = [weight * ahead / 2.0, weight * (1.0 - ahead) / 2.0];
        let (stick, sways) = (r(0.8, 1.6), r(0.1, 0.3));
        let (strong, bias) = (r(0.7, 2.2), r(0.5, 0.7));
        let brake = weight * stick * HIGH * strong / 2.0;
        let gas = weight * stick * HIGH * r(0.15, 0.6) / 2.0;
        let driven: [f32; 4] = match (r(0.0, 3.0)) as u8 { 0 => [1.0, 1.0, 0.0, 0.0], 1 => [0.0, 0.0, 1.0, 1.0], _ => [0.45, 0.45, 0.55, 0.55] };
        let way = [[r(0.0, 16.0), r(235.0, 255.0), r(0.92, 1.15)], [r(0.0, 16.0), r(235.0, 255.0), r(0.92, 1.15)]];
        Car {
            rests: [front, front, rear, rear], sways, sticks: [stick; 4], best: r(0.06, 0.2), brakes: [brake * bias, brake * bias, brake * (1.0 - bias), brake * (1.0 - bias)],
            engine: [1.0, 0.55, 0.33].map(|gear: f32| driven.map(|d| d * gas * gear)), eases: r(0.0, 1.0) > 0.6, way, rough: r(0.0, 0.15), rng: rng.rng, ..Car::new()
        }
    }

    #[test]
    fn the_wall_is_correct_or_absent_for_any_car() {
        let mut rng = Car { rng: 77, ..Car::new() };
        let (mut there, mut wrong, mut none) = (0, Vec::new(), 0);
        for n in 0..60 {
            let car = any(&mut rng);
            let (gas, brake) = (if n % 3 == 0 { 255 } else { 190 }, [255, 160, 110][n % 3]);
            let mut d = Drive::new(car, [28.0, 45.0, 13.5][n / 3 % 3]);
            (0..3).for_each(|_| { d.round(gas, 20.0, brake, 0.1); });
            for _ in 0..3 {
                let wall = d.round(gas, 20.0, brake, 0.1);
                let mut car = d.car.clone();
                car.pace = 15.0;
                let really = car.really(BRAKE);
                match (wall, really) {
                    (None, None) => none += 1,
                    // The limit is so close to the end of the pull that a wall has hardly any effect.
                    (None, Some(at)) if at > 240.0 => none += 1,
                    (Some(8), None) => none += 1,
                    (wall, _) => {
                        there += 1;
                        let late = really.zip(wall).map(|(at, wall)| at - NINTH * f32::from(wall) - RESTS);
                        if !right(late) {
                            wrong.push((n, brake, wall, really, late, d.car.eases, d.car.way[0]));
                        }
                    }
                }
            }
        }
        assert!(there > 120 && wrong.len() * 25 <= there, "{there} with an edge, {none} rightly without, wrong: {wrong:?}");
    }

    /// On another ground the wall moves as soon as the wheels are on it, and moves back when they have left it.
    #[test]
    fn another_ground_moves_the_wall_at_once() {
        let mut d = Drive::new(Car::new(), 40.0);
        (0..2).for_each(|_| { d.round(200, 25.0, 255, 0.1); });
        let mut seen = Vec::new();
        for ground in [1.0, 0.7, 0.45, 0.3, 1.0] {
            d.car.ground = [ground; 4];
            d.rolls(14.0);
            let late = d.late(BRAKE, d.shown[BRAKE], 14.0);
            assert!(right(late), "ground {ground}: {:?} {late:?}", d.shown);
            seen.push(d.shown[BRAKE].unwrap());
        }
        assert!(seen[0] > seen[1] && seen[1] > seen[2] && seen[2] >= seen[3] && seen[4] > seen[1], "{seen:?}");
        // Two wheels are on grass: these lock first.
        d.car.ground = [1.0, 0.45, 1.0, 0.45];
        d.feet([0, 0], [0.05, 0.3], |_| false);
        assert!(right(d.late(BRAKE, d.shown[BRAKE], d.car.pace)) && d.shown[BRAKE].unwrap() <= seen[2] + 1, "{:?}", d.shown);
    }

    /// The wall of the throttle is where the driven wheels spin in the current gear. There is none if the engine cannot
    /// make them spin.
    #[test]
    fn the_gas_has_its_wall_in_the_gears_in_which_the_wheels_spin() {
        let mut d = Drive::new(Car::new(), 35.0);
        assert_eq!(d.shown, [None; 2]);
        (0..3).for_each(|_| { d.round(255, 25.0, 255, 0.1); });
        assert!(d.car.pace < 0.5 && d.car.gear == 0);
        let late = d.late(GAS, d.shown[GAS], 4.0);
        assert!(right(late), "{:?} {late:?}", d.shown);
        // In third gear it cannot, but on wet grass it can.
        d.feet([0, 200], [0.3, 30.0], |car| car.pace > 32.0);
        d.feet([0, 0], [0.05, 0.4], |_| false);
        assert_eq!((d.car.gear, d.shown[GAS]), (2, None));
        d.car.ground = [0.3; 4];
        d.feet([0, 0], [0.05, 0.2], |_| false);
        assert!(right(d.late(GAS, d.shown[GAS], 30.0)), "{:?}", d.shown);
        // With a weak engine there is no wall at all.
        let mut weak = Car::new();
        weak.engine.as_flattened_mut().iter_mut().for_each(|torque| *torque *= 0.4);
        let mut d = Drive::new(weak, 35.0);
        for _ in 0..3 {
            d.round(255, 20.0, 255, 0.1);
            assert_eq!(d.shown[GAS], None);
        }
    }

    /// On a motorcycle, the wall of the brake is where the front wheel locks or the rear wheel is about to lift, and
    /// that of the throttle is where the front wheel lifts or the rear wheel spins.
    #[test]
    fn a_motorcycle_has_its_walls_where_a_wheel_lifts_too() {
        for (sticks, sways) in [(1.3, 0.42), (0.8, 0.42), (1.5, 0.5), (1.1, 0.3)] {
            let mut d = Drive::new(Car { sticks: [sticks; 4], sways, ..Car::motorcycle() }, 40.0);
            (0..3).for_each(|_| { d.round(255, 20.0, 255, 0.1); });
            d.rolls(12.0);
            for pedal in [BRAKE, GAS] {
                let (wall, mut car) = (d.shown[pedal], d.car.clone());
                car.pace = 12.0;
                let really = car.really(pedal);
                match really {
                    Some(at) if at < 235.0 => assert!(right(wall.map(|wall| at - NINTH * f32::from(wall) - RESTS)), "{sticks} {sways}, pedal {pedal}: {wall:?} {really:?}"),
                    Some(_) => (),
                    None => assert!(wall.is_none_or(|wall| wall == 8), "{wall:?}"),
                }
            }
        }
    }

    /// With some launchers the response of the pedals is not linear: the wall is slightly wrong at first, and is
    /// corrected while the finger rests on it.
    #[test]
    fn the_wall_is_corrected_while_the_finger_rests_on_it() {
        for power in [0.7, 1.5, 2.0] {
            let mut d = Drive::new(Car { way: [[20.0, 235.0, power]; 2], ..Car::new() }, 40.0);
            (0..2).for_each(|_| { d.round(200, 25.0, 255, 0.1); });
            d.rolls(20.0);
            let first = d.late(BRAKE, d.shown[BRAKE], 20.0);
            for _ in 0..4 {
                let rests = d.shown[BRAKE].map_or(255, |zone| (NINTH * f32::from(zone) + RESTS) as u8);
                d.feet([rests, 0], [0.15, 1.0], |_| false);
                d.rolls(20.0);
            }
            let late = d.late(BRAKE, d.shown[BRAKE], 20.0);
            assert!(right(late), "{power}: {first:?} {late:?}");
        }
    }

    /// The wheels are read while the title is updating them, and the forces are zero for a moment. This has no effect.
    #[test]
    fn a_reading_during_an_update_has_no_effect() {
        let mut d = Drive::new(Car::new(), 40.0);
        (0..2).for_each(|_| { d.round(200, 25.0, 255, 0.1); });
        d.feet([0, 200], [0.2, 30.0], |car| car.pace > 20.0);
        let is = |g: &Grip| (g.known.sticks.map(|s| s.is), g.known.weights.map(|w| w.on.map(|w| w.is)), g.known.brakes.map(|b| b.torque), g.back);
        let was = is(&d.grip);
        for ms in 0..20 {
            let wheels = d.car.wheels().map(|w| w.map(|(wheel, works)| (wheel, Works { pushes: [0.0; 2], driven: 0.0, braked: 0.0, ..works })));
            let shown = d.grip.step(&Frame { ms: d.ms as u64 + 20 * ms, pulls: [[0, 0], [200, 200]], wheels, engine: Engine { gear: 1, revs: 0.5 }, hand: false });
            assert_eq!(shown, d.shown);
        }
        assert_eq!(is(&d.grip), was);
    }

    #[test]
    fn a_wall_is_the_last_zone_before_the_edge() {
        // The zone begins at least 10 (of 255) before the limit. There is no wall before the first perceptible
        // position, nor at the end of the pull.
        let at = |edge: f32| zone(edge, None);
        assert_eq!([at(20.0), at(37.0), at(45.0), at(94.0), at(96.0), at(158.0), at(240.0), at(252.0), at(f32::INFINITY)], [None, None, Some(1), Some(2), Some(3), Some(5), Some(8), None, None]);
        // The zone remains the same while the limit fluctuates around its end.
        assert_eq!([zone(94.0, Some(3)), zone(96.0, Some(2)), zone(102.0, Some(2)), zone(250.0, None), zone(253.0, Some(8))], [Some(3), Some(2), Some(3), None, Some(8)]);
    }

    /// The torque of the brakes is measured with the pedal fully pressed. A different value is adopted at the third
    /// measurement; a single wrong reading has no effect.
    #[test]
    fn a_single_wrong_reading_does_not_change_the_torque() {
        let mut all = All::default();
        all.told(120.0, 0.5, 900.0);
        assert!((all.torque - 1800.0).abs() < 1.0 && !all.sure, "from half of the travel, as there are no better values");
        all.told(255.0, 1.0, 2000.0);
        all.told(255.0, 1.0, 300.0);
        assert_eq!((all.torque, all.sure), (2000.0, true));
        all.told(255.0, 1.0, 2010.0);
        (0..2).for_each(|_| all.told(255.0, 1.0, 2600.0));
        assert!((all.torque - 2003.0).abs() < 1.0);
        all.told(255.0, 1.0, 2600.0);
        assert_eq!(all.torque, 2600.0);
        all.told(120.0, 0.5, 100.0);
        assert_eq!(all.torque, 2600.0, "only the pedal down tells then");
    }

    /// The input reports arrive on another thread; their minimum and maximum between two frames are used.
    #[test]
    fn the_pulls_between_two_frames_are_kept() {
        pulled([9, 9]);
        assert_eq!(looked([3, 4]), [[3, 3], [4, 4]], "nobody has asked");
        WATCHED.store(true, Relaxed);
        [[10, 200], [90, 180], [40, 255]].into_iter().for_each(pulled);
        assert_eq!(looked([0, 0]), [[10, 90], [180, 255]]);
        assert_eq!(looked([7, 8]), [[7, 7], [8, 8]]);
        WATCHED.store(false, Relaxed);
    }
}
