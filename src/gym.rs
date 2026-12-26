//! Sets in the gym: L2 and R2 pressed together for each repetition.
//!
//! The title gives every exercise the same light effect (a shoulder press a heavy
//! one, kettlebells none), whatever the load, and does not tell the load. What
//! shows it is how fast the weight goes up, by the player's hand: on the bench 60 took
//! 0.34 to 0.49 s and 140 took 0.72, 0.91 and 1.14 s. The more tired, the slower, too.
//! So the next repetition is as hard as the last one was slow.
//!
//! The QTE (cross to mash for a weight too heavy) is that slowness too: the weight creeps
//! up, cross pressed or not. Nothing else of the title's tells it.
//!
//! A kettlebell is heavy at the bottom, less on its way and light at the top, by the
//! height of the hand. Never free: the game counts a press even at the very top.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::trigger::Trigger;
use crate::vh::Api;

/// The title's two effects, from an in-game log.
pub(crate) const LIFT: [u8; 10] = [1, 1, 2, 4, 2, 1, 1, 1, 1, 1];
pub(crate) const PRESS: [u8; 10] = [8, 8, 8, 8, 6, 6, 4, 4, 2, 2];

/// A kettlebell from the bottom.
const SWING: [u8; 10] = [2, 2, 3, 6, 3, 2, 2, 2, 2, 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Lift,
    Press,
    Kettlebell,
}

/// A set being done and how hard it has become (0 to [`HARDEST`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Lifting {
    pub kind: Kind,
    pub level: u8,
    /// Where a kettlebell is: 0 at the bottom (or not known), 1 on its way, 2 at the top.
    pub height: u8,
    /// Cross is pressed again and again to get the weight up at all.
    pub struggle: bool,
    /// Hanging, or holding it without moving, for long.
    pub tremble: bool,
    /// Nothing left on the way up: 1 shaking harder, 2 a jerk.
    pub gives_way: u8,
}

/// Hand height above its lowest point (m) at which the kettlebell counts as on its way, and as at
/// the top. A swing raises it by 1.4 m; with good timing, the press occurred at 0.2 m (in-game log).
const ON_ITS_WAY: f32 = 0.45;
const TOP: f32 = 0.90;
/// Minimum hand travel (m) that identifies a kettlebell swing while the title plays the effect of
/// a weight: 1.07 to 1.31 m in an in-game log, against at most 0.60 m for the weights.
const SWINGS: f32 = 0.90;

pub(crate) const HARDEST: u8 = 12;

/// The resistance at this level. Never the pad's full one for a lift, so that a
/// set can be finished.
pub(crate) fn growing(set: Lifting) -> Trigger {
    let level = set.level.min(HARDEST);
    Trigger::MultiFeedback(match set.kind {
        // From half of the title's to all of it.
        Kind::Press => PRESS.map(|z| (z * (HARDEST + level)).div_ceil(2 * HARDEST)),
        // The lowest strength over the whole travel is far too strong; in a single zone only, the
        // resistance ends behind that zone, which produces a click.
        Kind::Kettlebell if set.height == 2 => [0, 0, 0, 0, 0, 1, 1, 1, 1, 1],
        Kind::Kettlebell if set.height == 0 => SWING.map(|z| (z + level / 4).min(7)),
        _ => LIFT.map(|z| z + level / 4),
    })
}

/// How far the hand rose (m) over the last `ms` of the way, up to `at`; `None` before.
fn rose(way: &[(u64, f32)], at: u64, ms: u64) -> Option<f32> {
    let &(_, now) = way.last()?;
    let then = way.iter().rev().find(|&&(t, _)| at.wrapping_sub(t) >= ms)?.1;
    Some(now - then)
}

fn span(way: &[(u64, f32)]) -> [f32; 2] {
    way.iter().fold([f32::MAX, f32::MIN], |[l, h], &(_, z)| [l.min(z), h.max(z)])
}

/// The level of a weight that took `ms` for the middle 70% of `moved` metres.
fn by_pace(moved: f32, ms: u64) -> f32 {
    let per_metre = ms as f32 / (0.7 * moved);
    ((per_metre - 1000.0) / 200.0).clamp(0.0, 12.0)
}

/// How far the hand went (m), and how long the middle 70% of it took (ms).
fn travel(way: &[(u64, f32)]) -> (f32, u64) {
    let [low, high] = span(way);
    let size = high - low;
    if way.is_empty() || size < 0.05 {
        return (0.0, 0);
    }
    let inside = |z: f32| (0.15..=0.85).contains(&((z - low) / size));
    // The first time through: what comes after is holding it.
    let Some(from) = way.iter().position(|&(_, z)| inside(z)) else { return (size, 0) };
    let to = way[from..].iter().position(|&(_, z)| !inside(z)).map_or(way.len() - 1, |n| from + n);
    (size, way[to].0 - way[from].0)
}

/// How long (ms) it took from where it began to move (5 cm up) to 85% of the way, the
/// first time through; `None` under 0.2 m.
fn climb(way: &[(u64, f32)]) -> Option<u64> {
    let [low, high] = span(way);
    let size = high - low;
    if way.is_empty() || size < 0.2 {
        return None;
    }
    let from = way.iter().position(|&(_, z)| z - low >= 0.05)?;
    let to = from + way[from..].iter().position(|&(_, z)| z - low >= 0.85 * size)?;
    Some(way[to].0 - way[from].0)
}

/// Minimum share of the lift height that the hand covers in its first 250 ms from 2 cm up in a lifted
/// repetition: of 0.63 m, lifted ones covered 28 to 44 cm and two slower ones 14 cm (with the stamina
/// decreasing as in a lifted repetition, not three times as fast, as in the QTE), and QTEs 3 to
/// 7.5 cm (in-game logs of 0.1.124 to 0.1.127).
const STARTS: f32 = 0.16;

/// Where the way is not known: a start under this (m) with the stamina going this fast
/// (of 1 a second) is the QTE.
const BLIND: f32 = 0.10;
const DRAINING: f32 = 0.05;

/// Climb time of a lifted repetition on the bench (ms; in-game logs: 280 to 310), and the minimum
/// accepted as the quickest climb of a set.
const BENCH: u64 = 300;
const QUICKEST: u64 = 250;

/// Worst-case progress (share of the lift height) of a lifted repetition `ms` after it began to move:
/// that of one 2.5 times as slow as `climb`, linear from 8% (5 cm of 0.63 m) on; at most 85%.
fn due(ms: u64, climb: u64) -> f32 {
    (0.08 + 0.77 * ms as f32 / (2.5 * climb as f32)).min(0.85)
}

/// A weight counts as dropped when it descends at this speed (m/s) or faster and the triggers are
/// released within this time (ms). In-game log: 2.4 to 3.0 m/s in squats, where a drop costs no
/// health; 1.1 to 1.5 m/s when lowered slowly, in one case 2.2 m/s.
const DROPPED: f32 = 2.3;
const LET_GO: u64 = 300;

/// The speed (m/s) that means dropped, from this high (m; 0: not known): most of a free
/// fall's. Hip thrusts fall 0.28 m only: 1.7 to 2.4 let go at once, 0.7 to 1.1 let down.
fn dropped_at(high: f32) -> f32 {
    if high < 0.2 { DROPPED } else { (0.70 * (2.0 * 9.81 * high).sqrt()).min(DROPPED) }
}
/// On its way for this long (ms), and not for more than 4 s, a weight is too heavy, pushed with cross or not: 60 on
/// the bench is up after 700 at most, 140 after 1000 and more.
const TOO_LONG: u64 = 650;
/// Time (ms) until the arms begin to tremble while hanging from a bar or holding a weight up,
/// depending on the remaining stamina (of 1): 5 s at 70% or more, immediately at 10%.
/// In pull-ups, the stamina decreased from 81 to 48, 22 and 0%, in about 6 s each.
fn holds(stamina: f32) -> u64 {
    (((stamina - 0.1) / 0.6).clamp(0.0, 1.0) * 5000.0) as u64
}
/// With a weight up, the tremble begins sooner: after 1 s at half the stamina (intended for hip thrusts).
fn holds_up(stamina: f32) -> u64 {
    let s = if stamina >= 0.5 { 1.0 + (stamina - 0.5) / 0.2 * 4.0 } else { (stamina - 0.1) / 0.4 };
    (s.clamp(0.0, 5.0) * 1000.0) as u64
}
/// With this little they tremble on the way up and down as well.
const SPENT: f32 = 0.25;
/// With this little they give way on the way up, for so long at most (ms).
const NOTHING: f32 = 0.10;
const WAY_UP: u64 = 2500;

/// A jerk of 120 ms about every half a second, not quite evenly. `t` is since the pull (ms).
fn jerks(t: u64) -> bool {
    [150, 600, 1220].iter().any(|from| (*from..from + 120).contains(&(t % 1600)))
}
/// Cross pressed within this time (ms) counts as mashing: the presses observed in the QTE were closer
/// together (in 0.1.120, where each one shook for this long, they were felt as one continuous shake).
const MASHING: u64 = 400;
/// A hand that has not moved for this long (ms) is where it was going.
const STILL: u64 = 700;

/// A weight on its way down.
#[derive(Clone, Copy)]
struct Down {
    since: u64,
    free: Option<u64>,
    last: Option<(u64, f32)>,
    fastest: f32,
    landed: bool,
    /// From this speed on it is dropped (m/s).
    limit: f32,
}

impl Down {
    /// Whether it has just landed, dropped.
    fn step(&mut self, at: u64, pulls: [u8; 2], hand: Option<f32>) -> bool {
        if self.free.is_none() && pulls.iter().all(|&p| p < 40) {
            self.free = Some(at);
        }
        let Some(z) = hand else { return false };
        match self.last {
            // Over 40 ms: the hand moves once a frame only.
            Some((t, was)) if at.wrapping_sub(t) >= 40 => {
                let speed = (was - z).abs() * 1000.0 / at.wrapping_sub(t) as f32;
                self.fastest = self.fastest.max(speed);
                self.last = Some((at, z));
                let free = self.free.is_some_and(|f| f.wrapping_sub(self.since) < LET_GO);
                if !self.landed && free && self.fastest >= self.limit && speed < 0.4 * self.fastest {
                    self.landed = true;
                    return true;
                }
            }
            None => self.last = Some((at, z)),
            _ => {}
        }
        false
    }

    fn tell(self) {
        let free = self.free.map_or(0, |f| f.wrapping_sub(self.since));
        tracing::info!("gym: let down at {:.2} m/s at most, the triggers let go in {free} ms", self.fastest);
    }
}

struct Set {
    kind: Option<Kind>,
    /// When it was last seen going on (ms).
    last: u64,
    /// Both pressed since.
    since: Option<u64>,
    reps: u32,
    quickest: u64,
    level: u8,
    height: u8,
    /// Cross pressed while both triggers are held; how many repetitions in this set had it.
    pushes: u32,
    struggled: u32,
    /// The way down: when it began and the triggers were free, the hand before, its greatest speed (m/s).
    down: Option<Down>,
    /// It has landed, dropped: until told.
    dropped: bool,
    /// The stamina left (of 1), and since when the weight is up.
    stamina: f32,
    top: Option<u64>,
    /// Since when the weight moves in this repetition.
    moves: Option<u64>,
    /// Where the hand was when it last went anywhere (ms, m).
    rests: (u64, f32),
    /// The hand while they are held (ms, m).
    way: Vec<(u64, f32)>,
    /// How far it goes in a repetition of this set (m; 0: not known).
    far: f32,
    /// The feet do it (leg extensions); how far hand and foot have been in this repetition.
    feet: bool,
    /// The title calls it a weight, the hand says kettlebell.
    bell: bool,
    limbs: [[f32; 2]; 2],
    /// That is from the first repetition, which may take getting into place too.
    rough: bool,
    /// The hand's lowest in this set (m).
    lowest: f32,
    /// Cross pressed again and again: a treadmill or a bike.
    taps: u32,
    cross: bool,
    /// The QTE: both shake for it now; this repetition had it.
    qte: bool,
    had_qte: bool,
    /// Both shake now (for the log).
    shaking: bool,
    /// When cross was last pressed (ms; 0: not yet).
    pressed_at: u64,
    /// Where the hand began to move in this repetition (ms, m: 2 cm up), and whether its
    /// first 250 ms have been looked at.
    starts: Option<(u64, f32)>,
    started: bool,
    /// The QTE told without the way known (the one before went under 0.2 m): up is where
    /// the hand stops.
    blind: bool,
    /// At the top, where the lift height is not known: remains set until the triggers are released
    /// (in 0.1.130, small movements of the hand at the top repeatedly triggered the shake).
    topped: bool,
    /// The quickest climb (ms; 0: none yet) of a lifted repetition in this set: the reference for
    /// detecting the QTE.
    lifted: u64,
    /// The stamina while they are held (ms, of 1), as it changes: how fast it goes tells
    /// the QTE where the way is not known.
    breath: Vec<(u64, f32)>,
}

impl Set {
    const NEW: Self = Self { kind: None, last: 0, since: None, reps: 0, quickest: u64::MAX, level: 0, height: 0, pushes: 0, struggled: 0, down: None, dropped: false, stamina: 1.0, top: None, moves: None, rests: (0, f32::NAN), way: Vec::new(), far: 0.0, feet: false, bell: false, limbs: [[f32::MAX, f32::MIN]; 2], rough: false, lowest: f32::MAX, taps: 0, cross: false, qte: false, had_qte: false, shaking: false, pressed_at: 0, starts: None, started: false, blind: false, topped: false, lifted: 0, breath: Vec::new() };

    /// The one of `[hand, foot]` that tells how the weight goes.
    fn limb(&mut self, both: [Option<f32>; 2]) -> Option<f32> {
        if self.since.is_none() {
            self.limbs = [[f32::MAX, f32::MIN]; 2];
        }
        for (span, z) in self.limbs.iter_mut().zip(both) {
            if let Some(z) = z {
                *span = [span[0].min(z), span[1].max(z)];
            }
        }
        both[usize::from(self.feet)]
    }

    /// After a repetition: the feet, where only they have moved. Returns how far each did.
    fn settle(&mut self) -> [f32; 2] {
        let far = self.limbs.map(|[low, high]| (high - low).max(0.0));
        if self.kind == Some(Kind::Lift) && far[0] < 0.1 && far[1] >= 0.25 {
            self.feet = true;
            if let Some(down) = &mut self.down {
                down.limit = dropped_at(far[1]);
            }
        }
        far
    }

    fn step(&mut self, at: u64, kind: Option<Kind>, pulls: [u8; 2], hand: Option<f32>, cross: bool) -> Option<Lifting> {
        let Some(kind) = kind else {
            // The title lets go for a moment as a set begins.
            if let Some(down) = self.down.take() {
                down.tell();
            }
            if at.wrapping_sub(self.last) > 1500 {
                *self = Self::NEW;
            }
            return None;
        };
        // Mostly the title gives a kettlebell nothing, but once it had a weight's effect.
        let kind = if self.bell && kind == Kind::Lift { Kind::Kettlebell } else { kind };
        if self.kind != Some(kind) {
            *self = Self { kind: Some(kind), bell: self.bell, lowest: self.lowest, ..Self::NEW };
        }
        self.last = at;
        let pressed = cross && !self.cross;
        self.cross = cross;
        if pressed {
            self.pressed_at = at;
        }
        self.taps += u32::from(pressed);
        if self.since.is_some() {
            if pressed {
                self.pushes += 1;
            }
            if pressed && self.pushes == 2 && kind != Kind::Kettlebell {
                // Once more each time, whatever the pace says.
                self.struggled += 1;
                self.level = self.level.max((3 + 2 * self.struggled).min(HARDEST.into()) as u8);
            }
            if self.breath.len() < 4000 && self.breath.last().is_none_or(|&(_, s)| s != self.stamina) {
                self.breath.push((at, self.stamina));
            }
            if let Some(z) = hand && self.way.len() < 4000 {
                self.way.push((at, z));
                let [low, high] = span(&self.way);
                // Not a number at first: that is a move.
                if self.rests.1.is_nan() || (z - self.rests.1).abs() >= 0.015 {
                    self.rests = (at, z);
                }
                if self.moves.is_none() && high - low >= 0.05 {
                    self.moves = Some(at);
                }
                if self.starts.is_none() && z - low >= 0.02 {
                    self.starts = Some((at, z));
                }
                // Immediate detection of the QTE: the weight rises slowly from the start (0.1.127 detected it
                // 0.2 to 1 s later; the slower the rise, the later the detection).
                if !self.started
                    && kind != Kind::Kettlebell
                    && let Some((from, z0)) = self.starts
                    && at.wrapping_sub(from) >= 250
                {
                    self.started = true;
                    let went = z - z0;
                    // Lift height unknown (first repetition of a set, maximum weight on the bench; or a previous
                    // repetition of only 11 cm, tested in 0.1.128): a slow start, and the stamina decreasing as in
                    // the QTE, by 9 to 11%/s against 1.5 to 2.5%/s in a lifted repetition.
                    let before = self.breath.iter().rev().find(|b| b.0 <= from).map_or(self.stamina, |b| b.1);
                    let draining = (before - self.stamina) * 1000.0 / at.wrapping_sub(from).max(1) as f32;
                    let blind = self.far < 0.2 && went < BLIND && draining >= DRAINING;
                    if (self.far >= 0.2 && went < STARTS * self.far || blind) && !self.qte {
                        self.blind = self.far < 0.2;
                        (self.qte, self.had_qte) = (true, true);
                        static TOLD: AtomicU32 = AtomicU32::new(0);
                        if TOLD.fetch_add(1, Relaxed) < 60 {
                            tracing::info!(
                                "gym: the QTE: {:.1} cm in its first 250 ms, one he lifts {:.1} at least: both triggers shake",
                                went * 100.0,
                                STARTS * self.far * 100.0
                            );
                        }
                    }
                }
            }
        }
        if let Some(down) = &mut self.down {
            self.dropped |= down.step(at, pulls, hand);
        }
        match self.since {
            None if pulls.iter().all(|&p| p >= 230) => {
                if let Some(down) = self.down.take() {
                    down.tell();
                }
                self.since = Some(at);
                self.pushes = 0;
                self.way.clear();
                self.moves = None;
                (self.qte, self.had_qte) = (false, false);
                (self.starts, self.started, self.blind, self.topped) = (None, false, false, false);
                self.breath.clear();
                if kind == Kind::Kettlebell {
                    tracing::info!("gym: pressed at {:.2} m, step {}", hand.unwrap_or(f32::NAN) - self.lowest, self.height);
                }
            }
            Some(since) if pulls.iter().any(|&p| p < 180) => {
                self.since = None;
                self.down = (kind != Kind::Kettlebell).then_some(Down { since: at, free: None, last: None, fastest: 0.0, landed: false, limit: DROPPED });
                let took = at.wrapping_sub(since);
                // Shorter: no repetition.
                if took >= 400 {
                    self.reps += 1;
                    self.quickest = self.quickest.min(took);
                    let slower = (took - self.quickest) as f32 / self.quickest as f32;
                    let (moved, ms) = travel(&self.way);
                    if kind == Kind::Lift && moved >= SWINGS {
                        self.bell = true;
                        self.lowest = span(&self.way)[0];
                    }
                    // Up and held, or released on the way up (in a test of 0.1.127, a QTE released at 0.25 m made the
                    // next one count as up at 23 cm)? Only a complete repetition provides the lift height and the pace.
                    let high = span(&self.way)[1];
                    let topped = self.way.iter().find(|&&(_, z)| z >= high - 0.015).map_or(at, |&(t, _)| t);
                    let whole = moved >= 0.93 * self.far || at.wrapping_sub(topped) >= 150;
                    // The last one's: getting into place goes further (hip thrusts: 0.34 m, then 0.28).
                    if moved >= 0.2 && whole || self.far == 0.0 {
                        self.far = moved;
                        self.rough = self.reps == 1;
                    }
                    let level = match kind {
                        // How long these are held is timing, not strength.
                        Kind::Kettlebell => (self.reps as f32 * 0.5).min(8.0),
                        _ if moved >= 0.2 => by_pace(moved, ms),
                        // The hand tells nothing (the first one only takes the bar).
                        _ => (self.reps as f32 * 0.25).min(2.0) + (slower * 8.0).min(5.0),
                    };
                    // One quick repetition does not rest anybody.
                    let level = (level as u8).min(HARDEST);
                    // The first one's pace is rough as well: the second says better.
                    let least = match self.struggled {
                        0 => 0,
                        n => (3 + 2 * n).min(HARDEST.into()) as u8,
                    };
                    if let Some(down) = &mut self.down {
                        down.limit = dropped_at(moved);
                    }
                    self.level = if self.reps == 2 && moved >= 0.2 && kind != Kind::Kettlebell { level.max(least) } else { self.level.max(level) };
                    let climbed = climb(&self.way);
                    tracing::info!(
                        "gym: repetition {} held {took} ms, the hand {moved:.2} m in {ms} ms, climbed in {}, cross {} times, level {}{}",
                        self.reps,
                        climbed.map_or("-".into(), |ms| format!("{ms} ms")),
                        self.pushes,
                        self.level,
                        if self.had_qte { ", the QTE" } else { "" }
                    );
                    // Reference for detecting the QTE in the following repetitions: the quickest lifted one.
                    if let Some(ms) = climbed
                        && whole
                        && ms <= TOO_LONG
                        && !self.had_qte
                        && self.pushes < 2
                    {
                        self.lifted = if self.lifted == 0 { ms } else { self.lifted.min(ms) };
                    }
                }
            }
            _ => {}
        }
        if kind != Kind::Kettlebell {
            // It is up: as far as the ones before.
            let [low, high] = span(&self.way);
            let gone = if self.far > 0.0 { (high - low) / self.far } else { 0.0 };
            // Or most of the way and at rest.
            let up = if self.blind {
                self.topped |= high - low >= 0.15 && at.wrapping_sub(self.rests.0) >= 250;
                self.topped
            } else {
                gone >= 0.93 || gone >= 0.75 && at.wrapping_sub(self.rests.0) >= STILL
            };
            let slow = self.far > 0.0 && !self.rough && self.moves.is_some_and(|m| (TOO_LONG..4000).contains(&at.wrapping_sub(m)));
            // Pushed with cross twice: the title's QTE for a weight too heavy.
            let pushed = self.pushes >= 2;
            // Cross pressed now or recently: the player assists the lift, and nothing shakes
            // (in the QTE, shaking is active only while cross is not pressed).
            let mashing = self.cross || self.pressed_at != 0 && at.wrapping_sub(self.pressed_at) < MASHING;
            // The QTE, whether or not cross is pressed: the weight rises slowly from the start, and from halfway
            // or earlier the title prompts for cross until it is up. In-game logs (0.1.123, 0.1.124): 200 ms
            // after the start of the movement, QTEs had covered 14 to 19% of the lift height and lifted
            // repetitions 44 to 71%; the middle 70% of it took 0.72 to 0.94 s against 0.25 to 0.36 s.
            // Criterion: still on its way, and behind the position of a repetition 2.5 times as slow as the
            // quickest of this set (that of the bench if none yet). Reduced by a fifth where the lift height is
            // that of the first repetition, which may be a quarter too large (hip thrusts: 0.34 m, then 0.28 m).
            // Not applied to the first repetition, which has no reference. Both shake until the weight is up,
            // released or stationary, but not while cross is pressed.
            let quickest = if self.lifted > 0 { self.lifted.max(QUICKEST) } else { BENCH };
            let after = self.moves.map_or(0, |m| at.wrapping_sub(m));
            let least = due(after, quickest) * if self.rough { 0.8 } else { 1.0 };
            let on_its_way = rose(&self.way, at, 150).is_some_and(|d| d >= 0.02 * self.far)
                && rose(&self.way, at, 300).is_some_and(|d| d >= 0.05 * self.far);
            if !self.qte && self.far >= 0.2 && self.since.is_some() && self.moves.is_some() && after >= 200 && !up && gone < least && on_its_way {
                (self.qte, self.had_qte) = (true, true);
                static TOLD: AtomicU32 = AtomicU32::new(0);
                if TOLD.fetch_add(1, Relaxed) < 60 {
                    tracing::info!(
                        "gym: the QTE: {:.0}% of the way {after} ms after it began to move, one he lifts {:.0}% at least: both triggers shake",
                        gone * 100.0,
                        least * 100.0
                    );
                }
            }
            if self.qte && (up || self.since.is_none() || gone >= 0.6 && at.wrapping_sub(self.rests.0) >= 250) {
                self.qte = false;
            }
            let struggle = self.since.is_some() && !up && (slow || pushed || self.qte) && !mashing;
            if struggle != self.shaking {
                self.shaking = struggle;
                static TOLD: AtomicU32 = AtomicU32::new(0);
                if TOLD.fetch_add(1, Relaxed) < 200 {
                    let why = [(slow, "too long"), (pushed, "the QTE's cross"), (self.qte, "the QTE")].iter().filter(|w| w.0).map(|w| w.1).collect::<Vec<_>>();
                    let stops = if self.since.is_none() { "let go" } else if up { "up" } else if mashing { "cross pressed" } else { "" };
                    match struggle {
                        true => tracing::info!("gym: both triggers shake ({}) at {:.0}% of the way", why.join(", "), gone * 100.0),
                        false => tracing::info!("gym: the shaking stops ({stops}) at {:.0}% of the way", gone * 100.0),
                    }
                }
            }
            let hangs = self.far < 0.2 && !(high - low >= 0.05);
            self.top = if self.since.is_some() && up { self.top.or(Some(at)) } else { None };
            let held = if hangs { self.since } else { self.top };
            let long = held.is_some_and(|from| at.wrapping_sub(from) >= if hangs { holds(self.stamina) } else { holds_up(self.stamina) });
            // Not while the triggers are free: the next pull needs its resistance.
            let down = self.down.is_some_and(|d| d.free.is_none() && at.wrapping_sub(d.since) < 3000);
            let spent = self.stamina <= SPENT && (self.since.is_some() || down);
            let tremble = long || spent;
            let lifts = self.since.map(|since| at.wrapping_sub(since)).filter(|&t| t < WAY_UP && !up && self.stamina < NOTHING);
            let gives_way = lifts.map_or(0, |t| 1 + u8::from(jerks(t)));
            return Some(Lifting { kind, level: self.level, height: 0, struggle, tremble, gives_way });
        }
        self.lowest = self.lowest.min(hand.unwrap_or(f32::MAX));
        // Nothing changes under a finger that holds it.
        if self.since.is_none() {
            self.height = hand.map_or(0, |z| u8::from(z - self.lowest > ON_ITS_WAY) + u8::from(z - self.lowest > TOP));
        }
        (self.reps > 0 || self.taps < 3).then_some(Lifting { kind, level: self.level, height: self.height, struggle: false, tremble: false, gives_way: 0 })
    }
}

/// When the title last had the player at an exercise (ms; 0: not).
static EXERCISE: AtomicU64 = AtomicU64::new(0);

/// Whether the player is exercising now, or was recently.
pub(crate) fn busy() -> bool {
    let before = EXERCISE.load(Relaxed).max(LIFTING.load(Relaxed));
    before != 0 && unsafe { GetTickCount64() }.wrapping_sub(before) < 400
}

/// How high the right hand is above the player's middle (m, as bits; not a number: not known).
static HAND: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
/// The same of the right foot.
static FOOT: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// The weight has just hurt the player (ms; 0: not).
static HIT: AtomicU64 = AtomicU64::new(0);
/// How long it jolts (ms). At a leg machine 110 and 200 were sent and not felt.
const HIT_FOR: u64 = 450;

/// Whether a weight has just hit.
pub(crate) fn hit() -> bool {
    let at = HIT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < HIT_FOR
}

/// Whether a dropped weight jolts. Not in a shoulder press, which comes down fast of
/// itself: without the tasks, as hip thrusts, but 0.51 m and not 0.28. Leg machines
/// (by the feet) only if asked for.
fn drop_jolts(tasks: bool, far: f32, feet: bool, legs: bool) -> bool {
    if feet { legs } else { tasks || far < 0.4 }
}

/// The player's health while exercising: whether it has just dropped.
fn hurt(was: &AtomicU32, now: u32) -> bool {
    let before = was.swap(now, Relaxed);
    before != 0 && now < before
}

/// How much stamina is left (of 1, as bits; not a number: not known).
static STAMINA: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// When the title last had a weight's effect on the triggers (ms; 0: not). Not every
/// machine has the tasks (a shoulder press), or has them all the time.
static LIFTING: AtomicU64 = AtomicU64::new(0);

/// What is being lifted, by the title's effects and how far L2 and R2 are pressed.
pub(crate) fn now(titles: [Option<Trigger>; 2], in_vehicle: bool, pulls: [u8; 2]) -> Option<Lifting> {
    static SET: Mutex<Set> = Mutex::new(Set::NEW);
    let at = unsafe { GetTickCount64() };
    let is = |zones| titles == [Some(Trigger::MultiFeedback(zones)); 2];
    let idle = titles.iter().all(|t| matches!(t, None | Some(Trigger::Off)));
    let kind = if in_vehicle {
        None
    } else if is(LIFT) {
        Some(Kind::Lift)
    } else if is(PRESS) {
        Some(Kind::Press)
    } else if idle && at.wrapping_sub(EXERCISE.load(Relaxed)) < 400 {
        Some(Kind::Kettlebell)
    } else {
        None
    };
    if matches!(kind, Some(Kind::Lift | Kind::Press)) {
        LIFTING.store(at, Relaxed);
    }
    let mut set = SET.lock().unwrap_or_else(|e| e.into_inner());
    let was = set.kind;
    let both = [&HAND, &FOOT].map(|z| Some(f32::from_bits(z.load(Relaxed))).filter(|z| z.is_finite()));
    let hand = set.limb(both);
    let stamina = f32::from_bits(STAMINA.load(Relaxed));
    set.stamina = if stamina.is_finite() { stamina } else { 1.0 };
    let reps = set.reps;
    let lifting = set.step(at, kind, pulls, hand, crate::pad::held() & crate::pad::A != 0);
    if set.reps != reps {
        let [hand, foot] = if set.reps > reps { set.settle() } else { [0.0; 2] };
        tracing::info!("gym: stamina {:.0}%, hand {hand:.2} m, foot {foot:.2} m, by the feet: {}", stamina * 100.0, set.feet);
    }
    if std::mem::take(&mut set.dropped) {
        let tasks = at.wrapping_sub(EXERCISE.load(Relaxed)) < 1500;
        let jolts = drop_jolts(tasks, set.far, set.feet, crate::settings::options().gym_legs);
        // Not twice, where it has cost health as well.
        if jolts && at.wrapping_sub(HIT.load(Relaxed)) > 1000 {
            HIT.store(at, Relaxed);
        }
        tracing::info!("gym: dropped, jolt: {jolts} (tasks: {tasks})");
    }
    if set.kind != was {
        match set.kind {
            Some(kind) => tracing::info!("gym: {kind:?}"),
            None => tracing::info!("gym: the set is over"),
        }
    }
    lifting
}

/// From the script, each frame. Both tasks run while an exercise is done, and
/// were not seen together anywhere else.
pub(crate) fn poll(api: &Api) {
    const TASK_ACTIVE: u64 = 0x3855_BEAA_4F89_FCCE;
    const COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
    const BONE_COORDS: u64 = 0xBF17_94B1_E83F_8039;
    const BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
    const RIGHT_HAND: u64 = 22798;
    const RIGHT_FOOT: u64 = 33646;
    static FOOT_KNOWN: AtomicBool = AtomicBool::new(false);
    static FRAME: AtomicU64 = AtomicU64::new(0);
    static KNOWN: AtomicBool = AtomicBool::new(false);
    let at = unsafe { GetTickCount64() };
    let before = EXERCISE.load(Relaxed).max(LIFTING.load(Relaxed));
    let going_on = before != 0 && at.wrapping_sub(before) < 400;
    if !going_on {
        HAND.store(f32::NAN.to_bits(), Relaxed);
        FOOT.store(f32::NAN.to_bits(), Relaxed);
    }
    // Dropped, the bar ends the exercise: a little longer.
    static HEALTH: AtomicU32 = AtomicU32::new(0);
    let watched = before != 0 && at.wrapping_sub(before) < 3000;
    if !watched {
        HEALTH.store(0, Relaxed);
        STAMINA.store(f32::NAN.to_bits(), Relaxed);
    }
    let look = FRAME.fetch_add(1, Relaxed) % 6 == 0;
    if !(look || watched) || ![PLAYER_PED_ID, TASK_ACTIVE].iter().all(|&id| api.has(id)) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if [a, b] == [0; 2] {
        return;
    }
    if look && [163, 141].iter().all(|&task| api.ask(TASK_ACTIVE, &[a, b, task])[0] & 0xFF != 0) {
        EXERCISE.store(at, Relaxed);
    }
    // Asked once for each exercise.
    static ASKED: AtomicBool = AtomicBool::new(false);
    if !going_on {
        ASKED.store(false, Relaxed);
    } else if !ASKED.swap(true, Relaxed) {
        let known = [COORDS, BONE_COORDS, BONE_INDEX].iter().all(|&id| api.has(id))
            && api.ask(BONE_INDEX, &[a, b, RIGHT_HAND])[0] as i32 > 0;
        KNOWN.store(known, Relaxed);
        FOOT_KNOWN.store(known && api.ask(BONE_INDEX, &[a, b, RIGHT_FOOT])[0] as i32 > 0, Relaxed);
    }
    const STAMINA_NOW: u64 = 0x76C5_574A_88A5_E358;
    const STAMINA_MOST: u64 = 0x49EC_11AA_34BD_501D;
    if going_on && [STAMINA_NOW, STAMINA_MOST].iter().all(|&id| api.has(id)) {
        let [now, most] = [STAMINA_NOW, STAMINA_MOST].map(|id| f32::from_bits(api.ask(id, &[a, b])[0] as u32));
        STAMINA.store(if most > 0.0 { now / most } else { f32::NAN }.to_bits(), Relaxed);
    }
    const ENTITY_HEALTH: u64 = 0x158C_3F08_7DC9_7878;
    if watched && api.has(ENTITY_HEALTH) {
        let before = HEALTH.load(Relaxed);
        let health = (api.ask(ENTITY_HEALTH, &[a, b])[0] as i32).max(0) as u32;
        if hurt(&HEALTH, health) {
            if at.wrapping_sub(HIT.load(Relaxed)) > 1000 {
                HIT.store(at, Relaxed);
            }
            tracing::info!("gym: hurt, health {before} to {health}");
        }
    }
    if going_on && KNOWN.load(Relaxed) {
        // A vector is x and y in the first cell, z in the second.
        let z = |cells: [u64; 2]| f32::from_bits(cells[1] as u32);
        let middle = z(api.ask(COORDS, &[a, b, 1]));
        let above = |tag: u64| {
            let z = z(api.ask(BONE_COORDS, &[a, b, tag, 0, 0])) - middle;
            if z.abs() < 2.5 { z } else { f32::NAN }.to_bits()
        };
        HAND.store(above(RIGHT_HAND), Relaxed);
        FOOT.store(if FOOT_KNOWN.load(Relaxed) { above(RIGHT_FOOT) } else { f32::NAN.to_bits() }, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The levels after each repetition of a set with these lengths (s).
    fn levels(kind: Kind, took: &[f32]) -> Vec<u8> {
        let (mut set, mut at) = (Set::NEW, 10_000);
        took.iter()
            .map(|s| {
                for (ms, pulls) in [(800, [0, 0]), (50, [120, 255]), (50, [255, 255]), ((s * 1000.0) as u64, [255, 90]), (100, [0, 0])] {
                    at += ms;
                    set.step(at, Some(kind), pulls, None, false);
                }
                set.level
            })
            .collect()
    }

    #[test]
    fn sets_from_his_log_get_harder() {
        let bench = levels(Kind::Lift, &[1.7, 1.8, 2.0, 2.1, 2.1, 3.1, 2.4, 3.5]);
        let legs = levels(Kind::Lift, &[1.7, 1.9, 1.8, 1.9, 1.8, 1.9, 1.9, 2.0, 2.1, 2.2, 2.2, 2.5]);
        let dips = levels(Kind::Lift, &[1.6, 1.3, 1.4, 1.3, 1.3, 1.3, 1.3, 1.3, 1.5, 1.2, 1.3, 1.4, 1.3]);
        let pullups = levels(Kind::Lift, &[1.6, 2.5, 3.2]);
        for set in [&bench, &legs, &dips, &pullups] {
            assert!(set.is_sorted() && set[0] == 0, "{set:?}");
        }
        assert!([&bench, &pullups].iter().all(|set| *set.last().unwrap() >= 5), "{bench:?} {pullups:?}");
        assert!((4..=8).contains(legs.last().unwrap()) && *dips.last().unwrap() <= 5, "{legs:?} {dips:?}");
        // Strong arms and a bare bar: as light as the title has it to the end.
        let easy = levels(Kind::Lift, &[1.5; 25]);
        assert_eq!(growing(Lifting { kind: Kind::Lift, level: easy[24], height: 0, struggle: false, tremble: false, gives_way: 0 }), Trigger::MultiFeedback(LIFT));
        // Three that tire as much as eight: as hard, sooner.
        assert!(pullups[2] > bench[2] && pullups[2] > legs[2], "{pullups:?} {bench:?} {legs:?}");
        assert_eq!(levels(Kind::Lift, &[1.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0])[7], 7);
        assert_eq!(levels(Kind::Lift, &[0.1; 5]), [0; 5], "only tapped");
    }

    #[test]
    fn a_set_ends_and_the_next_starts_light() {
        let mut set = Set::NEW;
        for (at, pulls) in [(100, [255; 2]), (2100, [0; 2]), (3000, [255; 2]), (7000, [0; 2])] {
            set.step(at, Some(Kind::Lift), pulls, None, false);
        }
        let level = set.level;
        assert!(level > 0);
        set.step(7100, Some(Kind::Lift), [0; 2], None, false);
        assert_eq!(set.step(7500, None, [0; 2], None, false), None);
        assert_eq!(set.step(7600, Some(Kind::Lift), [0; 2], None, false).unwrap().level, level, "let go for a moment");
        set.step(9500, None, [0; 2], None, false);
        assert_eq!(set.step(9600, Some(Kind::Lift), [0; 2], None, false).unwrap().level, 0);
    }

    #[test]
    fn a_kettlebell_is_heavy_from_the_first_on() {
        let bell = Some(Kind::Kettlebell);
        let mut set = Set::NEW;
        // Pulled as early as possible, all counted by the game: triggers released for 0.1 to 0.3 s.
        let heavy = [(0, 0), (900, 255), (2400, 0), (2510, 255), (4000, 0), (4300, 255), (5900, 0)]
            .map(|(at, pull)| set.step(1000 + at, bell, [pull; 2], None, false) == Some(Lifting { kind: Kind::Kettlebell, level: set.level, height: 0, struggle: false, tremble: false, gives_way: 0 }));
        assert_eq!((heavy, set.reps), ([true; 7], 3));
        // A treadmill: cross again and again, no triggers.
        let mut set = Set::NEW;
        let runs: Vec<bool> = (0..8).map(|i| set.step(1000 + 50 * i, bell, [0; 2], None, i % 2 == 1).is_some()).collect();
        assert_eq!(runs, [true, true, true, true, true, false, false, false]);
    }

    #[test]
    fn a_kettlebell_the_title_calls_a_weight_is_one() {
        let swing = |far: f32| {
            let mut set = Set::NEW;
            let (mut at, mut shown) = (1000, Vec::new());
            for _ in 0..4 {
                // Up in 1 s and held for a moment, then let go: down at 4 m/s.
                for (i, pull) in (0..32).map(|i| (i, 255)).chain((0..16).map(|i| (i, 0))) {
                    at += 50;
                    let up = if pull > 0 { (i as f32 / 16.0).min(1.0) } else { (1.0 - i as f32 * 0.2).max(0.0) };
                    let z = -0.6 + far * up;
                    let limb = set.limb([Some(z), Some(-0.9)]);
                    let now = set.step(at, Some(Kind::Lift), [pull; 2], limb, false).unwrap();
                    shown.push((now.kind, now.struggle || now.tremble, set.dropped));
                }
            }
            shown
        };
        let bell = swing(1.15);
        assert!(bell[..32].iter().all(|s| s.0 == Kind::Lift) && bell[33..].iter().all(|&s| s == (Kind::Kettlebell, false, false)));
        assert!(swing(0.6).iter().all(|s| s.0 == Kind::Lift));
        // Let go at the top and pressed there again at once: as light as any time.
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut step = |z: f32, pull: u8| {
            at += 50;
            let limb = set.limb([Some(z), Some(-0.9)]);
            set.step(at, Some(Kind::Lift), [pull; 2], limb, false).unwrap()
        };
        (0..30).for_each(|i| { step(-0.6 + (i as f32 * 0.1).min(1.15), 255); });
        (0..3).for_each(|_| { step(0.55, 0); });
        let again = step(0.5, 255);
        assert_eq!((again.kind, again.height), (Kind::Kettlebell, 2));
    }

    #[test]
    fn a_kettlebell_is_lighter_the_higher_it_is_pressed() {
        let bell = Some(Kind::Kettlebell);
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut height = |z: f32, pull: u8| {
            at += 50;
            set.step(at, bell, [pull; 2], Some(z), false).unwrap().height
        };
        assert_eq!([height(-0.67, 0), height(-0.67, 255), height(0.1, 255), height(0.7, 255)], [0; 4], "held: as it was pressed");
        assert_eq!([height(0.7, 150), height(0.6, 100), height(0.55, 255), height(-0.6, 255)], [2; 4], "again at the top");
        assert_eq!([height(0.7, 0), height(0.1, 0), height(0.0, 255)], [2, 1, 1], "on its way down");
        assert_eq!([height(-0.2, 0), height(-0.48, 0), height(-0.48, 255)], [1, 0, 0], "well timed");
        let sum = |level, height| match growing(Lifting { kind: Kind::Kettlebell, level, height, struggle: false, tremble: false, gives_way: 0 }) {
            Trigger::MultiFeedback(z) => z.iter().map(|&z| u32::from(z)).sum::<u32>(),
            _ => unreachable!(),
        };
        for level in 0..=8 {
            assert!(sum(level, 0) > sum(level, 1) && sum(level, 1) > sum(level, 2));
        }
    }

    #[test]
    fn cross_makes_it_harder_and_quiets_the_shaking() {
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut step = |ms: u64, pull: u8, cross: bool| {
            at += ms;
            set.step(at, Some(Kind::Lift), [pull; 2], None, cross).unwrap()
        };
        assert!(!step(0, 0, true).struggle && !step(50, 0, false).struggle && !step(50, 0, true).struggle, "choosing a weight");
        let before = [step(100, 255, false), step(100, 255, true), step(100, 255, false)];
        assert!(before.iter().all(|l| !l.struggle && l.level == 0), "once may be anything");
        let now = step(100, 255, true);
        assert!(!now.struggle && now.level == 5, "the QTE, cross pressed: still");
        assert!(!step(300, 255, false).struggle, "mashed");
        assert!(step(700, 255, false).struggle, "no more: it shakes");
        assert!(!step(100, 255, true).struggle, "pressed again: still");
        assert!(step(500, 255, false).struggle && !step(100, 0, false).struggle, "until he lets go");
        assert!(step(100, 0, false).level >= 5, "and it stays hard");
        for (ms, pull, cross) in [(100, 255, false), (100, 255, true), (100, 255, false), (100, 255, true), (100, 255, false)] {
            step(ms, pull, cross);
        }
        assert_eq!(step(100, 0, false).level, 7, "again in the next one");
        let mut down = Down { since: 0, free: None, last: None, fastest: 0.0, landed: false, limit: DROPPED };
        for (at, pull, z) in [(5, 170, 0.5), (45, 30, 0.49), (60, 0, 0.4), (85, 0, 0.41), (125, 0, 0.35)] {
            down.step(at, [pull; 2], Some(z));
        }
        assert!((down.fastest - 2.0).abs() < 0.01 && down.free == Some(45), "{}", down.fastest);
        assert_eq!(travel(&[(0, 0.0), (100, 0.0), (200, 0.2), (600, 0.5), (800, 0.6), (3000, 0.6)]), (0.6, 600));
    }

    #[test]
    fn the_pace_tells_the_load() {
        // From an in-game log: 60, 140, then 60 again, the last of it with cross pressed.
        let levels = |all: &[u64]| all.iter().map(|&ms| by_pace(0.48, ms) as u8).collect::<Vec<_>>();
        assert_eq!(levels(&[406, 406, 344, 406, 437, 485]), [1, 1, 0, 1, 1, 2]);
        assert_eq!(levels(&[719, 906, 1141, 938]), [5, 8, 11, 8]);
    }

    #[test]
    fn it_stops_shaking_once_the_weight_is_up() {
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut step = |ms: u64, pull: u8, z: f32, cross: bool| {
            at += ms;
            set.step(at, Some(Kind::Lift), [pull; 2], Some(z), cross).unwrap().struggle
        };
        // One that goes up by itself, then one that does not: cross twice, then not.
        for i in 0..=10 {
            assert!(!step(50, 255, i as f32 * 0.048, false));
        }
        step(500, 0, 0.0, false);
        step(500, 255, 0.0, false);
        let shakes: Vec<bool> = (0..20).map(|i| step(100, 255, (i as f32 * 0.03).min(0.48), i == 1 || i == 3)).collect();
        let from = shakes.iter().position(|&s| s);
        assert!(from == Some(7) && shakes[7..15].iter().all(|&s| s) && !shakes[15..].iter().any(|&s| s), "{shakes:?}");
    }

    #[test]
    fn a_dropped_weight_jolts_once_as_it_lands() {
        // Metres per 50 ms on the way down, and when the triggers are free.
        let lands = |speed: f32, free: u64| {
            let mut down = Down { since: 0, free: None, last: None, fastest: 0.0, landed: false, limit: DROPPED };
            (0..40u64).filter(|&i| {
                let at = 50 * i;
                let z = (0.6 - speed * 0.05 * i as f32).max(0.0);
                down.step(at, [if at >= free { 0 } else { 120 }; 2], Some(z))
            }).count()
        };
        // Squats, hip thrusts, a shoulder press; leg extensions as configured.
        assert_eq!([drop_jolts(true, 0.60, false, false), drop_jolts(false, 0.28, false, false), drop_jolts(false, 0.51, false, true)], [true, true, false]);
        assert_eq!([false, true].map(|legs| drop_jolts(true, 0.33, true, legs)), [false, true]);
        // Speeds measured in game: hip thrusts, squats and slow ones.
        let falls = |high: f32, speed: f32| speed >= dropped_at(high);
        assert!([2.32, 1.96, 2.41, 2.03, 1.84, 1.82, 1.75].iter().all(|&v| falls(0.28, v)) && !falls(0.28, 1.11));
        assert!(falls(0.60, 2.44) && !falls(0.60, 1.54) && falls(0.48, 3.44) && !falls(0.48, 0.67) && !falls(0.0, 2.2));
        assert_eq!([lands(2.6, 100), lands(3.5, 100), lands(1.5, 100), lands(2.17, 100), lands(2.6, 900)], [1, 1, 0, 0, 0]);
    }

    #[test]
    fn the_qte_shakes_without_cross_while_the_weight_creeps_up() {
        // Two sets logged in 0.1.124: the QTE without cross, then with it (the cross input is omitted here:
        // the movement alone must identify the QTE), after one and after three lifted repetitions.
        for set in [&[(LIFTED, 1.0), (QTE, 1.0), (QTE_CROSS, 1.0)][..], &SECOND.map(|w| (w, 1.0))] {
            let all = shaken(set);
            let qtes = all.len() - 2;
            assert!(all[..qtes].iter().all(|&s| s == (0, 0, false)), "{all:?}");
            assert!(all[qtes..].iter().all(|&(ms, from, qte)| qte && ms >= 700 && from <= 25), "{all:?}");
        }
    }

    #[test]
    fn the_qte_shakes_as_it_begins_to_creep() {
        // Sets logged in 0.1.127: every QTE is detected from its first quarter second on, however slowly the
        // weight rises; lifted repetitions, including the slower ones, are never detected as the QTE.
        let third = shaken(&THIRD.map(|w| (w, 1.0)));
        assert!(third[0] == (0, 0, false) && third[1..].iter().all(|&(ms, from, qte)| qte && ms >= 400 && from <= 12), "{third:?}");
        let fourth = shaken(&FOURTH.map(|w| (w, 1.0)));
        assert!(fourth.iter().zip([false, true, false, false, true]).all(|(&(ms, from, qte), was)| qte == was && (ms > 0) == was && from <= 20), "{fourth:?}");
    }

    #[test]
    fn after_a_short_first_one_the_qte_is_told_by_the_stamina() {
        // Set logged in 0.1.128: the first repetition only 11 cm, then the QTE (stamina 10%/s), then one with
        // an equally slow start but the stamina rate of a lifted repetition (2%/s).
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut run = |set: &mut Set, way: &[i32], drain: f32| {
            let mut shook = 0;
            for t in (0..=(way.len() as u64 - 1) * 100).step_by(20) {
                at += 20;
                let x = t as f32 / 100.0;
                let i = (x as usize).min(way.len() - 2);
                let cm = way[i] as f32 + (way[i + 1] - way[i]) as f32 * (x - i as f32);
                set.stamina = 0.9 - drain * t as f32 / 1000.0;
                shook += 20 * u64::from(set.step(at, Some(Kind::Lift), [255; 2], Some(0.5 + cm / 100.0), false).unwrap().struggle);
            }
            for _ in 0..40 {
                at += 20;
                set.step(at, Some(Kind::Lift), [0; 2], Some(0.5), false);
            }
            shook
        };
        let short: &[i32] = &[0, 2, 5, 8, 10, 11, 11, 11, 11, 11, 11, 11, 11];
        let qte: &[i32] = &[0, 0, 4, 4, 5, 6, 8, 9, 12, 15, 20, 25, 30, 37, 41, 44, 46, 47, 48, 48, 48, 48, 48];
        assert_eq!(run(&mut set, short, 0.02), 0);
        let shook = run(&mut set, qte, 0.10);
        assert!((1000..1800).contains(&shook), "{shook}");
        let mut other = Set::NEW;
        run(&mut other, short, 0.02);
        assert_eq!(run(&mut other, qte, 0.02), 0, "slow, but the stamina as in one he lifts");
        // First repetition of a set: maximum weight on the bench (0.1.129, 9%/s), and a lifted one (2%/s).
        let first: &[i32] = &[0, 0, 0, 2, 5, 7, 11, 14, 19, 23, 27, 33, 37, 42, 47, 53, 56, 59, 63, 64, 63, 63, 63, 62];
        let shook = run(&mut { Set::NEW }, first, 0.09);
        assert!((1000..1800).contains(&shook), "{shook}");
        assert_eq!(run(&mut { Set::NEW }, LIFTED, 0.02), 0);
        assert_eq!(run(&mut { Set::NEW }, first, 0.02), 0, "getting into place");
    }

    #[test]
    fn mashing_cross_in_the_qte_quiets_it_until_he_stops() {
        // The QTE with cross from the second logged set: detected 0.2 s after it began to move (0.7 s),
        // cross pressed at 0.8 and 0.95 s, for 40 ms each.
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut shook = Vec::new();
        for (r, way) in SECOND.iter().enumerate() {
            for t in (0..=(way.len() as u64 - 1) * 100).step_by(10) {
                at += 10;
                let x = t as f32 / 100.0;
                let i = (x as usize).min(way.len() - 2);
                let cm = way[i] as f32 + (way[i + 1] - way[i]) as f32 * (x - i as f32);
                let cross = r == 4 && [800, 950].iter().any(|&p| (p..p + 40).contains(&t));
                if set.step(at, Some(Kind::Lift), [255; 2], Some(0.5 + cm / 100.0), cross).unwrap().struggle && r == 4 {
                    shook.push(t);
                }
            }
            for _ in 0..80 {
                at += 10;
                set.step(at, Some(Kind::Lift), [0; 2], Some(0.5), false);
            }
        }
        // Up at 1.71 s: shaking until cross is pressed, none while it is pressed, again 0.4 s afterwards.
        assert!(shook.iter().all(|&t| t < 800 || t >= 950 + MASHING), "{shook:?}");
        assert!(shook.iter().any(|&t| t < 800) && shook.iter().filter(|&&t| t >= 1350).count() >= 30, "{shook:?}");
    }

    #[test]
    fn a_set_he_lifts_does_not_shake_however_tired() {
        let tired = [1.0, 1.15, 1.3, 1.45, 1.6, 1.7].map(|by| (LIFTED, by));
        assert!(shaken(&tired).iter().all(|&s| s == (0, 0, false)), "{:?}", shaken(&tired));
        // The slower lifted repetitions, slowed down further: at most "too long" at the very end, never the QTE.
        let second = SECOND[..3].iter().chain(&SECOND[1..3]).map(|&w| (w, 1.3)).collect::<Vec<_>>();
        assert!(shaken(&second).iter().all(|&(ms, from, qte)| !qte && (ms == 0 || from >= 85)), "{:?}", shaken(&second));
    }

    #[test]
    fn at_the_heaviest_the_qte_shakes_from_the_second_on() {
        // Every repetition is the QTE (maximum weight on the bench): the first one has no reference.
        let all = shaken(&[(QTE, 1.0), (QTE, 1.0), (QTE_CROSS, 1.0), (QTE, 1.2), (SECOND[3], 1.0)]);
        assert!(all[0] == (0, 0, false) && all[1..].iter().all(|&(ms, from, qte)| qte && ms >= 700 && from <= 25), "{all:?}");
    }

    #[test]
    fn a_shaky_hand_changes_nothing() {
        // A centimetre either way in each frame, as a hand in the title may go.
        let mut seed = 7u32;
        let mut jitter = |cm: f32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            cm + ((seed >> 16) % 201) as f32 / 100.0 - 1.0
        };
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut shook = Vec::new();
        for (way, by) in [(LIFTED, 1.0), (LIFTED, 1.4), (QTE, 1.0), (LIFTED, 1.6), (QTE_CROSS, 1.0), (LIFTED, 1.2)] {
            let mut ms = 0;
            for t in (0..=((way.len() - 1) as f32 * 100.0 * by) as u64).step_by(16) {
                at += 16;
                let x = t as f32 / (100.0 * by);
                let i = (x as usize).min(way.len() - 2);
                let cm = jitter(way[i] as f32 + (way[i + 1] - way[i]) as f32 * (x - i as f32));
                ms += 16 * u64::from(set.step(at, Some(Kind::Lift), [255; 2], Some(0.5 + cm / 100.0), false).unwrap().struggle);
            }
            for _ in 0..50 {
                at += 16;
                set.step(at, Some(Kind::Lift), [0; 2], Some(0.5), false);
            }
            shook.push(ms);
        }
        assert!(shook[0] == 0 && shook[1] == 0 && shook[3] == 0 && shook[5] == 0, "{shook:?}");
        assert!(shook[2] >= 600 && shook[4] >= 600, "{shook:?}");
    }

    /// Set logged in 0.1.124: hand height every 100 ms, in cm above its starting position.
    const LIFTED: &[i32] = &[0, 0, 0, 4, 26, 44, 54, 59, 62, 63, 62, 62, 62, 62];
    const QTE: &[i32] = &[0, 0, 0, 1, 3, 5, 9, 12, 19, 23, 31, 37, 42, 50, 54, 59, 62, 63, 63, 62, 62, 62];
    const QTE_CROSS: &[i32] = &[0, 0, 0, 3, 3, 5, 7, 9, 14, 17, 22, 30, 34, 41, 50, 56, 58, 61, 63, 63, 63, 63, 62];
    /// Sets logged in 0.1.127: the first, then the second (the QTE released at 0.25 m, two slower
    /// lifted repetitions, the QTE released again).
    const THIRD: [&[i32]; 6] = [
        &[0, 0, 0, 12, 26, 45, 54, 61, 62, 63, 63, 62],
        &[0, 0, 0, 2, 4, 5, 8, 12, 17, 23, 31, 35, 40, 49, 55, 58, 61, 63, 63, 63, 62, 62],
        &[0, 0, 0, 1, 3, 4, 6, 8, 14, 20, 26, 32, 40, 45, 51, 56, 60, 62, 63, 63, 62],
        &[0, 0, 1, 3, 3, 5, 6, 6, 9, 13, 18, 23, 29, 39, 46, 53],
        &[0, 0, 1, 3, 4, 5, 7, 9, 12, 15],
        &[0, 0, 2, 2, 3, 3, 4, 5, 5, 6, 8, 9, 12, 14, 16, 21, 25, 30, 37, 43, 50, 55, 59, 63, 63, 63, 63, 63],
    ];
    const FOURTH: [&[i32]; 5] = [
        &[0, 0, 0, 8, 23, 39, 54, 59, 61, 63, 63],
        &[0, 0, 0, 2, 2, 2, 3, 3, 4, 6, 8, 11, 15, 21, 25],
        &[0, 0, 0, 3, 8, 15, 21, 27, 33, 37, 45, 52],
        &[0, 0, 2, 5, 12, 20, 23, 32, 38, 45, 51, 54, 58, 60, 61, 63, 63, 63, 63, 62, 62],
        &[0, 0, 0, 1, 4, 7, 10, 14, 20, 26, 33],
    ];

    /// Second logged set: three lifted repetitions, the QTE without cross, then with it.
    const SECOND: [&[i32]; 5] = [
        &[0, 0, 0, 2, 25, 39, 52, 60, 62, 63, 63, 63, 63, 62, 62],
        &[0, 0, 2, 9, 21, 39, 47, 56, 60, 62, 63, 63, 62, 62],
        &[0, 0, 1, 9, 18, 37, 47, 55, 59, 62, 63, 63, 63, 62, 62, 62, 62, 62, 62, 62],
        &[0, 0, 0, 3, 4, 6, 8, 10, 15, 21, 26, 33, 38, 45, 52, 58, 62, 63, 63, 63, 62, 62, 62, 62, 62, 62, 62, 62, 62],
        &[0, 0, 0, 3, 4, 5, 7, 10, 12, 16, 19, 23, 28, 34, 41, 47, 53, 58, 63, 63, 63, 63, 63, 63, 63, 63, 63],
    ];

    /// A set of these ways, each slower `by` so much (1: as it was), gone through every
    /// 20 ms and let go: how long each shook while held (ms), from where (% of the way),
    /// and whether it was the QTE.
    fn shaken(reps: &[(&[i32], f32)]) -> Vec<(u64, u32, bool)> {
        let mut set = Set::NEW;
        let mut at = 1000;
        let top = reps.iter().flat_map(|r| r.0.iter()).max().map_or(1.0, |&cm| cm as f32);
        reps.iter()
            .map(|&(way, by)| {
                let (mut shook, mut from) = (0, 0);
                for t in (0..=((way.len() - 1) as f32 * 100.0 * by) as u64).step_by(20) {
                    at += 20;
                    let x = t as f32 / (100.0 * by);
                    let i = (x as usize).min(way.len() - 2);
                    let cm = way[i] as f32 + (way[i + 1] - way[i]) as f32 * (x - i as f32);
                    if set.step(at, Some(Kind::Lift), [255; 2], Some(0.5 + cm / 100.0), false).unwrap().struggle {
                        if shook == 0 {
                            from = (cm / top * 100.0).round() as u32;
                        }
                        shook += 20;
                    }
                }
                let qte = set.had_qte;
                for _ in 0..40 {
                    at += 20;
                    set.step(at, Some(Kind::Lift), [0; 2], Some(0.5), false);
                }
                (shook, from, qte)
            })
            .collect()
    }

    #[test]
    fn a_weight_that_takes_too_long_shakes_without_cross() {
        let shakes = |ms: u64| {
            let mut set = Set::NEW;
            (set.kind, set.far) = (Some(Kind::Lift), 0.47);
            (0..60u64).filter(|&i| {
                let z = (0.48 * (50 * i) as f32 / ms as f32).min(0.48);
                set.step(1000 + 50 * i, Some(Kind::Lift), [255; 2], Some(z), false).unwrap().struggle
            }).count()
        };
        // All the way: the middle 70% of it took 485, 719 and 1141 ms.
        assert_eq!(shakes(693), 0);
        assert!(shakes(1027) > 0 && shakes(1630) > 2 * shakes(1027), "{} {}", shakes(1027), shakes(1630));
    }

    #[test]
    fn stuck_near_the_top_it_shakes_until_it_is_there() {
        let mut set = Set::NEW;
        (set.kind, set.far) = (Some(Kind::Lift), 0.58);
        // To 88% in a second, then stuck, hardly moving, for one, then there.
        let shakes: Vec<bool> = (0..50u64).map(|i| {
            let z = if i < 20 { 0.0255 * i as f32 } else if i < 40 { 0.485 + 0.002 * (i - 20) as f32 } else { 0.58 };
            set.step(1000 + 50 * i, Some(Kind::Lift), [255; 2], Some(z), false).unwrap().struggle
        }).collect();
        assert!(shakes[20..40].iter().all(|s| *s) && shakes[41..].iter().all(|s| !*s), "{shakes:?}");
    }

    #[test]
    fn a_shorter_way_than_the_first_ends_the_shaking_too() {
        // Hip thrusts from an in-game log: 0.34 m, then 0.28 m each in about 2 s, held at the top.
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut lift = |far: f32, ms: u64, hold: u64| {
            let mut after = 0;
            for t in (0..ms + hold).step_by(50) {
                at += 50;
                let z = far * (t as f32 / ms as f32).min(1.0);
                after += u32::from(set.step(at, Some(Kind::Lift), [255; 2], Some(z), false).unwrap().struggle && t >= ms);
            }
            for _ in 0..10 {
                at += 50;
                set.step(at, Some(Kind::Lift), [0; 2], Some(0.0), false);
            }
            after
        };
        assert_eq!(lift(0.34, 700, 1000), 0);
        assert_eq!(lift(0.28, 600, 2000), 0, "the second one, as he felt it");
        assert_eq!([lift(0.28, 1900, 2500), lift(0.27, 1900, 2500)], [0, 0]);
    }

    #[test]
    fn the_second_repetition_puts_the_first_right() {
        // Hip thrusts measured in game: 0.34 m in 719 ms, then 0.27 m in 437 ms.
        let mut set = Set::NEW;
        let mut at = 1000;
        let mut lift = |far: f32, ms: u64| {
            for t in (0..ms + 800).step_by(10) {
                at += 10;
                let z = far * (t as f32 * 0.7 / ms as f32).min(1.0);
                set.step(at, Some(Kind::Lift), [255; 2], Some(z), false);
            }
            for _ in 0..50 {
                at += 10;
                set.step(at, Some(Kind::Lift), [0; 2], Some(0.0), false);
            }
            set.level
        };
        let levels = [lift(0.34, 719), lift(0.27, 437), lift(0.27, 350)];
        assert!(levels[0] >= 9 && (5..=7).contains(&levels[1]) && levels[2] == levels[1], "{levels:?}");
    }

    #[test]
    fn leg_machines_go_by_the_feet() {
        // One slow repetition and one let go at once; the other limb stays.
        let dropped = |hand: f32, foot: f32| {
            let mut set = Set::NEW;
            let mut at = 1000;
            let mut drops = Vec::new();
            for _ in 0..2 {
                for i in 0..80u64 {
                    at += 25;
                    // Up in 0.8 s, held, and down at 3 m/s from 1.2 s on.
                    let part = if i < 32 { i as f32 / 32.0 } else if i < 48 { 1.0 } else { (1.0 - 0.15 * (i - 48) as f32).max(0.0) };
                    let z = set.limb([Some(hand * part), Some(foot * part)]);
                    let reps = set.reps;
                    set.step(at, Some(Kind::Lift), [if i < 48 { 255 } else { 0 }; 2], z, false);
                    if set.reps > reps {
                        set.settle();
                    }
                }
                drops.push(std::mem::take(&mut set.dropped));
            }
            (set.feet, drops)
        };
        assert_eq!(dropped(0.03, 0.5), (true, vec![true, true]));
        assert_eq!(dropped(0.5, 0.5), (false, vec![true, true]));
        assert_eq!(dropped(0.03, 0.1), (false, vec![false, false]), "hanging");
    }

    #[test]
    fn arms_tremble_sooner_the_less_stamina_is_left() {
        assert_eq!([1.0, 0.8, 0.4, 0.1, 0.0].map(holds), [5000, 5000, 2500, 0, 0]);
        assert_eq!([1.0, 0.8, 0.6, 0.5, 0.3, 0.1, 0.0].map(|s| holds_up(s) / 100), [50, 50, 30, 10, 5, 0, 0]);
        // For how long (ms) of 6 s held: hanging, or a bar up after half a second.
        let tremble = |far: f32, stamina: f32| {
            let mut set = Set::NEW;
            (set.kind, set.far, set.reps, set.stamina) = (Some(Kind::Lift), far, 2, stamina);
            50 * (0..=120u64).filter(|&i| {
                let z = if far > 0.0 { far * (i as f32 / 10.0).min(1.0) } else { 0.01 * (i % 2) as f32 };
                set.step(1000 + 50 * i, Some(Kind::Lift), [255; 2], Some(z), false).unwrap().tremble
            }).count() as u64
        };
        for far in [0.0, 0.28] {
            let all = [0.9, 0.5, 0.3, 0.1].map(|stamina| tremble(far, stamina));
            assert!(all.is_sorted() && all[0] <= 1050 && all[1] >= 1000 && all[3] >= 5800, "{far}: {all:?}");
        }
        // Under 10% they give way on the way up: some jerks, shaking between them, none at the top.
        let gives = |stamina: f32| -> Vec<u8> {
            let mut set = Set::NEW;
            (set.kind, set.far, set.reps, set.stamina) = (Some(Kind::Lift), 0.28, 2, stamina);
            (0..100u64).map(|i| {
                let z = 0.28 * (i as f32 / 60.0).min(1.0);
                set.step(1000 + 20 * i, Some(Kind::Lift), [255; 2], Some(z), false).unwrap().gives_way
            }).collect()
        };
        assert!(gives(0.1).iter().all(|&g| g == 0));
        let all = gives(0.05);
        assert_eq!(all.windows(2).filter(|w| w[0] == 1 && w[1] == 2).count(), 2, "{all:?}");
        assert!(all[..55].iter().all(|&g| g > 0) && all[60..].iter().all(|&g| g == 0));
        // Let down slowly, spent: until the triggers are free, then it is ready again.
        let mut set = Set::NEW;
        (set.kind, set.stamina) = (Some(Kind::Lift), 0.2);
        let way = [(0, 0), (500, 255), (2000, 255), (2100, 150), (2600, 80), (2700, 0), (2900, 0)]
            .map(|(at, pull)| set.step(1000 + at, Some(Kind::Lift), [pull; 2], None, false).unwrap().tremble);
        assert_eq!(way, [false, true, true, true, true, false, false]);
    }

    #[test]
    fn only_a_loss_of_health_hurts() {
        let health = AtomicU32::new(0);
        assert_eq!([200, 200, 180, 180, 190, 150].map(|now| hurt(&health, now)), [false, false, true, false, false, true]);
    }

    #[test]
    fn a_lift_never_takes_all_there_is() {
        let at = |kind, level| match growing(Lifting { kind, level, height: 0, struggle: false, tremble: false, gives_way: 0 }) {
            Trigger::MultiFeedback(z) => z,
            _ => unreachable!(),
        };
        for kind in [Kind::Lift, Kind::Press, Kind::Kettlebell] {
            for level in 0..HARDEST {
                assert!(at(kind, level).iter().zip(at(kind, level + 1)).all(|(a, b)| *a <= b));
            }
        }
        assert_eq!((at(Kind::Lift, 0), at(Kind::Press, HARDEST)), (LIFT, PRESS));
        assert_eq!(at(Kind::Lift, HARDEST), [4, 4, 5, 7, 5, 4, 4, 4, 4, 4]);
        assert_eq!(at(Kind::Press, 0), [4, 4, 4, 4, 3, 3, 2, 2, 1, 1]);
    }
}
