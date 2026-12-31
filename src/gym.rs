//! Trigger effects for exercises in the gym, where L2 and R2 are pressed together for each repetition. The module also
//! reports weights that come down to the haptics (haptics/weights.rs).
//!
//! The title plays the same light trigger effect for every exercise (a strong one for the shoulder press, none for
//! kettlebells), regardless of the load, and does not expose the load. It is derived from the speed at which the
//! player's hand moves up. Measured on the bench: the middle of a lift takes 0.34 to 0.49 s with a load of 60, and
//! 0.72, 0.91 and 1.14 s with 140. It also takes longer as the stamina decreases. The resistance of a repetition
//! therefore follows the duration of the previous one.
//!
//! The QTE (cross pressed repeatedly for a weight that is too heavy) is detected in the same way: the weight rises
//! slowly, whether or not cross is pressed. The title provides no other indication of it.
//!
//! A kettlebell is heavy at the bottom, lighter on its way up and light at the top, depending on the height of the
//! hand. The resistance never disappears, because the game counts a press even at the very top. The title gives no sign
//! of a kettlebell before the first press: its tasks are also active on a treadmill, on a bike and in a minigame with a
//! wrench. The title's triggers therefore remain unchanged until the hand has swung.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::ammo::PLAYER_PED_ID;
use crate::haptics::weights::{Gear, HEAVIEST, Landing, Phase, State};
use crate::trigger::Trigger;
use crate::vh::Api;

/// The title's two trigger effects for exercises: resistance of each of the ten zones (0 to 8).
pub(crate) const LIFT: [u8; 10] = [1, 1, 2, 4, 2, 1, 1, 1, 1, 1];
pub(crate) const PRESS: [u8; 10] = [8, 8, 8, 8, 6, 6, 4, 4, 2, 2];

/// Effect of a kettlebell at the bottom.
const SWING: [u8; 10] = [2, 2, 3, 6, 3, 2, 2, 2, 2, 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Lift,
    Press,
    Kettlebell,
}

/// The current set, and how hard it has become (0 to [`HARDEST`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Lifting {
    pub kind: Kind,
    pub level: u8,
    /// Position of a kettlebell: 0 at the bottom or unknown, 1 on its way, 2 at the top.
    pub height: u8,
    /// The weight is too heavy (a lift that takes too long, or the QTE), and cross is not being pressed.
    pub struggle: bool,
    /// The arms tremble: the weight or the bar has been held for long, or the stamina is low.
    pub tremble: bool,
    /// Stamina exhausted on the way up: 1 stronger shaking, 2 a jerk; 0 otherwise.
    pub gives_way: u8,
}

/// Hand height above its lowest point (m) at which the kettlebell counts as on its way, and as at the top. Measured: a
/// swing raises it by 1.4 m, and a press with good timing occurs at 0.2 m.
const ON_ITS_WAY: f32 = 0.45;
const TOP: f32 = 0.90;
/// Minimum hand travel (m) that identifies a kettlebell swing, whether the title plays the effect of a weight or none.
/// Measured: 1.07 to 1.31 m for swings, at most 0.64 m for weights.
const SWINGS: f32 = 0.90;

pub(crate) const HARDEST: u8 = 12;

/// Resistance at this level. Never the controller's maximum for a lift, so that a set can always be completed.
pub(crate) fn growing(set: Lifting) -> Trigger {
    let level = set.level.min(HARDEST);
    Trigger::MultiFeedback(match set.kind {
        // From half the strength of the title's effect up to its full strength.
        Kind::Press => PRESS.map(|z| (z * (HARDEST + level)).div_ceil(2 * HARDEST)),
        // The lowest strength over the whole travel is far too strong; in a single zone only, the
        // resistance ends behind that zone, which produces a click.
        Kind::Kettlebell if set.height == 2 => [0, 0, 0, 0, 0, 1, 1, 1, 1, 1],
        Kind::Kettlebell if set.height == 0 => SWING.map(|z| (z + level / 4).min(7)),
        _ => LIFT.map(|z| z + level / 4),
    })
}

/// How far the hand rose (m) in the last `ms` milliseconds before `at`; `None` if the stored heights do not reach back
/// that far.
fn rose(way: &[(u64, f32)], at: u64, ms: u64) -> Option<f32> {
    let &(_, now) = way.last()?;
    let then = way.iter().rev().find(|&&(t, _)| at.wrapping_sub(t) >= ms)?.1;
    Some(now - then)
}

fn span(way: &[(u64, f32)]) -> [f32; 2] {
    way.iter().fold([f32::MAX, f32::MIN], |[l, h], &(_, z)| [l.min(z), h.max(z)])
}

/// Level of a weight whose middle 70% of a lift of `moved` metres took `ms`.
fn by_pace(moved: f32, ms: u64) -> f32 {
    let per_metre = ms as f32 / (0.7 * moved);
    ((per_metre - 1000.0) / 200.0).clamp(0.0, 12.0)
}

/// Travel of the hand (m), and the duration of the middle 70% of it (ms).
fn travel(way: &[(u64, f32)]) -> (f32, u64) {
    let [low, high] = span(way);
    let size = high - low;
    if way.is_empty() || size < 0.05 {
        return (0.0, 0);
    }
    let inside = |z: f32| (0.15..=0.85).contains(&((z - low) / size));
    // Only the first pass: later samples belong to holding the weight.
    let Some(from) = way.iter().position(|&(_, z)| inside(z)) else { return (size, 0) };
    let to = way[from..].iter().position(|&(_, z)| !inside(z)).map_or(way.len() - 1, |n| from + n);
    (size, way[to].0 - way[from].0)
}

/// Time (ms) from the start of the movement (5 cm up) to 85% of the lift height, first pass only; `None` below 0.2 m.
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

/// Minimum share of the lift height that the hand covers in its first 250 ms from 2 cm up in a lifted repetition.
/// Measured for a lift height of 0.63 m: 28 to 44 cm in lifted repetitions, 14 cm in two slower ones (with the stamina
/// decreasing as in a lifted repetition, not three times as fast, as in the QTE), and 3 to 7.5 cm in QTEs.
const STARTS: f32 = 0.16;

/// Detection of the QTE where the lift height is unknown: a start shorter than this (m), with the stamina decreasing at
/// least this fast (share per second).
const BLIND: f32 = 0.10;
const DRAINING: f32 = 0.05;

/// Climb time of a lifted repetition on the bench (ms; measured: 280 to 310), and the minimum accepted as the quickest
/// climb of a set.
const BENCH: u64 = 300;
const QUICKEST: u64 = 250;

/// Worst-case progress (share of the lift height) of a lifted repetition `ms` after it began to move:
/// that of one 2.5 times as slow as `climb`, linear from 8% (5 cm of 0.63 m) on; at most 85%.
fn due(ms: u64, climb: u64) -> f32 {
    (0.08 + 0.77 * ms as f32 / (2.5 * climb as f32)).min(0.85)
}

/// A weight counts as dropped when it descends at this speed (m/s) or faster and the triggers are released within this
/// time (ms). Measured: 2.4 to 3.0 m/s when dropped in squats, where this costs no health; 1.1 to 1.5 m/s, at most 2.2
/// m/s, when lowered slowly.
const DROPPED: f32 = 2.3;
const LET_GO: u64 = 300;

/// Speed (m/s) from which on a weight counts as dropped from this height (m; 0: unknown): 70% of a free fall, at most
/// [`DROPPED`]. Hip thrusts descend by 0.28 m only: at 1.7 to 2.4 m/s when released at once, at 0.7 to 1.1 m/s when
/// lowered.
fn dropped_at(high: f32) -> f32 {
    if high < 0.2 { DROPPED } else { (0.70 * (2.0 * 9.81 * high).sqrt()).min(DROPPED) }
}
/// A weight that has been on its way up for this long (ms), but for less than 4 s, counts as too heavy, whether or not
/// cross is pressed. On the bench, 60 is up after at most 700 ms, 140 after 1000 ms and more.
const TOO_LONG: u64 = 650;
/// Time (ms) until the arms begin to tremble while hanging from a bar or holding a weight up, depending on the
/// remaining stamina (of 1): 5 s at 70% or more, immediately at 10%. Measured in pull-ups: the stamina decreases from
/// 81 to 48, 22 and 0%, in about 6 s each.
fn holds(stamina: f32) -> u64 {
    (((stamina - 0.1) / 0.6).clamp(0.0, 1.0) * 5000.0) as u64
}
/// With a weight up, the tremble begins sooner: after 1 s at half the stamina (intended for hip thrusts).
fn holds_up(stamina: f32) -> u64 {
    let s = if stamina >= 0.5 { 1.0 + (stamina - 0.5) / 0.2 * 4.0 } else { (stamina - 0.1) / 0.4 };
    (s.clamp(0.0, 5.0) * 1000.0) as u64
}
/// At this stamina (of 1) and below, the arms also tremble on the way up and down.
const SPENT: f32 = 0.25;
/// Below this stamina the arms give way on the way up, for at most this time (ms).
const NOTHING: f32 = 0.10;
const WAY_UP: u64 = 2500;

/// A jerk of 120 ms about every half second, at uneven intervals. `t`: time since the pull (ms).
fn jerks(t: u64) -> bool {
    [150, 600, 1220].iter().any(|from| (*from..from + 120).contains(&(t % 1600)))
}
/// Cross counts as being pressed repeatedly for this long (ms) after each press: in the QTE, the presses follow each
/// other more closely than this.
const MASHING: u64 = 400;
/// A hand that has not moved for this long (ms) has reached its end position.
const STILL: u64 = 700;

/// The descent of a weight, for the jolt of the triggers.
#[derive(Clone, Copy)]
struct Down {
    since: u64,
    free: Option<u64>,
    last: Option<(u64, f32)>,
    fastest: f32,
    landed: bool,
    /// Speed from which on it counts as dropped (m/s).
    limit: f32,
}

impl Down {
    /// Returns true once, when a dropped weight lands.
    fn step(&mut self, at: u64, pulls: [u8; 2], hand: Option<f32>) -> bool {
        if self.free.is_none() && pulls.iter().all(|&p| p < 40) {
            self.free = Some(at);
        }
        let Some(z) = hand else { return false };
        match self.last {
            // Measured over at least 40 ms, because the position of the hand changes only once per game frame.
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

/// Shortest descent (m) and lowest speed (m/s) that count as lowering a weight.
const DESCENT: f32 = 0.08;
const DESCENDS: f32 = 0.30;
/// The weight is down once its speed is below this share of the highest: after a fast descent (over 2 m/s), and after a
/// slow one.
const STOPPED: [f32; 2] = [0.40, 0.25];
/// Where the height at which the lift began is known, a weight counts as down only within this share of the descent
/// above it: it may pause on its way.
const LEFT: f32 = 0.25;
/// Share of the measured speed that counts in a shoulder press: its descent is fast in the title's animation without
/// being a drop.
const PRESSED: f32 = 0.6;
/// Hand height relative to the player's centre (m) below which the weight lies on the floor.
const FLOOR: f32 = -0.30;
/// Hand height (m) above the point where a kettlebell was picked up within which it counts as put down. The lowest
/// point of a swing is 0.2 to 0.34 m above it.
const PUT_DOWN: f32 = 0.07;
/// Time between two samples: closer ones are too noisy for a speed, more distant ones do not provide it.
const SAMPLES: [Duration; 2] = [Duration::from_millis(24), Duration::from_millis(200)];

/// The descent of a weight after the triggers were released, sampled once per game frame, for the haptics
/// (haptics/weights.rs).
#[derive(Clone, Copy)]
struct Descent {
    /// Time and height (m) of the previous sample.
    last: Option<(Instant, f32)>,
    /// Highest point (m) and highest downward speed (m/s) so far.
    from: f32,
    fastest: f32,
    /// The previous sample was below the limit as well.
    slowed: bool,
    /// Height at which the lift began (m), where it was at least 0.2 m high.
    home: Option<f32>,
}

impl Descent {
    const NEW: Self = Self { last: None, from: f32::MIN, fastest: 0.0, slowed: false, home: None };

    /// The next sample. Returns the highest speed once the weight has come down.
    fn step(&mut self, at: Instant, z: f32) -> Option<f32> {
        let since = self.last.map(|(then, was)| (at.saturating_duration_since(then), was));
        let (since, was) = match since {
            Some((since, _)) if since < SAMPLES[0] => return None,
            Some(last) if last.0 < SAMPLES[1] => last,
            _ => {
                *self = Self { last: Some((at, z)), from: z, home: self.home, ..Self::NEW };
                return None;
            }
        };
        self.last = Some((at, z));
        let speed = (was - z) / since.as_secs_f32();
        (self.from, self.fastest) = (self.from.max(z), self.fastest.max(speed));
        let slow = self.fastest < 2.0;
        let stops = speed < STOPPED[usize::from(slow)] * self.fastest;
        // A slow descent may pause for a moment.
        let stopped = stops && (!slow || std::mem::replace(&mut self.slowed, stops));
        self.slowed = stops;
        let near = self.home.is_none_or(|home| z - home <= LEFT * (self.from - home));
        (self.from - z >= DESCENT && self.fastest >= DESCENDS && stopped && near).then_some(self.fastest)
    }
}

/// A bar that is put down after the last repetition of a shoulder press. By then the title has ended its trigger effect and
/// mostly plays no sound, so the hand is followed until its first deep descent ends, but not for longer than [`AWAY`].
struct Away {
    began: Instant,
    load: u8,
    descent: Descent,
    /// Diagnostic builds: height of the hand (cm) at each sample.
    path: Vec<i16>,
}
const AWAY: Duration = Duration::from_secs(5);
/// Shortest descent (m) and lowest speed (m/s) of it.
const PUTS: [f32; 2] = [0.25, 0.50];
static PUT_AWAY: Mutex<Option<Away>> = Mutex::new(None);

impl Away {
    fn new(began: Instant, load: u8) -> Self {
        Self { began, load, descent: Descent::NEW, path: Vec::new() }
    }

    /// The next height of the hand (m). Some: the bar has been put down.
    fn sample(&mut self, at: Instant, z: f32) -> Option<Landing> {
        if self.path.len() < 200 {
            self.path.push((z * 100.0) as i16);
        }
        let speed = self.descent.step(at, z)?;
        let deep = self.descent.from - z >= PUTS[0] && speed >= PUTS[1];
        if !deep {
            return None;
        }
        Some(Landing { speed, floor: z < FLOOR, away: true })
    }

    fn tell(&self, why: &str) {
        if crate::haptics::measure::ON {
            tracing::info!("gym: the bar after the set: {why} after {} ms; the hand (cm): {:?}", self.began.elapsed().as_millis(), self.path);
        }
    }
}

struct Set {
    kind: Option<Kind>,
    /// The bar is being put away after this set (see [`Away`]).
    away: bool,
    /// Time of the last step with an exercise in progress (ms).
    last: u64,
    /// Time since which both triggers are pressed.
    since: Option<u64>,
    reps: u32,
    quickest: u64,
    level: u8,
    height: u8,
    /// Presses of cross while both triggers are held, and the number of repetitions of this set with at least two of
    /// them.
    pushes: u32,
    struggled: u32,
    /// The descent: its start, the time at which the triggers were released, the previous height and the highest speed
    /// (m/s).
    down: Option<Down>,
    /// A dropped weight has landed; cleared once it has been reported.
    dropped: bool,
    /// Remaining stamina (of 1), and the time since which the weight is at the top.
    stamina: f32,
    top: Option<u64>,
    /// Time since which the weight has been moving in this repetition.
    moves: Option<u64>,
    /// Time and height of the hand's last movement (ms, m).
    rests: (u64, f32),
    /// Height of the hand over time while the triggers are held (ms, m).
    way: Vec<(u64, f32)>,
    /// Lift height of a repetition in this set (m; 0: unknown).
    far: f32,
    /// The weight is moved with the feet (leg extensions).
    feet: bool,
    /// The movement of the hand is that of a kettlebell, whether the title plays the effect of a weight or none.
    bell: bool,
    /// Lowest and highest position of hand and foot in this repetition (m).
    limbs: [[f32; 2]; 2],
    /// The lift height is that of the first repetition, which may include getting into position.
    rough: bool,
    /// Lowest height of the hand in this set (m).
    lowest: f32,
    cross: bool,
    /// The QTE: both triggers shake for it now; it has occurred in this repetition.
    qte: bool,
    had_qte: bool,
    /// Whether both triggers shake at present; used to write only changes to the log file.
    shaking: bool,
    /// Time of the last press of cross (ms; 0: none yet).
    pressed_at: u64,
    /// Time and height at which the hand began to move in this repetition (ms, m; 2 cm up), and whether its first 250
    /// ms have been evaluated.
    starts: Option<(u64, f32)>,
    started: bool,
    /// The QTE was detected without a known lift height (that of the previous repetition was below 0.2 m): the top is
    /// where the hand stops.
    blind: bool,
    /// At the top, where the lift height is not known. Remains set until the triggers are released; otherwise small
    /// movements of the hand at the top would trigger the shake again.
    topped: bool,
    /// The quickest climb (ms; 0: none yet) of a lifted repetition in this set: the reference for
    /// detecting the QTE.
    lifted: u64,
    /// Stamina over time while the triggers are held (ms, of 1): its rate indicates the QTE where the lift height is
    /// unknown.
    breath: Vec<(u64, f32)>,
    /// For the haptics: both triggers were pressed in this set; the current descent; height of the hand (m) at which a
    /// kettlebell was picked up.
    grasped: bool,
    descent: Option<Descent>,
    floor: Option<f32>,
}

impl Set {
    const NEW: Self = Self { kind: None, away: false, last: 0, since: None, reps: 0, quickest: u64::MAX, level: 0, height: 0, pushes: 0, struggled: 0, down: None, dropped: false, stamina: 1.0, top: None, moves: None, rests: (0, f32::NAN), way: Vec::new(), far: 0.0, feet: false, bell: false, limbs: [[f32::MAX, f32::MIN]; 2], rough: false, lowest: f32::MAX, cross: false, qte: false, had_qte: false, shaking: false, pressed_at: 0, starts: None, started: false, blind: false, topped: false, lifted: 0, breath: Vec::new(), grasped: false, descent: None, floor: None };

    /// The height of `[hand, foot]` that follows the weight.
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

    /// After a repetition: selects the feet if only they have moved. Returns the travel of hand and foot (m).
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

    /// State of the exercise for the haptics. None: no weight in use; a treadmill or a bike never has both triggers
    /// pressed.
    fn state(&self) -> Option<State> {
        let kettlebell = self.kind? == Kind::Kettlebell;
        if kettlebell && !self.grasped {
            return None;
        }
        let phase = match self.since {
            _ if !self.grasped => Phase::Ready,
            Some(_) if self.reps == 0 => Phase::First,
            Some(_) => Phase::Lift,
            None => Phase::Released,
        };
        let gear = if kettlebell { Gear::Kettlebell } else if self.feet { Gear::Stack } else { Gear::Bar };
        // A medium load where no pace was measured yet, and for kettlebells.
        let unknown = kettlebell || self.level == 0 && self.reps < 2;
        let speed = self.descent.map_or(0, |d| (d.fastest * 20.0) as u8);
        Some(State { gear, phase, load: if unknown { HEAVIEST / 2 } else { self.level }, speed })
    }

    /// Called once per game frame with the heights of hand and foot (m, relative to the player's centre). Returns a
    /// weight that has just come down.
    fn sample(&mut self, at: Instant, both: [Option<f32>; 2]) -> Option<Landing> {
        let z = both[usize::from(self.feet)]?;
        let speed = self.descent.as_mut()?.step(at, z)?;
        if self.kind == Some(Kind::Kettlebell) && self.floor.is_none_or(|floor| z - floor > PUT_DOWN) {
            return None;
        }
        self.descent = None;
        let speed = if self.kind == Some(Kind::Press) { PRESSED * speed } else { speed };
        Some(Landing { speed, floor: z < FLOOR, away: false })
    }

    fn step(&mut self, at: u64, kind: Option<Kind>, pulls: [u8; 2], hand: Option<f32>, cross: bool) -> Option<Lifting> {
        let Some(kind) = kind else {
            // The title's effect is interrupted for a moment at the start of a set.
            if let Some(down) = self.down.take() {
                down.tell();
            }
            // A descent from now on is not that of the weight.
            self.descent = None;
            if at.wrapping_sub(self.last) > 1500 {
                *self = Self::NEW;
            }
            return None;
        };
        // The title usually plays no effect for a kettlebell, but can play that of a weight.
        let kind = if self.bell && kind == Kind::Lift { Kind::Kettlebell } else { kind };
        if self.kind != Some(kind) {
            // Only the classification of the same equipment has changed.
            let grasped = self.bell && self.grasped;
            *self = Self { kind: Some(kind), bell: self.bell, lowest: self.lowest, grasped, floor: self.floor.filter(|_| grasped), ..Self::NEW };
        }
        self.last = at;
        let pressed = cross && !self.cross;
        self.cross = cross;
        if pressed {
            self.pressed_at = at;
        }
        if self.since.is_some() {
            if pressed {
                self.pushes += 1;
            }
            if pressed && self.pushes == 2 && kind != Kind::Kettlebell {
                // The level rises with each such repetition, regardless of the pace.
                self.struggled += 1;
                self.level = self.level.max((3 + 2 * self.struggled).min(HARDEST.into()) as u8);
            }
            if self.breath.len() < 4000 && self.breath.last().is_none_or(|&(_, s)| s != self.stamina) {
                self.breath.push((at, self.stamina));
            }
            if let Some(z) = hand && self.way.len() < 4000 {
                self.way.push((at, z));
                let [low, high] = span(&self.way);
                // Not a number before the first sample, which counts as a movement.
                if self.rests.1.is_nan() || (z - self.rests.1).abs() >= 0.015 {
                    self.rests = (at, z);
                }
                if self.moves.is_none() && high - low >= 0.05 {
                    self.moves = Some(at);
                }
                if self.starts.is_none() && z - low >= 0.02 {
                    self.starts = Some((at, z));
                }
                // Immediate detection of the QTE: the weight rises slowly from the start. The comparison further down
                // detects it up to 0.6 s later: the slower the rise, the later.
                if !self.started
                    && kind != Kind::Kettlebell
                    && let Some((from, z0)) = self.starts
                    && at.wrapping_sub(from) >= 250
                {
                    self.started = true;
                    let went = z - z0;
                    // Lift height unknown (first repetition of a set, or a previous one of less than 0.2 m): a slow
                    // start, and the stamina decreasing as in the QTE. Measured: by 9 to 11%/s, against 1.5 to 2.5%/s
                    // in a lifted repetition.
                    let before = self.breath.iter().rev().find(|b| b.0 <= from).map_or(self.stamina, |b| b.1);
                    let draining = (before - self.stamina) * 1000.0 / at.wrapping_sub(from).max(1) as f32;
                    let blind = self.far < 0.2 && went < BLIND && draining >= DRAINING;
                    if (self.far >= 0.2 && went < STARTS * self.far || blind) && !self.qte {
                        self.blind = self.far < 0.2;
                        (self.qte, self.had_qte) = (true, true);
                        static TOLD: AtomicU32 = AtomicU32::new(0);
                        if TOLD.fetch_add(1, Relaxed) < 60 {
                            tracing::info!(
                                "gym: the QTE: {:.1} cm in its first 250 ms, one that is lifted {:.1} at least: both triggers shake",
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
                if !self.grasped {
                    self.floor = hand.filter(|z| *z - self.lowest < PUT_DOWN);
                }
                (self.grasped, self.descent) = (true, None);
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
                let [low, high] = span(&self.way);
                self.descent = Some(Descent { home: (high - low >= 0.2).then_some(low), ..Descent::NEW });
                self.down = (kind != Kind::Kettlebell).then_some(Down { since: at, free: None, last: None, fastest: 0.0, landed: false, limit: DROPPED });
                let took = at.wrapping_sub(since);
                let (moved, ms) = travel(&self.way);
                if kind != Kind::Press && moved >= SWINGS {
                    self.bell = true;
                    self.lowest = self.lowest.min(span(&self.way)[0]);
                }
                // A shorter press is not a repetition.
                if took >= 400 {
                    self.reps += 1;
                    self.quickest = self.quickest.min(took);
                    let slower = (took - self.quickest) as f32 / self.quickest as f32;
                    // Up and held, or released on the way up? Only a complete repetition provides the lift height and
                    // the pace: with the height of one released at 0.25 m, the next one would count as up at 23 cm.
                    let high = span(&self.way)[1];
                    let topped = self.way.iter().find(|&&(_, z)| z >= high - 0.015).map_or(at, |&(t, _)| t);
                    let whole = moved >= 0.93 * self.far || at.wrapping_sub(topped) >= 150;
                    // The most recent complete repetition counts: the first one may include getting into position (hip
                    // thrusts: 0.34 m, then 0.28 m).
                    if moved >= 0.2 && whole || self.far == 0.0 {
                        self.far = moved;
                        self.rough = self.reps == 1;
                    }
                    let level = match kind {
                        // How long a kettlebell is held depends on timing, not on strength.
                        Kind::Kettlebell => (self.reps as f32 * 0.5).min(8.0),
                        _ if moved >= 0.2 => by_pace(moved, ms),
                        // The hand provides no information (the first repetition may only take the bar).
                        _ => (self.reps as f32 * 0.25).min(2.0) + (slower * 8.0).min(5.0),
                    };
                    // A single quick repetition does not lower the level.
                    let level = (level as u8).min(HARDEST);
                    // Exception: the pace of the first repetition is imprecise as well and is replaced by that of the
                    // second one.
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
            // At the top: as high as in the previous repetitions.
            let [low, high] = span(&self.way);
            let gone = if self.far > 0.0 { (high - low) / self.far } else { 0.0 };
            // Or most of the lift height reached, with the hand at rest.
            let up = if self.blind {
                self.topped |= high - low >= 0.15 && at.wrapping_sub(self.rests.0) >= 250;
                self.topped
            } else {
                gone >= 0.93 || gone >= 0.75 && at.wrapping_sub(self.rests.0) >= STILL
            };
            let slow = self.far > 0.0 && !self.rough && self.moves.is_some_and(|m| (TOO_LONG..4000).contains(&at.wrapping_sub(m)));
            // Cross pressed twice: the title's QTE for a weight that is too heavy.
            let pushed = self.pushes >= 2;
            // Cross pressed now or recently: the player assists the lift, and nothing shakes
            // (in the QTE, shaking is active only while cross is not pressed).
            let mashing = self.cross || self.pressed_at != 0 && at.wrapping_sub(self.pressed_at) < MASHING;
            // The QTE, whether or not cross is pressed: the weight rises slowly from the start, and from halfway or
            // earlier the title prompts for cross until it is up. Measured: 200 ms after the start of the movement,
            // QTEs have covered 14 to 19% of the lift height and lifted repetitions 44 to 71%; the middle 70% of it
            // takes 0.72 to 0.94 s against 0.25 to 0.36 s. Criterion: still on its way, and behind the position of a
            // repetition 2.5 times as slow as the quickest of this set (that of the bench if none yet). Reduced by a
            // fifth where the lift height is that of the first repetition, which may be a quarter too large (hip
            // thrusts: 0.34 m, then 0.28 m). Not applied to the first repetition, which has no reference. Both shake
            // until the weight is up, released or stationary, but not while cross is pressed.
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
                        "gym: the QTE: {:.0}% of the way {after} ms after it began to move, one that is lifted {:.0}% at least: both triggers shake",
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
            // Not while the triggers are released: the next pull needs its resistance.
            let down = self.down.is_some_and(|d| d.free.is_none() && at.wrapping_sub(d.since) < 3000);
            let spent = self.stamina <= SPENT && (self.since.is_some() || down);
            let tremble = long || spent;
            let lifts = self.since.map(|since| at.wrapping_sub(since)).filter(|&t| t < WAY_UP && !up && self.stamina < NOTHING);
            let gives_way = lifts.map_or(0, |t| 1 + u8::from(jerks(t)));
            return Some(Lifting { kind, level: self.level, height: 0, struggle, tremble, gives_way });
        }
        self.lowest = self.lowest.min(hand.unwrap_or(f32::MAX));
        // The resistance does not change while the triggers are held.
        if self.since.is_none() {
            self.height = hand.map_or(0, |z| u8::from(z - self.lowest > ON_ITS_WAY) + u8::from(z - self.lowest > TOP));
            // Where the position of the hand is unknown, a press of both triggers is sufficient.
            self.bell |= self.grasped && hand.is_none();
        }
        self.bell.then_some(Lifting { kind, level: self.level, height: self.height, struggle: false, tremble: false, gives_way: 0 })
    }
}

/// The current set: stepped on the sending thread, sampled on the script thread.
static SET: Mutex<Set> = Mutex::new(Set::NEW);

/// Time at which the title last reported an exercise of the player (ms; 0: never).
static EXERCISE: AtomicU64 = AtomicU64::new(0);

/// Whether an exercise is in progress, or was until less than 400 ms ago.
pub(crate) fn busy() -> bool {
    let before = EXERCISE.load(Relaxed).max(LIFTING.load(Relaxed));
    before != 0 && unsafe { GetTickCount64() }.wrapping_sub(before) < 400
}

/// Starts or ends an exercise for the tests of other modules.
#[cfg(test)]
pub(crate) fn pretend(busy: bool) {
    EXERCISE.store(if busy { unsafe { GetTickCount64() } } else { 0 }, Relaxed);
}

/// Height of the right hand above the player's centre (m, as bits; not a number: unknown).
static HAND: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
/// The same for the right foot.
static FOOT: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// Time of the last jolt: a weight was dropped, or it has reduced the player's health (ms; 0: never).
static HIT: AtomicU64 = AtomicU64::new(0);
/// Duration of the jolt (ms). On a leg machine, 110 and 200 ms are not perceptible.
const HIT_FOR: u64 = 450;

/// Whether the jolt is active.
pub(crate) fn hit() -> bool {
    let at = HIT.load(Relaxed);
    at != 0 && unsafe { GetTickCount64() }.wrapping_sub(at) < HIT_FOR
}

/// Whether a dropped weight causes a jolt. Not in a shoulder press, whose descent is always fast: like hip thrusts it
/// runs without the tasks, but with a lift height of 0.51 m instead of 0.28 m. For leg machines (moved with the feet)
/// only if configured.
fn drop_jolts(tasks: bool, far: f32, feet: bool, legs: bool) -> bool {
    if feet { legs } else { tasks || far < 0.4 }
}

/// Stores the player's health during an exercise and returns whether it has decreased.
fn hurt(was: &AtomicU32, now: u32) -> bool {
    let before = was.swap(now, Relaxed);
    before != 0 && now < before
}

/// Remaining stamina (of 1, as bits; not a number: unknown).
static STAMINA: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());

/// Time at which the title last requested the trigger effect of a weight (ms; 0: never). Some machines run without the
/// tasks (a shoulder press), or have them only part of the time.
static LIFTING: AtomicU64 = AtomicU64::new(0);

/// The current set, derived from the title's effects and the positions of L2 and R2.
pub(crate) fn now(titles: [Option<Trigger>; 2], in_vehicle: bool, pulls: [u8; 2]) -> Option<Lifting> {
    let at = unsafe { GetTickCount64() };
    let is = |zones| titles == [Some(Trigger::MultiFeedback(zones)); 2];
    let idle = titles.iter().all(|t| matches!(t, None | Some(Trigger::Off)));
    let kind = if in_vehicle {
        None
    } else if is(LIFT) {
        Some(Kind::Lift)
    } else if is(PRESS) {
        Some(Kind::Press)
    } else if idle && at.wrapping_sub(EXERCISE.load(Relaxed)) < 400 && !crate::stage::at_the_sink() {
        Some(Kind::Kettlebell)
    } else {
        None
    };
    if matches!(kind, Some(Kind::Lift | Kind::Press)) {
        LIFTING.store(at, Relaxed);
    }
    let mut set = SET.lock().unwrap_or_else(|e| e.into_inner());
    let (was, swung) = (set.kind, set.bell);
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
        // Only one jolt if the drop has reduced the health as well.
        if jolts && at.wrapping_sub(HIT.load(Relaxed)) > 1000 {
            HIT.store(at, Relaxed);
        }
        tracing::info!("gym: dropped, jolt: {jolts} (tasks: {tasks})");
    }
    if set.kind != was {
        match set.kind {
            Some(Kind::Kettlebell) if !set.bell => tracing::info!("gym: an exercise for which the title has no trigger effect"),
            Some(kind) => tracing::info!("gym: {kind:?}"),
            None => tracing::info!("gym: the set is over"),
        }
    }
    if set.bell && !swung {
        tracing::info!("gym: the hand has swung: a kettlebell");
    }
    let mut away = PUT_AWAY.lock().unwrap_or_else(|e| e.into_inner());
    if kind.is_some() {
        (set.away, *away) = (false, None);
    } else if set.kind == Some(Kind::Press) && !set.feet && set.reps > 0 && !std::mem::replace(&mut set.away, true) {
        *away = Some(Away::new(Instant::now(), set.level));
    }
    let puts = away.as_ref().map(|a| State { gear: Gear::Bar, phase: Phase::Released, load: a.load, speed: 0 });
    drop(away);
    crate::haptics::weights::state(puts.or_else(|| set.state()));
    lifting
}

/// Called by the script in each frame. Both tasks are active during an exercise, on a treadmill and on a bike included,
/// and in a minigame with a wrench.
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
    let away = PUT_AWAY.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    let going_on = away || before != 0 && at.wrapping_sub(before) < 400;
    if !going_on {
        HAND.store(f32::NAN.to_bits(), Relaxed);
        FOOT.store(f32::NAN.to_bits(), Relaxed);
    }
    // A dropped bar ends the exercise: the health is monitored for a little longer.
    static HEALTH: AtomicU32 = AtomicU32::new(0);
    let watched = before != 0 && at.wrapping_sub(before) < 3000;
    if !watched {
        HEALTH.store(0, Relaxed);
        STAMINA.store(f32::NAN.to_bits(), Relaxed);
    }
    let look = FRAME.fetch_add(1, Relaxed) % 6 == 0;
    if !(look || watched || away) || ![PLAYER_PED_ID, TASK_ACTIVE].iter().all(|&id| api.has(id)) {
        return;
    }
    let [a, b] = api.ask(PLAYER_PED_ID, &[]);
    if [a, b] == [0; 2] {
        return;
    }
    if look && [163, 141].iter().all(|&task| api.ask(TASK_ACTIVE, &[a, b, task])[0] & 0xFF != 0) {
        EXERCISE.store(at, Relaxed);
    }
    // Queried once per exercise.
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
        // A vector is returned as x and y in the first cell and z in the second.
        let z = |cells: [u64; 2]| f32::from_bits(cells[1] as u32);
        let middle = z(api.ask(COORDS, &[a, b, 1]));
        let above = |tag: u64| {
            let z = z(api.ask(BONE_COORDS, &[a, b, tag, 0, 0])) - middle;
            if z.abs() < 2.5 { z } else { f32::NAN }.to_bits()
        };
        let both = [above(RIGHT_HAND), if FOOT_KNOWN.load(Relaxed) { above(RIGHT_FOOT) } else { f32::NAN.to_bits() }];
        HAND.store(both[0], Relaxed);
        FOOT.store(both[1], Relaxed);
        let both = both.map(|z| Some(f32::from_bits(z)).filter(|z| z.is_finite()));
        if let Some(landing) = SET.lock().unwrap_or_else(|e| e.into_inner()).sample(Instant::now(), both) {
            crate::haptics::weights::lands(landing);
        }
        let mut away = PUT_AWAY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(of) = away.as_mut() {
            let landing = both[0].and_then(|z| of.sample(Instant::now(), z));
            if let Some(landing) = landing {
                crate::haptics::weights::lands(landing);
            }
            if landing.is_some() || of.began.elapsed() > AWAY {
                of.tell(if landing.is_some() { "put down" } else { "nothing found" });
                *away = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Levels after each repetition of a set with these durations (s).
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

    /// After the set the hand rises a little, lowers the bar deeply and stops: that is one landing. A hand that hangs or moves
    /// slowly gives none.
    #[test]
    fn a_bar_that_is_put_away_lands_once() {
        let run = |height: &dyn Fn(f32) -> f32, fps: u64| {
            let began = Instant::now();
            let mut away = Away::new(began, 2);
            (0..4 * fps).filter_map(|n| { let ms = n * 1000 / fps; away.sample(began + Duration::from_millis(ms), height(ms as f32 / 1000.0)) }).collect::<Vec<_>>()
        };
        // Down by 0.8 m within 0.6 s, after 0.8 s.
        let puts = |t: f32| 0.35 + 0.05 * (t / 0.8).min(1.0) - 0.8 * { let x = ((t - 0.8) / 0.6).clamp(0.0, 1.0); x * x * (3.0 - 2.0 * x) };
        for fps in [27, 40, 60] {
            let all = run(&puts, fps);
            assert!(!all.is_empty() && all[0].away && all[0].floor && (1.4..2.2).contains(&all[0].speed), "{fps}: {all:?}");
        }
        assert!(run(&|t| 0.3 + 0.02 * (3.0 * t).sin(), 40).is_empty());
        assert!(run(&|t| 0.4 - 0.12 * t, 40).is_empty());
    }

    #[test]
    fn measured_sets_get_harder() {
        let bench = levels(Kind::Lift, &[1.7, 1.8, 2.0, 2.1, 2.1, 3.1, 2.4, 3.5]);
        let legs = levels(Kind::Lift, &[1.7, 1.9, 1.8, 1.9, 1.8, 1.9, 1.9, 2.0, 2.1, 2.2, 2.2, 2.5]);
        let dips = levels(Kind::Lift, &[1.6, 1.3, 1.4, 1.3, 1.3, 1.3, 1.3, 1.3, 1.5, 1.2, 1.3, 1.4, 1.3]);
        let pullups = levels(Kind::Lift, &[1.6, 2.5, 3.2]);
        for set in [&bench, &legs, &dips, &pullups] {
            assert!(set.is_sorted() && set[0] == 0, "{set:?}");
        }
        assert!([&bench, &pullups].iter().all(|set| *set.last().unwrap() >= 5), "{bench:?} {pullups:?}");
        assert!((4..=8).contains(legs.last().unwrap()) && *dips.last().unwrap() <= 5, "{legs:?} {dips:?}");
        // A strong character with an empty bar: the title's own light effect until the end.
        let easy = levels(Kind::Lift, &[1.5; 25]);
        assert_eq!(growing(Lifting { kind: Kind::Lift, level: easy[24], height: 0, struggle: false, tremble: false, gives_way: 0 }), Trigger::MultiFeedback(LIFT));
        // Three repetitions that slow down quickly reach a higher level than the first three of a longer set.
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

    /// Without the position of the hand, a kettlebell is heavy from the first release on.
    #[test]
    fn a_kettlebell_is_heavy_after_the_first_press() {
        let bell = Some(Kind::Kettlebell);
        let mut set = Set::NEW;
        // Pulled as early as possible, all counted by the game: triggers released for 0.1 to 0.3 s.
        let heavy = [(0, 0), (900, 255), (2400, 0), (2510, 255), (4000, 0), (4300, 255), (5900, 0)]
            .map(|(at, pull)| set.step(1000 + at, bell, [pull; 2], None, false) == Some(Lifting { kind: Kind::Kettlebell, level: set.level, height: 0, struggle: false, tremble: false, gives_way: 0 }));
        assert_eq!((heavy, set.reps), ([false, false, true, true, true, true, true], 3));
    }

    /// The title's tasks are active and it has no trigger effect: its triggers remain unchanged on a treadmill and with
    /// a wrench. A kettlebell is identified by its first swing, after which its resistance follows the height of the
    /// hand.
    #[test]
    fn only_a_swing_identifies_a_kettlebell() {
        // `of`: pulls of both triggers, height of the hand (m) and cross at the time `t` (s). Returns the times at
        // which the resistance of a kettlebell is applied, with its height step, and the final state.
        let runs = |seconds: f32, of: &dyn Fn(f32) -> ([u8; 2], f32, bool)| {
            let (mut set, mut shown) = (Set::NEW, vec![]);
            for i in 0..(seconds * 60.0) as u64 {
                let t = i as f32 / 60.0;
                let (pulls, z, cross) = of(t);
                let limb = set.limb([Some(z), Some(-0.9)]);
                shown.extend(set.step(10_000 + i * 1000 / 60, Some(Kind::Kettlebell), pulls, limb, cross).map(|l| (t, l.height)));
            }
            (shown, set.state())
        };
        // The arms swing; cross is pressed repeatedly.
        let treadmill = |t: f32| ([0; 2], -0.1 + 0.2 * (t * 9.0).sin(), (t * 10.0) as u32 % 2 == 1);
        // R2 turns the wrench by a quarter; the player first gets down to it, which moves the hand by 1 m.
        let wrench = |t: f32| {
            let pull = if t > 2.0 && t % 1.5 < 0.9 { 255 } else { 0 };
            ([0, pull], if t < 1.0 { 0.4 - t } else { -0.6 + 0.3 * f32::from(pull) / 255.0 }, false)
        };
        // The same with both triggers, from the first turn on.
        let both = |t: f32| ([wrench(t).0[1]; 2], if t < 1.0 { -0.6 } else { wrench(t).1 }, false);
        for of in [&treadmill as &dyn Fn(f32) -> ([u8; 2], f32, bool), &wrench, &both] {
            assert_eq!(runs(20.0, of).0, []);
        }
        assert_eq!([runs(20.0, &treadmill).1, runs(20.0, &wrench).1], [None; 2]);
        // Both triggers from 2.2 to 3.6 s; the hand rises by 1.24 m, and is back at the bottom at 4.5 s.
        let bell = |t: f32| {
            let up = ((t - 2.3) / 1.0).clamp(0.0, 1.0) - ((t - 3.7) / 0.8).clamp(0.0, 1.0);
            ([if (2.2..3.6).contains(&t) { 255 } else { 0 }; 2], -0.6 + 1.24 * up, false)
        };
        let (shown, state) = runs(6.0, &bell);
        assert!((3.59..3.63).contains(&shown[0].0) && shown[0].1 == 2 && shown.last() == Some(&(359.0 / 60.0, 0)), "{:?} to {:?}", shown[0], shown.last());
        assert!(state.is_some_and(|s| s.gear == Gear::Kettlebell));
    }

    #[test]
    fn a_kettlebell_the_title_calls_a_weight_is_one() {
        let swing = |far: f32| {
            let mut set = Set::NEW;
            let (mut at, mut shown) = (1000, Vec::new());
            for _ in 0..4 {
                // Up in 0.8 s and held for a moment, then released: down by 20% of the travel every 50 ms (4.6 m/s for
                // 1.15 m).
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
        // Released at the top and pressed again there at once: as light as in any other case at the top.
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
            set.step(at, bell, [pull; 2], Some(z), false).map(|l| l.height)
        };
        assert_eq!([height(-0.67, 0), height(-0.67, 255), height(-0.66, 255), height(0.1, 255), height(0.7, 255)], [None; 5], "not identified before the first swing");
        assert_eq!([height(0.7, 150), height(0.6, 100), height(0.55, 255), height(-0.6, 255)], [Some(2); 4], "again at the top; held: as it was pressed");
        assert_eq!([height(0.7, 0), height(0.1, 0), height(0.0, 255)], [2, 1, 1].map(Some), "on its way down");
        assert_eq!([height(-0.2, 0), height(-0.48, 0), height(-0.48, 255)], [1, 0, 0].map(Some), "well timed");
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
        assert!(step(500, 255, false).struggle && !step(100, 0, false).struggle, "until the release");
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
        // Measured durations (ms) for a lift of 0.48 m: a load of 60, the last repetition with cross pressed; then a
        // load of 140.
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
        // A repetition that goes up without cross, then one with cross pressed twice and not again.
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
        // Speed of the descent (m/s), sampled every 50 ms, and the time at which the triggers are released.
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
        // Measured speeds of dropped and of slowly lowered weights: hip thrusts (0.28 m), squats (0.60 m), and a lift
        // of 0.48 m.
        let falls = |high: f32, speed: f32| speed >= dropped_at(high);
        assert!([2.32, 1.96, 2.41, 2.03, 1.84, 1.82, 1.75].iter().all(|&v| falls(0.28, v)) && !falls(0.28, 1.11));
        assert!(falls(0.60, 2.44) && !falls(0.60, 1.54) && falls(0.48, 3.44) && !falls(0.48, 0.67) && !falls(0.0, 2.2));
        assert_eq!([lands(2.6, 100), lands(3.5, 100), lands(1.5, 100), lands(2.17, 100), lands(2.6, 900)], [1, 1, 0, 0, 0]);
    }

    #[test]
    fn the_qte_shakes_without_cross_while_the_weight_creeps_up() {
        // Two measured sets: the QTE without cross, then with it, after one and after three lifted repetitions. The
        // cross input is omitted here, because the movement alone must identify the QTE.
        for set in [&[(LIFTED, 1.0), (QTE, 1.0), (QTE_CROSS, 1.0)][..], &SECOND.map(|w| (w, 1.0))] {
            let all = shaken(set);
            let qtes = all.len() - 2;
            assert!(all[..qtes].iter().all(|&s| s == (0, 0, false)), "{all:?}");
            assert!(all[qtes..].iter().all(|&(ms, from, qte)| qte && ms >= 700 && from <= 25), "{all:?}");
        }
    }

    #[test]
    fn the_qte_shakes_as_it_begins_to_creep() {
        // Two measured sets: every QTE is detected after the first 250 ms of its movement, however slowly the weight
        // rises; lifted repetitions, including the slower ones, are never detected as the QTE.
        let third = shaken(&THIRD.map(|w| (w, 1.0)));
        assert!(third[0] == (0, 0, false) && third[1..].iter().all(|&(ms, from, qte)| qte && ms >= 400 && from <= 12), "{third:?}");
        let fourth = shaken(&FOURTH.map(|w| (w, 1.0)));
        assert!(fourth.iter().zip([false, true, false, false, true]).all(|(&(ms, from, qte), was)| qte == was && (ms > 0) == was && from <= 20), "{fourth:?}");
    }

    #[test]
    fn after_a_short_first_one_the_qte_is_told_by_the_stamina() {
        // A measured set: the first repetition only 11 cm, then the QTE (stamina 10%/s). For comparison, the same
        // course at the stamina rate of a lifted repetition (2%/s).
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
        assert_eq!(run(&mut other, qte, 0.02), 0, "slow, but the stamina as in one that is lifted");
        // First repetition of a set: the QTE at maximum weight on the bench (9%/s), and a lifted one (2%/s).
        let first: &[i32] = &[0, 0, 0, 2, 5, 7, 11, 14, 19, 23, 27, 33, 37, 42, 47, 53, 56, 59, 63, 64, 63, 63, 63, 62];
        let shook = run(&mut { Set::NEW }, first, 0.09);
        assert!((1000..1800).contains(&shook), "{shook}");
        assert_eq!(run(&mut { Set::NEW }, LIFTED, 0.02), 0);
        assert_eq!(run(&mut { Set::NEW }, first, 0.02), 0, "getting into place");
    }

    #[test]
    fn mashing_cross_in_the_qte_silences_it_until_it_stops() {
        // The QTE with cross from `SECOND`: detected at 0.52 s, cross pressed at 0.8 and 0.95 s, for 40 ms each.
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
    fn a_set_that_is_lifted_does_not_shake_at_any_stamina() {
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
        // Noise of up to 1 cm in each frame, as possible in the title's hand position.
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

    /// Measured hand heights of a set, every 100 ms, in cm above the starting position.
    const LIFTED: &[i32] = &[0, 0, 0, 4, 26, 44, 54, 59, 62, 63, 62, 62, 62, 62];
    const QTE: &[i32] = &[0, 0, 0, 1, 3, 5, 9, 12, 19, 23, 31, 37, 42, 50, 54, 59, 62, 63, 63, 62, 62, 62];
    const QTE_CROSS: &[i32] = &[0, 0, 0, 3, 3, 5, 7, 9, 14, 17, 22, 30, 34, 41, 50, 56, 58, 61, 63, 63, 63, 63, 62];
    /// Two measured sets. THIRD: a lifted repetition and five QTEs. FOURTH: a lifted repetition, the QTE released at
    /// 0.25 m, two slower lifted repetitions, the QTE released again.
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

    /// A measured set: three lifted repetitions, the QTE without cross, then with it.
    const SECOND: [&[i32]; 5] = [
        &[0, 0, 0, 2, 25, 39, 52, 60, 62, 63, 63, 63, 63, 62, 62],
        &[0, 0, 2, 9, 21, 39, 47, 56, 60, 62, 63, 63, 62, 62],
        &[0, 0, 1, 9, 18, 37, 47, 55, 59, 62, 63, 63, 63, 62, 62, 62, 62, 62, 62, 62],
        &[0, 0, 0, 3, 4, 6, 8, 10, 15, 21, 26, 33, 38, 45, 52, 58, 62, 63, 63, 63, 62, 62, 62, 62, 62, 62, 62, 62, 62],
        &[0, 0, 0, 3, 4, 5, 7, 10, 12, 16, 19, 23, 28, 34, 41, 47, 53, 58, 63, 63, 63, 63, 63, 63, 63, 63, 63],
    ];

    /// Runs a set of these courses in steps of 20 ms, each slowed down by the factor `by` (1: unchanged), and releases
    /// the triggers after each. Returns for each repetition how long the triggers shook while held (ms), from which
    /// position (% of the lift height), and whether it was detected as the QTE.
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
        // Complete lifts whose middle 70% takes 485, 719 and 1141 ms.
        assert_eq!(shakes(693), 0);
        assert!(shakes(1027) > 0 && shakes(1630) > 2 * shakes(1027), "{} {}", shakes(1027), shakes(1630));
    }

    #[test]
    fn stuck_near_the_top_it_shakes_until_it_is_there() {
        let mut set = Set::NEW;
        (set.kind, set.far) = (Some(Kind::Lift), 0.58);
        // Up to 88% in one second, almost stationary for one second, then at the top.
        let shakes: Vec<bool> = (0..50u64).map(|i| {
            let z = if i < 20 { 0.0255 * i as f32 } else if i < 40 { 0.485 + 0.002 * (i - 20) as f32 } else { 0.58 };
            set.step(1000 + 50 * i, Some(Kind::Lift), [255; 2], Some(z), false).unwrap().struggle
        }).collect();
        assert!(shakes[20..40].iter().all(|s| *s) && shakes[41..].iter().all(|s| !*s), "{shakes:?}");
    }

    #[test]
    fn a_shorter_way_than_the_first_ends_the_shaking_too() {
        // Measured for hip thrusts: 0.34 m, then 0.28 m each in about 2 s, held at the top.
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
        assert_eq!(lift(0.28, 600, 2000), 0, "the second one");
        assert_eq!([lift(0.28, 1900, 2500), lift(0.27, 1900, 2500)], [0, 0]);
    }

    #[test]
    fn the_second_repetition_puts_the_first_right() {
        // Measured for hip thrusts: 0.34 m in 719 ms, then 0.27 m in 437 ms.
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
        // Two repetitions released at once; the other limb does not move.
        let dropped = |hand: f32, foot: f32| {
            let mut set = Set::NEW;
            let mut at = 1000;
            let mut drops = Vec::new();
            for _ in 0..2 {
                for i in 0..80u64 {
                    at += 25;
                    // Up in 0.8 s, held, and from 1.2 s on down by 15% of the travel every 25 ms.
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
        // Duration of the tremble (ms) within a hold of 6 s: hanging, or with a bar that is up after half a second.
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
        // Below 10% stamina the arms give way on the way up: several jerks with shaking in between, none at the top.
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
        // Lowered slowly with low stamina: the tremble lasts until the triggers are released, then the resistance is
        // available again.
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

    /// Runs a set for the haptics at this frame rate. Each part defines whether the triggers are held, its duration
    /// (s), and the height of the hand (m) over its time. Returns each weight that came down, with the time and the
    /// height at which it was reported.
    fn lowered(kind: Kind, fps: f32, feet: bool, parts: &[(bool, f32, &dyn Fn(f32) -> f32)]) -> Vec<(f32, Landing, f32)> {
        let (mut set, start, mut all, mut from) = (Set::NEW, Instant::now(), vec![], 0.0);
        for (held, long, z) in parts {
            for n in 0..(long * fps) as usize {
                let (t, z) = (n as f32 / fps, z(n as f32 / fps));
                let at = from + t;
                let both = if feet { [Some(0.4), Some(z)] } else { [Some(z), Some(-0.9)] };
                set.step(1000 + (at * 1000.0) as u64, Some(kind), [if *held { 255 } else { 0 }; 2], both[usize::from(feet)], false);
                set.feet = feet;
                all.extend(set.sample(start + Duration::from_secs_f32(at), both).map(|l| (at, l, z)));
            }
            from += long;
        }
        all
    }

    /// Up by 0.63 m in 1 s; dropped: a free fall of 0.36 s after a reaction time of 0.1 s.
    fn up(t: f32) -> f32 {
        0.3 + 0.63 * (t / 1.0).min(1.0)
    }
    fn dropped(t: f32) -> f32 {
        0.3 + (0.63 - 0.5 * 9.81 * (t - 0.1).max(0.0).powi(2)).max(0.0)
    }

    #[test]
    fn a_weight_that_comes_down_is_reported_once_at_its_lowest_point() {
        // Measured speed for this height: 3.63 to 3.69 m/s.
        for fps in [24.0, 30.0, 45.0, 60.0, 120.0, 144.0] {
            let all = lowered(Kind::Lift, fps, false, &[(false, 0.5, &|_| 0.3), (true, 2.0, &up), (false, 1.5, &dropped), (true, 2.0, &up), (false, 1.5, &dropped)]);
            assert_eq!(all.len(), 2, "{fps}: {all:?}");
            for ((at, landing, z), meant) in all.iter().zip([2.96, 6.46]) {
                assert!((meant..meant + 0.08).contains(at) && (2.9..3.7).contains(&landing.speed) && !landing.floor && *z < 0.31, "{fps}: {at} {landing:?} at {z}");
            }
            // Lowered in 1 s, faster in the middle; with a pause on the way; in 2 s.
            for (long, pause) in [(1.0, false), (1.4, true), (2.0, false)] {
                let ease = |t: f32| 0.5 + 0.5 * (std::f32::consts::PI * t.clamp(0.0, 1.0)).cos();
                let down = |t: f32| 0.3 + 0.63 * if pause { 0.5 * (ease(t / 0.6) + ease((t - 0.62) / 0.6)) } else { ease(t / long) };
                let all = lowered(Kind::Lift, fps, false, &[(true, 2.0, &up), (false, long + 0.5, &down)]);
                assert_eq!(all.len(), 1, "{fps}, {long}: {all:?}");
                let (at, landing, z) = all[0];
                assert!((2.0 + 0.8 * long..2.0 + long + 0.05).contains(&at) && landing.speed < 1.8 && z < 0.37, "{fps}, {long}: {at} {landing:?} at {z}");
            }
        }
    }

    /// Reported on the floor, and by the foot on a leg machine; not without a descent, nor while getting into position.
    #[test]
    fn only_a_descent_after_a_lift_is_reported() {
        let floor = lowered(Kind::Lift, 30.0, false, &[(true, 1.5, &|t| up(t) - 0.9), (false, 1.0, &|t| dropped(t) - 0.9)]);
        assert!(floor.len() == 1 && floor[0].1.floor, "{floor:?}");
        let feet = lowered(Kind::Lift, 30.0, true, &[(true, 1.5, &|t| up(t) - 1.1), (false, 1.0, &|t| dropped(t) - 1.1)]);
        assert_eq!(feet.len(), 1, "{feet:?}");
        // Pull-ups: the hand rises relative to the player's centre as the body descends.
        let hang = lowered(Kind::Lift, 30.0, false, &[(true, 1.5, &|t| 1.4 - up(t)), (false, 1.0, &|t| 1.4 - dropped(t))]);
        assert!(hang.is_empty(), "{hang:?}");
        // Getting into position before the first lift, and small movements while the weight rests.
        let still = lowered(Kind::Lift, 30.0, false, &[(false, 2.0, &dropped), (true, 2.0, &|_| 0.3), (false, 3.0, &|t| 0.3 + 0.03 * (t * 7.0).sin())]);
        assert!(still.is_empty(), "{still:?}");
        // A shoulder press at the speed of a drop counts for less.
        let press = lowered(Kind::Press, 30.0, false, &[(true, 2.0, &up), (false, 1.5, &dropped)]);
        assert!(press.len() == 1 && (1.7..2.3).contains(&press[0].1.speed), "{press:?}");
        // A first lift that fails: the hand hardly moves, then falls at up to 2.6 m/s.
        let failed = lowered(Kind::Lift, 30.0, false, &[(true, 3.0, &|_| 0.65), (false, 1.5, &|t| 0.3 + (0.35 - 0.5 * 9.81 * (t - 0.2).max(0.0).powi(2)).max(0.0))]);
        assert!(failed.len() == 1 && (2.2..2.7).contains(&failed[0].1.speed), "{failed:?}");
    }

    /// The lowest point of a swing is no contact; the point where the kettlebell was picked up is one.
    #[test]
    fn a_kettlebell_is_down_only_on_the_floor() {
        let swing = |t: f32| 0.1 - 0.45 * (std::f32::consts::TAU * t / 1.6).cos();
        let pick_up = |t: f32| -0.7 + (swing(0.0) + 0.7) * (t / 0.4).min(1.0);
        let put_down = |t: f32| swing(0.0) - (swing(0.0) + 0.7) * (t / 0.5).min(1.0);
        for fps in [30.0, 60.0, 120.0] {
            let all = lowered(Kind::Kettlebell, fps, false, &[
                (false, 1.0, &|_| -0.7), (true, 0.4, &pick_up), (true, 0.8, &swing), (false, 0.8, &|t| swing(t + 0.8)),
                (true, 0.8, &swing), (false, 4.0, &|t| swing(t + 0.8)), (false, 1.5, &put_down),
            ]);
            assert_eq!(all.len(), 1, "{fps}: {all:?}");
            assert!((8.2..8.45).contains(&all[0].0) && all[0].2 < -0.63, "{fps}: {all:?}");
        }
    }

    #[test]
    fn the_state_for_the_haptics() {
        let (mut set, mut at) = (Set::NEW, 1000);
        let mut step = |set: &mut Set, kind: Option<Kind>, pull: u8, ms: u64| {
            at += ms;
            set.step(at, kind, [pull; 2], None, false);
            set.state().map(|s| (s.gear, s.phase))
        };
        let lift = Some(Kind::Lift);
        let phases = [(0, 100), (255, 500), (255, 1500), (0, 100), (0, 900), (255, 100), (0, 2000)].map(|(pull, ms)| step(&mut set, lift, pull, ms).map(|s| s.1));
        assert_eq!(phases, [Phase::Ready, Phase::First, Phase::First, Phase::Released, Phase::Released, Phase::Lift, Phase::Released].map(Some));
        // The set continues between two effects of the title, and ends after a longer pause.
        assert!(step(&mut set, None, 0, 500).is_some() && step(&mut set, None, 0, 1200).is_none());
        // A treadmill has the tasks of an exercise but no weight; a kettlebell counts as one from the first press on.
        let bell = Some(Kind::Kettlebell);
        let phases = [(0, 100), (0, 900), (255, 100), (0, 1000)].map(|(pull, ms)| step(&mut set, bell, pull, ms));
        assert_eq!(phases, [None, None, Some((Gear::Kettlebell, Phase::First)), Some((Gear::Kettlebell, Phase::Released))]);
        assert_eq!(set.state().map(|s| s.load), Some(HEAVIEST / 2));
        (set.kind, set.feet, set.level, set.reps) = (lift, true, 9, 3);
        assert_eq!(set.state().map(|s| (s.gear, s.load)), Some((Gear::Stack, 9)));
    }

    /// A descent after the title has ended the exercise is not that of a weight.
    #[test]
    fn a_descent_after_the_exercise_is_not_reported() {
        let (mut set, start, mut all) = (Set::NEW, Instant::now(), vec![]);
        for n in 0..150 {
            let t = n as f32 / 30.0;
            // Lifted for 2 s, released at the top; the exercise ends 0.5 s later, and then the hand comes down.
            let (kind, pull, z) = (if t < 2.5 { Some(Kind::Lift) } else { None }, if t < 2.0 { 255 } else { 0 }, if t < 2.6 { up(t) } else { dropped(t - 2.6) });
            set.step(1000 + (t * 1000.0) as u64, kind, [pull; 2], Some(z), false);
            all.extend(set.sample(start + Duration::from_secs_f32(t), [Some(z), None]));
        }
        assert!(all.is_empty(), "{all:?}");
    }
}
